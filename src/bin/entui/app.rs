use std::path::Path;

use crate::components::entomologist::{
    EntManager, Entry, RepoTarget, StateSelectorWidget, TabView, TextEntryPopup, load_overview,
    reloaded_detail,
};
use crate::event::{AppEvent, DbEvent, Event, EventManager, UiEvent};
use entomologist::repo::Repo;
use ratatui::DefaultTerminal;

use crossterm::{
    cursor,
    event::{KeyCode, KeyModifiers},
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::crossterm::event::KeyEvent;
use thiserror::Error;

use std::io::stdout;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    EntError(#[from] crate::components::entomologist::Error),
    #[error("{0}")]
    Startup(String),
}

/// A popup, owned by the tab that opened it.
///
/// It hangs off the tab rather than off the view manager so that switching
/// tabs and back leaves the tab exactly as the user left it, popup included.
#[derive(Debug)]
pub enum PopupState<'a> {
    StateSelection { inner_widget: StateSelectorWidget },
    TagEntry { inner_widget: TextEntryPopup<'a> },
    AssigneeEntry { inner_widget: TextEntryPopup<'a> },
}

impl PopupState<'_> {
    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match self {
            PopupState::StateSelection { inner_widget } => {
                inner_widget.handle_key_events(key_event)
            }
            PopupState::TagEntry { inner_widget } => inner_widget.handle_key_events(key_event),
            PopupState::AssigneeEntry { inner_widget } => inner_widget.handle_key_events(key_event),
        }
    }
}

/// One repository's tab: which repo it is, what it's showing, and any popup
/// it has open.
///
/// The view state lives here, not in the view manager, so that each tab
/// remembers its own selection and scroll offset - including whether the
/// user was deep in an issue's detail view - across tab switches and
/// refreshes.
#[derive(Debug)]
pub struct Tab<'a> {
    pub target: RepoTarget,
    pub view: TabView,
    pub popup_state: Option<PopupState<'a>>,
}

impl<'a> Tab<'a> {
    /// Open `target`'s issue database, or record why it can't be opened.
    fn open(target: RepoTarget) -> Tab<'a> {
        let view = load_overview(&target);
        Tab {
            target,
            view,
            popup_state: None,
        }
    }
}

/// Is `dir` inside a git repository?
///
/// A probe, never a mutation.  Opening `RepoTarget::Cwd` creates the repo's
/// issue branch if it has none - which is what entui has always done, and must
/// go on doing in a repo - so the prior question of whether this is a repo at
/// all has to be answered without touching anything.
///
/// `git rev-parse --git-dir` answers just that: it resolves a repository from
/// anywhere inside one, and fails outside one.  It says yes to a repository with
/// no commits in it, which is still a repository the user is standing in and
/// still gets the tab it always got, and to a bare one, where the old path works
/// too because a bare repository can still have worktrees added to it.
pub(crate) fn is_git_repo(dir: &Path) -> bool {
    std::process::Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(dir)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Why there is no repository to show, and so what the empty screen says.
///
/// The two are kept apart because the advice they give differs: a `--discover`
/// run that found nothing has to be pointed at a *different* directory, while a
/// plain run started somewhere that is not a repository has to be told about
/// `--discover` in the first place.  Collapsing them into one message would tell
/// the first reader to do the thing it has just done and found nothing with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyState {
    /// `--discover` walked the launch directory and found no repository with an
    /// issue database in it.
    NothingDiscovered,
    /// Started outside any git repository and without `--discover`: there is no
    /// repository here to show, and no scan of elsewhere was asked for.
    NotAGitRepo,
}

#[derive(Debug)]
pub struct ViewManager<'a> {
    /// One tab per repository: exactly one, for the current directory's repo, on
    /// a plain launch; one per repository the `--discover` scan found on a
    /// discovery launch; and none at all when there is nothing to show, in which
    /// case `empty` says what to say instead.
    pub tabs: Vec<Tab<'a>>,
    /// The tab the user is looking at, and the only one keys act on.
    pub active_tab: usize,
    /// Draw the tab bar?  True for every `--discover` launch - the labels are
    /// how a tab is chosen, and a scan that found exactly one repository is
    /// still a scan the user asked for - and false for the single-repo launch
    /// that is not a scan.  Held back while there are no tabs to label; the
    /// drawing lives in `crate::ui`.
    pub show_tabs: bool,
    /// What to draw in place of a tab, and why there is no tab: `Some` exactly
    /// when `tabs` is empty.  The two empty reasons read differently, so the
    /// reason is carried rather than left for `crate::ui` to guess.
    pub empty: Option<EmptyState>,
}

impl<'a> ViewManager<'a> {
    /// Build the view from the command line.
    ///
    /// A plain launch inside a git repository shows that one repository as a
    /// single tab and no tab bar - exactly as entui has always behaved, including
    /// auto-creating the repository's issue branch when it has none.  A plain
    /// launch somewhere that is *not* a git repository shows a message pointing
    /// at `--discover` rather than inventing a repository or a manifest: there is
    /// nothing here to open, and the way to work across repositories is to scan
    /// the filesystem for them, not to start entui in a directory that holds none
    /// and wait for a file to appear.
    ///
    /// `--discover` does not come through here: it builds its view with
    /// [`ViewManager::discovered`] from the repositories the scan already found.
    pub fn new() -> Result<Self, Error> {
        let cwd = std::env::current_dir()
            .map_err(|e| Error::Startup(format!("cannot read the current directory: {e}")))?;
        Ok(Self::started_in(&cwd))
    }

    /// [`ViewManager::new`] with the working directory spelled out.
    ///
    /// Split out so the launch-outside-a-git-repo path can be tested against a
    /// tempdir: the process's working directory is shared by every test in this
    /// binary and is itself a git repo, so nothing that reads it directly can be
    /// seen to be standing somewhere else.
    pub(crate) fn started_in(cwd: &Path) -> Self {
        if is_git_repo(cwd) {
            // Standing in a git repo, no scan: one tab on that repo, no tab bar.
            // This is the long-standing path, including auto-creating the repo's
            // issue branch if it has none.
            Self {
                tabs: vec![Tab::open(RepoTarget::Cwd)],
                active_tab: 0,
                show_tabs: false,
                empty: None,
            }
        } else {
            // Not a repository, and no scan was asked for.  There is no repo to
            // open here, so say what would have worked instead of opening a blank
            // screen - the way in is `--discover`, which the message names.
            Self::empty(EmptyState::NotAGitRepo)
        }
    }

    /// The view a `--discover` launch shows: one tab per repository the scan
    /// found, named by its directory, with the tab bar on.
    ///
    /// The tabs go through the same `Tab::open` every other tab goes through, so
    /// everything a tab does is unchanged - reading a repo whose issue branch is
    /// only on the remote, the read-only "no issue database" tab for a repo that
    /// has none, all of it.  The tab bar is drawn even for a single discovered
    /// repository: this launch asked to see the repositories under here, and the
    /// label is what names the one it found.  A scan that found nothing shows the
    /// empty screen instead, saying what was walked.
    pub(crate) fn discovered(repos: Vec<Repo>) -> Self {
        if repos.is_empty() {
            return Self::empty(EmptyState::NothingDiscovered);
        }
        let tabs = repos
            .into_iter()
            .map(|repo| Tab::open(RepoTarget::Repo(repo)))
            .collect();
        Self {
            tabs,
            active_tab: 0,
            show_tabs: true,
            empty: None,
        }
    }

    /// The view for a launch that has nothing to show, with `empty` naming why.
    fn empty(empty: EmptyState) -> Self {
        Self {
            tabs: Vec::new(),
            active_tab: 0,
            // Nothing to label, so no bar; `crate::ui` draws the empty screen.
            show_tabs: false,
            empty: Some(empty),
        }
    }

    pub fn active(&self) -> Option<&Tab<'a>> {
        self.tabs.get(self.active_tab)
    }

    fn active_mut(&mut self) -> Option<&mut Tab<'a>> {
        self.tabs.get_mut(self.active_tab)
    }

    /// The open popup, if the active tab has one.  There is nowhere else a
    /// popup hangs: the empty screen owns no popup, and every key binding that
    /// could have opened one runs through a tab.
    fn popup_mut(&mut self) -> Option<&mut PopupState<'a>> {
        self.active_mut()?.popup_state.as_mut()
    }

    /// Close the active tab's popup, if it has one.
    fn close_popup(&mut self) {
        if let Some(tab) = self.active_mut() {
            tab.popup_state = None;
        }
    }

    /// Is a popup open?  It has the keyboard.
    pub fn popup_is_open(&self) -> bool {
        self.active().is_some_and(|tab| tab.popup_state.is_some())
    }

    /// The repo tab `index` points at, but only if that tab still exists and
    /// may be written to.
    ///
    /// A tab whose repo has no issue database is read-only.  Opening such a
    /// repo on the way to a mutation is exactly what would create the branch
    /// the read-only probe went out of its way not to create.
    pub fn writable_target(&self, index: usize) -> Option<RepoTarget> {
        let tab = self.tabs.get(index)?;
        tab.view.is_mutable().then(|| tab.target.clone())
    }

    /// Make `index` the active tab, ignoring an out-of-range index.  There is
    /// nothing else to do: every tab keeps its own view state, so the tab the
    /// user comes back to shows exactly what they left.
    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_tab = index;
        }
    }

    /// Move the active tab by `delta`, wrapping around at both ends.
    pub fn cycle_tab(&mut self, delta: isize) {
        let len = self.tabs.len();
        if len == 0 {
            return;
        }
        self.active_tab = (self.active_tab as isize + delta).rem_euclid(len as isize) as usize;
    }

    pub fn next_tab(&mut self) {
        self.cycle_tab(1);
    }

    pub fn prev_tab(&mut self) {
        self.cycle_tab(-1);
    }

    /// Reload the active tab from its repo, leaving the other tabs' data and
    /// state alone.
    ///
    /// Rebuilding a tab costs a fresh `git worktree add`, so only the tab the
    /// user just acted on is worth rebuilding.
    pub fn refresh_active(&mut self) {
        if let Some(tab) = self.active_mut() {
            let target = tab.target.clone();
            tab.view.refresh(&target);
        }
    }

    pub fn view_issue(&mut self, issue: Entry) {
        let Some(tab) = self.active_mut() else {
            return;
        };
        if !tab.view.is_mutable() {
            return;
        }
        let target = tab.target.clone();
        tab.view = reloaded_detail(&target, &issue.id);
    }

    /// Back out one level: close the open popup, or leave an issue's detail
    /// view for its issue list.
    ///
    /// Deliberately *not* the place the issue list's dependency mode ends.  This
    /// runs after every event the event loop forwards (see
    /// [`App::handle_key_events`]), and a dependency toggle is an event, so a mode
    /// that ended here would end on the keystroke that asked to stay in it.  The
    /// mode claims `Esc` in [`Self::handle_key_events`] instead, ahead of this.
    pub fn escape(&mut self) {
        if self.popup_is_open() {
            self.close_popup();
            return;
        }
        let Some(tab) = self.active_mut() else {
            return;
        };
        if matches!(tab.view, TabView::IssueDetail(_)) {
            let target = tab.target.clone();
            tab.view = load_overview(&target);
        }
    }

    /// Open the state picker in the active tab, or close the popup it already
    /// has.
    ///
    /// The toggle half is unreachable from the keyboard: popups take first
    /// refusal on keys, so `s` only gets here when there is no popup to close.
    /// That is how `main` behaved too, so it is left alone rather than pruned -
    /// this commit is about the ordering, not about what `s` means.
    pub fn issue_state_popup_toggle(&mut self) {
        let Some(issue) = self.get_selected_issue() else {
            return;
        };
        if let Some(tab) = self.active_mut() {
            match &mut tab.popup_state {
                Some(_) => tab.popup_state = None,
                None => {
                    tab.popup_state = Some(PopupState::StateSelection {
                        inner_widget: StateSelectorWidget::new(issue),
                    })
                }
            }
        }
    }

    pub fn show_tag_popup(&mut self) {
        if let Some(tab) = self.active_mut() {
            tab.popup_state = Some(PopupState::TagEntry {
                inner_widget: TextEntryPopup::new(
                    "ADD/REMOVE TAGS",
                    "enter tag to add or -tag to remove",
                    |s| UiEvent::Tag(s),
                ),
            });
        }
    }

    pub fn show_assignee_popup(&mut self) {
        if let Some(tab) = self.active_mut() {
            tab.popup_state = Some(PopupState::AssigneeEntry {
                inner_widget: TextEntryPopup::new(
                    "SET/REMOVE ASSIGNEE",
                    "enter assignee, or leave blank to un-assign",
                    |s| UiEvent::Assign(if s.is_empty() { None } else { Some(s) }),
                ),
            });
        }
    }

    pub fn get_selected_issue(&self) -> Option<Entry> {
        self.active()?.view.selected_issue()
    }

    /// One popup's turn at the keyboard, whichever tab it belongs to.
    ///
    /// Every popup answers `Enter` through its own widget and hands back a
    /// single-value [`UiEvent`], so all that is left here is to stamp that event
    /// with the tab it came from.
    fn popup_key_events(
        popup_state: &mut PopupState<'_>,
        from_tab: usize,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<AppEvent>> {
        let event = popup_state.handle_key_events(key_event)?;
        Ok(event.map(|event| AppEvent::stamp(from_tab, event)))
    }

    /// Turn a key into an `AppEvent`, stamped with the active tab.
    ///
    /// A popup in the active tab gets first refusal on every key except `Esc`,
    /// so nothing here - not `t`, `a`, `s`, not even Ctrl-S - runs while the
    /// user is typing into one.  The ordering inside is the whole story.
    ///
    /// Keys that only move between tabs (`Tab`, `Shift-Tab`, `1`..`9`) are
    /// handled by `App::handle_key_events`, which sees every key before this
    /// does, and are gated on the same "no popup open" test.
    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<AppEvent>> {
        let active = self.active_tab;

        // `Esc` is checked before anything else, popup included, because it
        // means the same thing in both: back out.  With a popup open that is
        // dismissing the popup (`escape` closes it first); with none it is
        // leaving an issue's detail view for its list.
        //
        // Between those two sits a view that has taken on a mode, and the mode
        // gets the same first refusal a popup has: one keystroke backs out of one
        // thing, so `Esc` in the issue list's dependency mode leaves the mode and
        // does not also move the view anywhere.  It is asked here rather than
        // folded into `escape`, because `App::handle_key_events` calls `escape`
        // after every event the loop forwards - so a mode that ended inside
        // `escape` would end on the very `Enter` that asked to stay in it.
        //
        // A popup still comes first, which is what the `popup_is_open` guard is:
        // with one open the user is typing, and dismissing what they are typing
        // into beats leaving a mode underneath it.  `escape` then does what it
        // always did with this keystroke, closing the popup before it looks at
        // anything else.
        if matches!(key_event.code, KeyCode::Esc) {
            if !self.popup_is_open()
                && let Some(tab) = self.active_mut()
                && tab.view.exit_claimed_mode()
            {
                return Ok(None);
            }
            self.escape();
            return Ok(None);
        }

        // A popup owns the keyboard while it is open, so it gets first
        // refusal on every key that survives `Esc` above - including the keys
        // the manager would otherwise claim for itself below.  Getting this
        // order wrong is invisible until someone types a name: `s`, `t` and
        // `a` are both popup text and manager bindings, so `assignee` arrives
        // as `ignee` and the box the user is typing into is replaced by the
        // state picker partway through.
        //
        // Only `Enter` answers back from here: the popup consumes it and hands
        // up the action it completes, whose only manager-level concern is
        // which tab to stamp it with.
        if let Some(popup_state) = self.popup_mut() {
            return Self::popup_key_events(popup_state, active, key_event);
        }

        // Only now, with no popup to answer for, are the keys the manager's
        // own.  Ctrl-S syncs *this* tab's repo: like every other event it has
        // to say which repo it means, and the tab it was pressed in is the
        // only candidate.
        if key_event.code == KeyCode::Char('s') && key_event.modifiers == KeyModifiers::CONTROL {
            return Ok(Some(AppEvent::Db(active, DbEvent::Sync)));
        }
        // TODO: this is still kind of gross, move these handlers elsewhere
        // maybe
        match key_event.code {
            KeyCode::Char('t') => {
                self.show_tag_popup();
                Ok(None)
            }
            KeyCode::Char('a') => {
                self.show_assignee_popup();
                Ok(None)
            }
            KeyCode::Char('s') => {
                self.issue_state_popup_toggle();
                Ok(None)
            }
            // The empty screen - no tabs, whatever the reason - has no tab to
            // bind `q` in, the way the issue list and the detail view each bind
            // it for themselves, and a screen the user can leave only by killing
            // the process is the dead end this empty state exists to avoid.
            KeyCode::Char('q') if self.tabs.is_empty() => Ok(Some(AppEvent::Quit)),
            // No popup, and no binding here: the tab's own view decides, and
            // swallows the rest - the issue list's `j`/`k`/`n`/`c`/`e` and the
            // detail view's.  (The state picker's `j`/`k` were taken already, by
            // the popup branch above.)  With no tabs there is no view either, and
            // the key simply goes nowhere: the only key the empty screen answers
            // with is `q`, bound above, because there is no tab to answer for it.
            _ => {
                let Some(tab) = self.tabs.get_mut(active) else {
                    return Ok(None);
                };
                let event = tab.view.handle_key_events(key_event)?;
                Ok(event.map(|event| AppEvent::stamp(active, event)))
            }
        }
    }
}

/// Application.
#[derive(Debug)]
pub struct App<'a> {
    /// Is the application running?
    pub running: bool,
    /// Event handler.
    pub events: EventManager,

    pub view_manager: ViewManager<'a>,

    pub ent_manager: EntManager,
}

impl App<'_> {
    pub fn start_tui(&mut self, terminal: &mut DefaultTerminal) -> color_eyre::Result<()> {
        enable_raw_mode()?;
        crossterm::execute!(stdout(), EnterAlternateScreen, cursor::Hide)?;
        terminal.clear()?;
        self.events.start();
        Ok(())
    }
    pub fn stop_tui(&mut self, _terminal: &mut DefaultTerminal) -> color_eyre::Result<()> {
        self.events.stop();
        crossterm::execute!(stdout(), LeaveAlternateScreen, cursor::Hide)?;
        disable_raw_mode()?;
        Ok(())
    }
    /// Constructs a new instance of [`App`] for a plain (non-`--discover`)
    /// launch: one tab on the current directory's repository when that
    /// directory is a git repo, or a message pointing at `--discover` when it
    /// is not.  See [`ViewManager::new`].
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            running: true,
            events: EventManager::new(),
            view_manager: ViewManager::new()?,
            ent_manager: EntManager::new(),
        })
    }

    /// [`App::new`] for a `--discover` launch: the tabs come from the
    /// repositories the scan found rather than from the current directory,
    /// which is the only difference - see [`ViewManager::discovered`].
    pub fn new_discovered(repos: Vec<Repo>) -> Self {
        Self {
            running: true,
            events: EventManager::new(),
            view_manager: ViewManager::discovered(repos),
            ent_manager: EntManager::new(),
        }
    }

    /// Run the application's main loop.
    pub async fn run(mut self, mut terminal: DefaultTerminal) -> color_eyre::Result<()> {
        self.start_tui(&mut terminal)?;
        while self.running {
            terminal.draw(|frame| frame.render_widget(&self, frame.area()))?;
            match self.events.next().await? {
                Event::Tick => self.tick(),
                Event::Crossterm(event) => match event {
                    crossterm::event::Event::Key(key_event) => self.handle_key_events(key_event)?,
                    _ => {}
                },
                Event::App(app_event) => {
                    match app_event {
                        AppEvent::Quit => self.quit(),
                        AppEvent::View(entry) => self.view_manager.view_issue(entry),
                        AppEvent::Db(repo, event) => {
                            // The event names the tab (and so the repo) whose
                            // key produced it, so a key pressed in one tab
                            // can only ever change that tab's repo.
                            if let Some(target) = self.view_manager.writable_target(repo) {
                                match event {
                                    DbEvent::Sync => {
                                        self.stop_tui(&mut terminal)?;
                                        self.ent_manager.sync(&target)?;
                                        self.start_tui(&mut terminal)?;
                                    }
                                    DbEvent::NewIssue => {
                                        self.stop_tui(&mut terminal)?;
                                        self.ent_manager.create_issue(&target)?;
                                        self.start_tui(&mut terminal)?;
                                    }
                                    DbEvent::AddComment(issue_id) => {
                                        self.stop_tui(&mut terminal)?;
                                        self.ent_manager.add_comment(&target, &issue_id)?;
                                        self.start_tui(&mut terminal)?;
                                    }
                                    DbEvent::EditDescription(issue_id) => {
                                        self.stop_tui(&mut terminal)?;
                                        self.ent_manager.edit_issue(&target, &issue_id)?;
                                        self.start_tui(&mut terminal)?;
                                    }
                                    DbEvent::Tag(tag_string) => {
                                        if let Some(issue) =
                                            self.view_manager.tabs[repo].view.selected_issue()
                                        {
                                            self.ent_manager.add_tag(
                                                &target,
                                                &issue.id,
                                                &tag_string,
                                            )?;
                                        }
                                    }
                                    DbEvent::Assign(assignee) => {
                                        if let Some(issue) =
                                            self.view_manager.tabs[repo].view.selected_issue()
                                        {
                                            self.ent_manager.assign(
                                                &target,
                                                &issue.id,
                                                assignee.as_deref(),
                                            )?;
                                        }
                                    }
                                    DbEvent::SetState(new_state) => {
                                        if let Some(issue) =
                                            self.view_manager.tabs[repo].view.selected_issue()
                                        {
                                            self.ent_manager
                                                .set_state(&target, &issue.id, new_state)?;
                                        }
                                    }
                                    DbEvent::ToggleDependency { issue, dep } => {
                                        // Both handles come with the event, so -
                                        // unlike the tag/assignee/state arms just
                                        // above, which read the selected issue
                                        // out of the tab here - there is nothing
                                        // to look up: the widget that asked for
                                        // this named the anchor and the candidate
                                        // when it produced the event, and reading
                                        // the selection back here could only read
                                        // out whatever happened to be highlighted
                                        // by the time the event was handled.
                                        // It is quick enough to keep the TUI up,
                                        // like those three: no editor and no
                                        // network, one worktree and a commit.
                                        self.ent_manager
                                            .toggle_dependency(&target, &issue, &dep)?;
                                    }
                                }
                                // Only the tab that was just acted on has
                                // changed underneath us.
                                self.view_manager.refresh_active();
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Handles the key events and updates the state of [`App`].
    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<()> {
        match key_event.code {
            KeyCode::Char('c' | 'C') if key_event.modifiers == KeyModifiers::CONTROL => {
                self.events.send(AppEvent::Quit);
            }
            // Tab navigation, gated on the same "no popup open" test as the
            // digit bindings below.  `App` sees every key before any widget
            // does, so a key claimed here is a key no widget ever gets: fine
            // while the user is navigating issues, wrong while they are
            // typing, because the text box binds Tab to inserting a tab.
            //
            // They are not gated on a scan, matching how `q` works wherever it
            // appears: with a single tab (the plain one-repo case) they simply
            // move nothing.
            KeyCode::Tab if !self.view_manager.popup_is_open() => {
                self.view_manager.next_tab();
            }
            KeyCode::BackTab if !self.view_manager.popup_is_open() => {
                self.view_manager.prev_tab();
            }
            // Digits pick a tab only when the tab bar is drawn, and only when no
            // popup is open - a popup is where the user types text, and text
            // is allowed to contain digits.  Tab `i` is bound to digit
            // `i + 1`, since tabs are numbered from 1 and the top row of
            // digits starts at 1.
            KeyCode::Char(digit @ '1'..='9')
                if self.view_manager.show_tabs && !self.view_manager.popup_is_open() =>
            {
                self.view_manager.select_tab(digit as usize - '1' as usize);
            }
            _ => {
                // cursed: the tab that produced an event is backed out of before
                // the event is forwarded, which is how a popup that submitted
                // closes itself.  It runs for *every* event, which is why a mode a
                // toggle is meant to leave running - the issue list's dependency
                // mode - claims its keys ahead of `escape` rather than ending
                // inside it.
                if let Some(event) = self.view_manager.handle_key_events(key_event)? {
                    // TODO: this doesn't belong here
                    self.view_manager.escape();
                    self.events.send(event);
                }
            }
        }
        Ok(())
    }

    /// Handles the tick event of the terminal.
    ///
    /// The tick event is where you can update the state of your application with any logic that
    /// needs to be updated at a fixed frame rate. E.g. polling a server, updating an animation.
    pub fn tick(&self) {}

    /// Set running to false to quit the application.
    pub fn quit(&mut self) {
        self.running = false;
    }
}
