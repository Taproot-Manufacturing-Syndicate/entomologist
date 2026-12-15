pub mod ui;

use core::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use entomologist::git::BranchLocation;
use entomologist::repo::Repo;
use entomologist::{
    IssuesMut,
    comment::Comment,
    issue::{Issue, IssueHandle, State},
};
use ratatui::widgets::ListState;
use ratatui_textarea::TextArea;
use thiserror::Error;

use crossterm::event::{KeyCode, KeyEvent};

use strum::IntoEnumIterator;

// TODO: maybe have this return a entomologist widget event or something
use crate::event::UiEvent;

/// The branch entui uses for a single repository's issues when no branch is
/// named for it, matching `ent`'s default.
pub const DEFAULT_ISSUES_BRANCH: &str = "entomologist-data";

/// The git remote `entui` syncs the current-directory repo with, matching
/// `ent sync`'s default.
const DEFAULT_REMOTE: &str = "origin";

/// Which repository a tab reads and writes.
///
/// These two cases are deliberately kept apart, mirroring `Target` in
/// `src/bin/ent/main.rs`, because they differ in one important way: opening
/// the issue branch of `RepoTarget::Cwd` auto-creates the branch when it
/// doesn't exist (the long-standing behavior of ent and entui in a single
/// repo), while opening the issue branch of `RepoTarget::Repo` only ever
/// reads a branch that is already there.  A tab the user merely wanted to
/// *look at* must never end up with a new branch committed into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoTarget {
    /// The repository in the process's current working directory.
    Cwd,
    /// One repository the `--discover` scan found.
    Repo(Repo),
}

impl RepoTarget {
    pub fn name(&self) -> &str {
        match self {
            // The single-repo (no-scan) view has no tab bar, so it needs no
            // label.
            RepoTarget::Cwd => "",
            RepoTarget::Repo(repo) => &repo.name,
        }
    }

    /// The branch holding this repo's issues.
    pub fn branch(&self) -> &str {
        match self {
            RepoTarget::Cwd => DEFAULT_ISSUES_BRANCH,
            RepoTarget::Repo(repo) => &repo.branch,
        }
    }

    /// The remote to sync this repo with.
    pub fn remote(&self) -> &str {
        match self {
            RepoTarget::Cwd => DEFAULT_REMOTE,
            RepoTarget::Repo(repo) => &repo.remote,
        }
    }

    /// Open this repo's issue branch read-only.
    pub fn open(&self) -> Result<entomologist::Issues, Error> {
        match self {
            RepoTarget::Cwd => Ok(entomologist::Issues::new_from_git(self.branch())?),
            RepoTarget::Repo(repo) => {
                Ok(entomologist::Issues::new_from_git_in(&repo.path, &repo.branch)?)
            }
        }
    }

    /// Open this repo's issue branch read-write.
    pub fn open_mut(&self) -> Result<IssuesMut, Error> {
        match self {
            RepoTarget::Cwd => Ok(IssuesMut::new_from_git(self.branch())?),
            RepoTarget::Repo(repo) => Ok(IssuesMut::new_from_git_in(&repo.path, &repo.branch)?),
        }
    }

    /// Does this repo have an issue database we can read, without creating
    /// one?
    ///
    /// Both `open()` and `open_mut()` run `gitdb::ensure_branch_exists()`,
    /// which commits a fresh orphan branch into any repo that lacks one, so a
    /// discovered repo is probed here before either of them is called.  A path
    /// that is no longer a git repo (or is a git repo with no commits) probes
    /// as `Missing` and so is reported as having no issue database.
    ///
    /// The cwd repo is never probed: auto-creating its issue branch is what
    /// entui has always done in a single repository.
    pub fn has_database(&self) -> Result<bool, Error> {
        Ok(match self {
            RepoTarget::Cwd => true,
            RepoTarget::Repo(repo) => matches!(
                entomologist::git::repo_has_issue_branch(&repo.path, &repo.branch, &repo.remote)?,
                BranchLocation::Local | BranchLocation::Remote,
            ),
        })
    }
}

/// Open a tab's view, or say why it can't be opened.
///
/// A repo with no issue database, a repo whose path stopped being a git
/// repo, and a repo whose issues fail to deserialize all end up here as
/// `Unavailable` rather than as a panic: one bad repo out of N must not
/// take the whole TUI down.
pub fn load_overview(target: &RepoTarget) -> TabView {
    match target.has_database() {
        // Opening the database would auto-create the issue branch in a repo
        // the user only wanted to look at, so don't open it and don't touch
        // the repo at all.
        Ok(false) => TabView::Unavailable(String::from("no issue database")),
        Err(e) => TabView::Unavailable(format!("failed to probe issue database: {e}")),
        Ok(true) => match OverviewWidget::new_in(target) {
            Ok(widget) => TabView::Overview(widget),
            Err(e) => TabView::Unavailable(format!("failed to open issue database: {e}")),
        },
    }
}

/// Re-read one issue from `target`, so a detail view shows committed data
/// rather than what some widget loaded earlier.
///
/// If the issue is gone - deleted in another repo, or by another process -
/// the tab falls back to its issue list, which is where the user needs to be
/// to see that.  Anything else that goes wrong is a message inside the tab.
pub fn reloaded_detail(target: &RepoTarget, id: &str) -> TabView {
    let issues = match target.open() {
        Ok(issues) => issues,
        Err(e) => return TabView::Unavailable(format!("failed to open issue database: {e}")),
    };
    let Some(issue) = issues.get_issue(id) else {
        return load_overview(target);
    };
    let entry = Entry::new_from_id_issue(&issue.id.clone(), issue);
    match IssueDetailWidget::new_in(target, entry) {
        Ok(widget) => TabView::IssueDetail(widget),
        Err(e) => TabView::Unavailable(format!("failed to open issue database: {e}")),
    }
}

/// The body of a tab: either a view of the repo's issues, or the reason
/// this tab has none.
#[derive(Debug)]
pub enum TabView {
    Overview(OverviewWidget),
    IssueDetail(IssueDetailWidget),
    Unavailable(String),
}

impl TabView {
    /// Can this tab be mutated?  A tab with no issue database has no issues
    /// to change, and opening one on the way to a mutation would create the
    /// branch we went out of our way not to create.
    pub fn is_mutable(&self) -> bool {
        !matches!(self, TabView::Unavailable(_))
    }

    /// Reload this tab's body from its repo, keeping the selected issue, the
    /// scroll position, and any mode the view was in where they were.
    ///
    /// The mode is carried over by the same read-out-and-hand-over that carries
    /// the selection, because a rebuild is a whole replacement of the widget and
    /// a mode held inside the old one would simply not exist in the new one -
    /// which is what a dependency toggle does to the list it is toggling in.
    pub fn refresh(&mut self, target: &RepoTarget) {
        match self {
            TabView::Overview(widget) => {
                let saved = widget.save();
                *self = match OverviewWidget::new_in(target) {
                    Ok(inner) => {
                        inner.restore(saved);
                        TabView::Overview(inner)
                    }
                    Err(e) => TabView::Unavailable(format!("failed to open issue database: {e}")),
                };
            }
            TabView::IssueDetail(widget) => {
                let id = widget.get_issue().id;
                *self = reloaded_detail(target, &id);
            }
            // Nothing to reload: this tab never opened its repo, and
            // refreshing must not be the thing that creates a branch.
            TabView::Unavailable(_) => (),
        }
    }

    /// The issue this tab's keys would act on.
    pub fn selected_issue(&self) -> Option<Entry> {
        match self {
            TabView::Overview(widget) => widget.get_selected(),
            TabView::IssueDetail(widget) => Some(widget.get_issue()),
            TabView::Unavailable(_) => None,
        }
    }

    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match self {
            TabView::Overview(widget) => widget.handle_key_events(key_event),
            TabView::IssueDetail(widget) => widget.handle_key_events(key_event),
            TabView::Unavailable(_) => Ok(None),
        }
    }

    /// Hand `Esc` to a mode this view is in, and leave the mode.
    ///
    /// True means the view *was* in such a mode and has now left it, so the
    /// caller must not go on to back the tab out of the view as well: one
    /// keystroke backs out of exactly one thing.  That is the whole reason this
    /// is a separate method rather than another arm of
    /// [`ViewManager::escape`][crate::app::ViewManager::escape] - `escape` runs
    /// after every event the loop forwards, so a mode that ended there would end
    /// on the very toggle that asked to stay in it.
    ///
    /// The issue list's dependency selection is the only mode that claims the
    /// key today.  A popup's claim on `Esc` is not handled here because a popup
    /// is not a view: it hangs off the tab, and dismissing it is still
    /// `escape`'s job.
    pub fn exit_claimed_mode(&mut self) -> bool {
        match self {
            TabView::Overview(widget) => widget.exit_dep_mode(),
            // The detail view has no mode of its own; `d` is bound in the list
            // and nowhere else, so there is nothing here to leave.
            TabView::IssueDetail(_) | TabView::Unavailable(_) => false,
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    EntIssuesError(#[from] entomologist::issues::Error),
    #[error(transparent)]
    EntMutIssuesError(#[from] entomologist::issues_mut::Error),
    #[error("invalid issue")]
    InvalidIssue,
    #[error("invalid tag")]
    InvalidTag,
    /// A dependency toggle asked to make an issue depend on itself.
    ///
    /// The library refuses this too (`IssueError::DepSelf`), but refusing it
    /// here keeps the façade's own rule in one place: the anchor and the
    /// candidate are two handles the widget handed us, and an issue toggled
    /// against itself is the widget's cursor sitting on the anchor, i.e. a
    /// request that should never have been made in the first place.  Catching
    /// it before `open_mut()` also means the rejected keystroke never costs a
    /// git worktree.
    #[error("an issue cannot depend on itself")]
    SelfDependency,
    #[error(transparent)]
    GitError(#[from] entomologist::git::GitError),
    #[error(transparent)]
    EntIssueError(#[from] entomologist::issue::IssueError),
}

/// A snapshot of an Issue, as shown in a list item, a preview, or an event.
///
/// `PartialEq` is here so the tests can name the issue an event referred to.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    title: String,
    pub id: IssueHandle,
    pub state: State,
    assignee: Option<String>,
    tags: Vec<String>,
    description: String,
    /// The handles of the issues this one depends on, copied verbatim from the
    /// [`Issue`] - handles, never titles, because a handle is the only form a
    /// dependency survives in inside a snapshot.
    ///
    /// An `Issue` names its dependencies by UUID and nothing else, so naming
    /// one means looking that UUID up somewhere.  The preview pane does so in
    /// the only way a render pass is allowed to: against the snapshot the
    /// widget already holds, which is why `OverviewWidget::dependency_lookup`
    /// exists and why a dependency on a terminal-state issue cannot be named.
    dependencies: Option<Vec<IssueHandle>>,
}

impl Entry {
    pub fn new_from_id_issue(id: &IssueHandle, issue: &Issue) -> Self {
        Entry {
            title: String::from(issue.title()),
            id: id.clone(),
            state: issue.state,
            assignee: issue.assignee.clone(),
            tags: issue.tags.clone(),
            description: issue.description.clone(),
            dependencies: issue.dependencies.clone(),
        }
    }
}

#[derive(Debug)]
pub struct TextEntryPopup<'a> {
    pub title: String,
    pub placeholder_text: String,
    pub textarea: RefCell<TextArea<'a>>,
    pub make_done_event: fn(String) -> crate::event::UiEvent,
}

impl TextEntryPopup<'_> {
    pub fn new(
        title: &str,
        placeholder_text: &str,
        make_done_event: fn(String) -> crate::event::UiEvent,
    ) -> Self {
        Self {
            title: String::from(title),
            placeholder_text: String::from(placeholder_text),
            textarea: RefCell::new(TextArea::default()),
            make_done_event,
        }
    }

    pub fn input(&self, key_event: KeyEvent) {
        self.textarea.borrow_mut().input(key_event);
    }

    pub fn get_input_string(&self) -> String {
        self.textarea.borrow().lines()[0].clone()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match key_event.code {
            KeyCode::Enter => {
                let text = self.get_input_string();
                let event = (self.make_done_event)(text);
                Ok(Some(event))
            }
            _ => {
                self.input(key_event);
                Ok(None)
            }
        }
    }
}

#[derive(Debug)]
pub struct StateSelectorWidget {
    list_state: RefCell<ListState>,
    selected_state: RefCell<State>,
    // TODO: this will get used once we move to better push-type messaging
    _issue: Entry,
}

impl StateSelectorWidget {
    pub fn new(issue: Entry) -> Self {
        let index = State::iter().position(|s| s == issue.state);
        let mut list_state = ListState::default();
        list_state.select(index);

        Self {
            list_state: RefCell::new(list_state),
            selected_state: RefCell::new(State::New),
            _issue: issue,
        }
    }

    pub fn scroll_up(&self) {
        self.list_state.borrow_mut().select_next();
    }

    pub fn scroll_down(&self) {
        self.list_state.borrow_mut().select_previous();
    }

    pub fn get_selected(&self) -> State {
        *self.selected_state.borrow()
    }
    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match key_event.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_up();
                Ok(None)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_down();
                Ok(None)
            }
            KeyCode::Enter => Ok(Some(UiEvent::SetState(self.get_selected()))),
            _ => Ok(None),
        }
    }
}

// These are the entries in the ratatui::widgets::List in the main "Issue List" view.
// We skip over Headings when selecting an Issue.
// FIXME: Use references, don't be so lazy and clone the Issue everywhere :-/
#[derive(Debug, PartialEq)]
enum IssueListItem {
    Heading(entomologist::issue::State),
    Issue(entomologist::Issue),
}

impl From<&entomologist::Issue> for IssueListItem {
    fn from(issue: &entomologist::Issue) -> Self {
        Self::Issue(issue.clone())
    }
}

impl From<entomologist::issue::State> for IssueListItem {
    fn from(state: entomologist::issue::State) -> Self {
        Self::Heading(state)
    }
}

// How a list item becomes a row of the `List` is the render pass's business, so
// it lives in `ui` next to the widget that draws it - and it is a function
// taking the dependency mode as an argument rather than the `From` impl it was,
// because ratatui gives a `List` exactly one highlight style, so marking some
// rows and not others means styling every row as it is built, which means
// knowing the mode the row is being built in.

#[derive(Debug)]
pub struct OverviewWidget {
    // issues: Issues,

    // This is the contents of the List in the main "Issue List" view. It
    // contains Heading (showing State) and Issue (showing an Issue).
    list_items: Vec<IssueListItem>,

    // safety: this is only accessed from the UI thread
    list_state: RefCell<ListState>,
    selected_issue: RefCell<Option<Entry>>,

    /// Whether the list is selecting dependencies, and against which issue.
    ///
    /// Kept here rather than on the tab or the view manager because it is the
    /// list's own mode: the rows it marks are this widget's rows, and the anchor
    /// is one of them.  It is preserved across a rebuild by
    /// [`TabView::refresh`] exactly as the selection and the scroll offset are,
    /// because a toggle rebuilds the widget and the user is expected to chain
    /// toggles without re-entering the mode.
    dep_mode: Mutex<DepMode>,
}

impl OverviewWidget {
    pub fn new_in(target: &RepoTarget) -> Result<Self, Error> {
        let issues = target.open()?;

        // Vec of Issue, with only InProgress, Backlog, and New Issues
        // included, sorted by creation_time.
        let mut issue_list: Vec<Issue> = issues
            .iter()
            .map(|(_id, issue)| issue.clone())
            .filter(|issue| {
                issue.state == State::InProgress
                    || issue.state == State::Blocked
                    || issue.state == State::Backlog
                    || issue.state == State::New
            })
            .collect();
        issue_list.sort_by(|issue_a, issue_b| issue_b.creation_time.cmp(&issue_a.creation_time));
        issue_list.sort_by(|issue_a, issue_b| issue_b.state.cmp(&issue_a.state));

        // Vec of IssueListItem (each item is Heading or Issue), with
        // only the selected Issues from above included.
        let mut list_items = Vec::<IssueListItem>::new();
        let mut prev_state: Option<entomologist::issue::State> = None;
        for issue in issue_list.iter() {
            match prev_state {
                None => {
                    list_items.push(IssueListItem::from(issue.state));
                }
                Some(state) => {
                    if issue.state != state {
                        list_items.push(IssueListItem::from(issue.state));
                    }
                }
            }
            prev_state = Some(issue.state);
            list_items.push(IssueListItem::from(issue));
        }

        Ok(Self {
            // issues,
            list_items,
            list_state: RefCell::new(ListState::default()),
            selected_issue: RefCell::new(None),
            // A rebuilt widget starts out of the mode; `TabView::refresh` puts
            // the mode back afterwards, the same way it puts the selection back.
            dep_mode: Mutex::new(DepMode::Off),
        })
    }

    /// Read out everything [`Self::restore`] puts back.
    fn save(&self) -> OverviewSaved {
        OverviewSaved {
            offset: self.get_list_offset(),
            // The cursor off the list state, not `get_selected`: the selection is
            // only written back by a render, and the refresh that reads this out
            // can come before the next frame has been drawn.
            issue: self.selected_issue_id(),
            dep_mode: self.dep_mode_state().clone(),
        }
    }

    /// Put back what [`Self::save`] read out, on a freshly loaded widget.
    ///
    /// One path for both modes, because a dependency toggle changes no row of the
    /// list: the list is ordered by state and creation time, and a dependency is
    /// neither, so the rows that come back are the rows that were there.  What is
    /// carried is therefore the same cursor the plain list carries, plus the mode.
    fn restore(&self, saved: OverviewSaved) {
        let OverviewSaved {
            offset,
            issue,
            dep_mode,
        } = saved;
        *self.dep_mode_state() = dep_mode;
        if let Some(issue) = issue {
            self.select_issue_by_id(&issue);
        }
        self.set_list_offset(offset);
    }

    /// The dependency handles this widget's list can name, keyed by handle and
    /// pointing at the list row that shows them.
    ///
    /// This is the snapshot-only half of naming a dependency in the preview
    /// pane.  An `Issue` carries its dependencies as bare UUIDs, so showing a
    /// readable one means resolving the UUID against something, and the only
    /// something a render pass may consult is the data it already has: opening
    /// a worktree to read one title would block the event loop on git I/O on
    /// every frame, and would put a database read inside the `Widget` trait,
    /// which has no error path for it.  The list rows are that already-held
    /// data, and they carry title and state for free.
    ///
    /// What is *not* in here is the set that matters most for dependencies:
    /// `new_in` keeps only the non-terminal states, so a dependency on an issue
    /// that is `Done` or `WontDo` - which is what a finished dependency looks
    /// like, so this is the common case and not a corner - has no row to
    /// resolve to.  Such a handle stays unresolved, and the preview shows its
    /// short UUID instead of a title; see the preview rendering in `ui.rs`.
    ///
    /// Private to the module rather than `pub(crate)`, like `list_items` itself:
    /// it hands out `&IssueListItem`, which no module outside this one can name,
    /// and the only caller is the preview rendering in the `ui` submodule.
    fn dependency_lookup(&self) -> HashMap<&IssueHandle, &IssueListItem> {
        self.list_items
            .iter()
            .filter_map(|item| match item {
                IssueListItem::Issue(issue) => Some((&issue.id, item)),
                IssueListItem::Heading(_) => None,
            })
            .collect()
    }

        /// The dependency mode, without panicking on a poisoned lock.
    ///
    /// Poisoning means some other thread panicked while holding the mutex.  This
    /// widget's state is touched from the UI thread only, so the only way to get
    /// here is a panic that was already unwinding elsewhere, and `DepMode` has no
    /// invariant a panic could have left broken - it is an enum with one String in
    /// it.  Recovering the value is therefore strictly better than the panic a
    /// `expect` would add on top of the one already happening, and a render has no
    /// way to report one.
    fn dep_mode_state(&self) -> std::sync::MutexGuard<'_, DepMode> {
        self.dep_mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Is the list in dependency selection mode?
    pub fn in_dep_mode(&self) -> bool {
        self.dep_mode_state().is_selecting()
    }

    /// The handle of the anchor whose dependencies the list is selecting, or
    /// `None` when the list is not in dependency selection mode.
    ///
    /// The handle is asked for separately from the flag because a refresh has
    /// to hand both halves to the widget that replaces this one: a mode that
    /// outlived its anchor would mark nothing and would toggle nothing.
    pub fn dep_anchor(&self) -> Option<IssueHandle> {
        self.dep_mode_state().anchor()
    }

    /// Whether the issue under the cursor is the anchor, or one of the anchor's
    /// dependencies - what the list renders each row from.
    ///
    /// The anchor's dependencies are read out of the anchor's own row, which is
    /// the same snapshot the preview names them from, so the marks on the rows and
    /// the list in the preview cannot disagree with each other.
    ///
    /// An empty set with the mode on is not an unusual state, it is the normal one
    /// to land in: a freshly filed issue depends on nothing, and that is precisely
    /// when the mode is most useful, because every `Enter` in it is then an
    /// addition.
    fn dep_rows(&self) -> DepRows {
        let Some(anchor) = self.dep_anchor() else {
            return DepRows::Off;
        };
        let mut deps = HashSet::new();
        for item in &self.list_items {
            if let IssueListItem::Issue(issue) = item
                && issue.id == anchor
            {
                if let Some(list) = &issue.dependencies {
                    deps.extend(list.iter().cloned());
                }
                break;
            }
        }
        DepRows::Selecting { anchor, deps }
    }

    /// Leave dependency selection mode, reporting whether the list was in it.
    ///
    /// This is the key handler's `d`-to-exit and, through
    /// [`TabView::exit_claimed_mode`], its `Esc`-to-exit; the anchor goes with
    /// the mode, since a mode without an anchor is not a mode.
    fn exit_dep_mode(&mut self) -> bool {
        let was = self.dep_mode_state().is_selecting();
        *self.dep_mode_state() = DepMode::Off;
        was
    }

    /// Enter dependency selection mode with the issue under the cursor as the
    /// anchor, or leave it if it is already on.
    ///
    /// With nothing under the cursor - an empty list, or the cursor sitting on a
    /// State heading, which names no issue - there is no anchor to select
    /// against, so the mode does not open rather than opening on nothing.
    fn toggle_dep_mode(&mut self) {
        if self.dep_mode_state().is_selecting() {
            *self.dep_mode_state() = DepMode::Off;
            return;
        }
        // The cursor, not `get_selected`: the selection is only written back by
        // a render, and this is reached from a key handler that a test (and the
        // event loop, between a refresh and the first frame after it) can reach
        // before any render has happened.
        if let Some(anchor) = self.selected_issue_id() {
            *self.dep_mode_state() = DepMode::Selecting { anchor };
        }
    }

    /// How many Issues this widget has loaded, ignoring State headings.
    /// A tab that has not been refreshed since the database changed still
    /// reports the old count.
    pub fn issue_count(&self) -> usize {
        self.list_items
            .iter()
            .filter(|item| matches!(item, IssueListItem::Issue(_)))
            .count()
    }

    pub fn get_list_offset(&self) -> usize {
        let s = self.list_state.borrow();
        s.offset()
    }

    pub fn set_list_offset(&self, offset: usize) {
        let mut s = self.list_state.borrow_mut();
        *s.offset_mut() = offset;
    }

    // Select the previous Issue item in the List, skipping over Heading items.
    pub fn select_previous(&self) {
        let mut s = self.list_state.borrow_mut();
        let old_index = match s.selected() {
            Some(old_index) => old_index,
            None => self.list_items.len(),
        };
        for index in (0..old_index).rev() {
            if let IssueListItem::Issue(_) = &self.list_items[index] {
                s.select(Some(index));
                if index == 1 {
                    *s.offset_mut() = 0;
                }
                return;
            }
        }
    }

    // Select the next Issue item in the List, skipping over Heading items.
    pub fn select_next(&self) {
        let mut s = self.list_state.borrow_mut();
        let old_index = s.selected().unwrap_or(0);
        for index in (old_index + 1)..self.list_items.len() {
            if let IssueListItem::Issue(_) = &self.list_items[index] {
                s.select(Some(index));
                return;
            }
        }
    }

    // Select the Issue in the List with the matching Id, or None if there's no match.
    pub fn select_issue_by_id(&self, id: &str) {
        let mut s = self.list_state.borrow_mut();
        for (index, list_item) in self.list_items.iter().enumerate() {
            if let IssueListItem::Issue(issue) = list_item
                && issue.id == id
            {
                s.select(Some(index));
                return;
            }
        }
        s.select(None);
    }

    /// Put the cursor on a row by index, State heading included.
    ///
    /// The keys never do this - `select_next` and `select_previous` skip the
    /// headings - but the index is the list state's own, and a refresh that
    /// clamps it can leave it on a heading.  `pub(crate)` so a test can put it
    /// there deliberately instead of arranging for a clamp, and read by nothing
    /// else - hence `cfg(test)`, so the binary itself does not carry a method only
    /// the tests call.
    #[cfg(test)]
    pub(crate) fn select_row(&self, index: Option<usize>) {
        self.list_state.borrow_mut().select(index);
    }

    pub fn get_selected(&self) -> Option<Entry> {
        self.selected_issue.borrow().clone()
    }

    /// The handle of the issue the cursor is on, straight off the list state.
    ///
    /// `get_selected` answers from `selected_issue`, which only a render writes
    /// back, so between a refresh and the next frame it hands back the issue the
    /// *old* widget had under the cursor.  A key that is about to change the
    /// database must not act on that, so it asks the state instead.
    fn selected_issue_id(&self) -> Option<IssueHandle> {
        let index = self.list_state.borrow().selected()?;
        match self.list_items.get(index) {
            Some(IssueListItem::Issue(issue)) => Some(issue.id.clone()),
            // A heading names no issue, and an index past the end of a list that
            // has shrunk since the state was last corrected names none either.
            Some(IssueListItem::Heading(_)) | None => None,
        }
    }

    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match key_event.code {
            KeyCode::Enter => {
                // In dependency mode the cursor is a candidate dependency, not
                // an issue to open, so Enter flips the relationship instead of
                // navigating.
                if let Some(anchor) = self.dep_anchor() {
                    let Some(dep) = self.selected_issue_id() else {
                        // The cursor is on a State heading, or on nothing at all:
                        // there is no row here to make a dependency of anything,
                        // and the issue list's Enter has never done anything in
                        // that position either.
                        return Ok(None);
                    };
                    if dep == anchor {
                        // The anchor under its own cursor would be a
                        // self-dependency.  The manager and the library both
                        // refuse that, but a keystroke that can only ever be an
                        // error should not be sent as a request at all.
                        return Ok(None);
                    }
                    return Ok(Some(UiEvent::ToggleDependency {
                        issue: anchor,
                        dep: dep.clone(),
                    }));
                }
                if let Some(issue) = self.get_selected() {
                    Ok(Some(UiEvent::View(issue)))
                } else {
                    Ok(None)
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.select_next();
                Ok(None)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.select_previous();
                Ok(None)
            }
            KeyCode::Char('q') => Ok(Some(UiEvent::Quit)),
            KeyCode::Char('n') => Ok(Some(UiEvent::NewIssue)),
            KeyCode::Char('c') => {
                if let Some(issue) = self.get_selected() {
                    Ok(Some(UiEvent::AddComment(issue.id)))
                } else {
                    Ok(None)
                }
            }
            KeyCode::Char('e') => {
                if let Some(event) = self.get_selected() {
                    Ok(Some(UiEvent::EditDescription(event.id)))
                } else {
                    Ok(None)
                }
            }
            // `d` is the mode's one key in both directions.  It is not bound in
            // the detail view, so the mode belongs to the list alone.
            KeyCode::Char('d') => {
                self.toggle_dep_mode();
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

/// Whether the issue list is selecting dependencies, and against which issue.
///
/// The mode lives in a [`Mutex`] rather than a [`RefCell`] like everything else
/// in this widget for one reason: the widget is rebuilt on every refresh
/// ([`TabView::refresh`]), and a `RefCell` borrow panics when a value taken out
/// of one is still held while another borrow starts.  A refresh takes the
/// selected handle and the mode out of the old widget and hands them to the new
/// one, so those borrows overlap - and the panic lands in the middle of a frame
/// draw, where nothing can report it usefully.  A `Mutex` hands out a copy of a
/// `Copy` state instead, cannot be double-borrowed by one thread, and is not
/// held across a database read or an await, so it cannot deadlock either: like
/// every other piece of state in this widget it is touched only from the UI
/// thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepMode {
    /// Plain issue list: `Enter` opens the issue under the cursor.
    Off,
    /// Selecting dependencies of the anchor issue.
    Selecting {
        /// The anchor whose dependencies are being selected: the issue that was
        /// under the cursor when `d` was pressed, and the issue every
        /// [`UiEvent::ToggleDependency`] from here names first.
        anchor: IssueHandle,
    },
}

impl DepMode {
    fn is_selecting(&self) -> bool {
        matches!(self, Self::Selecting { .. })
    }

    fn anchor(&self) -> Option<IssueHandle> {
        match self {
            Self::Selecting { anchor } => Some(anchor.clone()),
            Self::Off => None,
        }
    }
}

/// What one overview widget carries across the rebuild that
/// [`TabView::refresh`] performs.
///
/// The rebuild throws the widget away and loads a new one from the branch, so
/// everything the user was in the middle of has to be read out of the old one
/// first and handed to the replacement - the same reason the selection and the
/// scroll offset were already carried over, and the reason a dependency mode
/// that lived only in the widget would die on the first toggle.
///
#[derive(Debug)]
struct OverviewSaved {
    /// How far the list was scrolled down.
    offset: usize,
    /// The issue the cursor was on, if it was on one.
    ///
    /// The cursor is carried as an issue and not as a row index, so a refresh that
    /// puts a row above the cursor - a new issue filed with `n`, or one that moved
    /// state group - leaves it on the issue it was on rather than on whatever slid
    /// underneath it.  An issue that has left the list altogether, because it
    /// reached a terminal state, leaves the cursor nowhere: the row it stood on is
    /// genuinely gone.
    issue: Option<IssueHandle>,
    /// The dependency mode, and its anchor.
    dep_mode: DepMode,
}

/// What the render pass needs to know about dependency mode, for one frame.
///
/// Taken out of the widget once per frame and then read by every row, rather than
/// reached back into the widget per row: the render borrows the list state
/// mutably to draw with, and a row that asked the widget for the mode as it went
/// would borrow it again from inside that.  It owns its two pieces for the same
/// reason - there is no borrow of the widget that may live past this call.
#[derive(Debug)]
pub enum DepRows {
    /// Not in dependency mode: no row is marked.
    Off,
    /// In dependency mode against `anchor`, with `deps` the anchor's dependencies
    /// as this widget's snapshot of them holds them.
    Selecting {
        anchor: IssueHandle,
        deps: HashSet<IssueHandle>,
    },
}

#[derive(Debug, Clone)]
#[allow(unused)]
pub struct CommentEntry {
    uuid: String,
    author: String,
    creation_time: chrono::DateTime<chrono::Local>,
    description: String,
}

impl CommentEntry {
    pub fn new_from_comment(comment: &Comment) -> Self {
        CommentEntry {
            uuid: comment.uuid.clone(),
            author: comment.author.clone(),
            creation_time: comment.creation_time,
            description: comment.description.clone(),
        }
    }
}

#[derive(Debug, Clone)]
#[allow(unused)]
pub struct CommentsList {
    comments: Vec<Comment>,
    // safety: this is only accessed from the UI thread
    list_state: RefCell<tui_widget_list::ListState>,
    selected_comment: RefCell<Option<Comment>>,
}

impl CommentsList {
    pub fn new_in(target: &RepoTarget, entry: Entry) -> Result<Self, Error> {
        let issues = target.open()?;

        if let Some(issue) = issues.get_issue(&entry.id) {
            let comments = issue.get_comments();
            Ok(Self {
                comments,
                list_state: RefCell::new(tui_widget_list::ListState::default()),
                selected_comment: RefCell::new(None),
            })
        } else {
            Err(Error::InvalidIssue)
        }
    }

    pub fn scroll_down(&self) {
        self.list_state.borrow_mut().previous();
    }

    pub fn scroll_up(&self) {
        self.list_state.borrow_mut().next();
    }
}

#[derive(Debug)]
pub struct IssueDetailWidget {
    issue: Entry,
    comments: CommentsList,
}

impl IssueDetailWidget {
    pub fn new_in(target: &RepoTarget, issue: Entry) -> Result<Self, Error> {
        let comments = CommentsList::new_in(target, issue.clone())?;
        Ok(Self { issue, comments })
    }
    pub fn scroll_up(&self) {
        self.comments.scroll_up();
    }
    pub fn scroll_down(&self) {
        self.comments.scroll_down();
    }
    pub fn get_issue(&self) -> Entry {
        self.issue.clone()
    }
    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match key_event.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_up();
                Ok(None)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_down();
                Ok(None)
            }
            KeyCode::Char('c') => Ok(Some(UiEvent::AddComment(self.issue.id.clone()))),
            KeyCode::Char('e') => Ok(Some(UiEvent::EditDescription(self.issue.id.clone()))),
            KeyCode::Char('q') => Ok(Some(UiEvent::Quit)),
            _ => Ok(None),
        }
    }
}

/// The database mutations that entui's keys trigger.
///
/// It holds no per-repo state: every operation names the `RepoTarget` it
/// applies to, because with several repositories on screen a key mutates only
/// the repo of the tab it was pressed in.
#[derive(Debug, Default)]
pub struct EntManager {}

impl EntManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(&self, target: &RepoTarget) -> Result<(), Error> {
        let issues = target.open_mut()?;
        entomologist::git::sync(issues.path(), target.remote(), target.branch())?;
        Ok(())
    }

    pub fn create_issue(&self, target: &RepoTarget) -> Result<(), Error> {
        let issues = target.open_mut()?;
        match entomologist::issue::Issue::new(issues.path(), &None) {
            Ok(_issue) => (),
            Err(entomologist::IssueError::EmptyDescription) => (), // user changed their mind, no new issue
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    pub fn add_comment(&self, target: &RepoTarget, issue_id: &IssueHandle) -> Result<(), Error> {
        let mut issues = target.open_mut()?;
        if let Some(issue) = issues.get_issue_mut(issue_id) {
            issue.add_comment(&None)?;
            Ok(())
        } else {
            Err(Error::InvalidIssue)
        }
    }

    pub fn add_tag(
        &self,
        target: &RepoTarget,
        issue_id: &IssueHandle,
        tag: &str,
    ) -> Result<(), Error> {
        if tag.is_empty() {
            return Err(Error::InvalidTag);
        }
        let mut issues = target.open_mut()?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        if let Some(tag) = tag.strip_prefix('-') {
            issue.remove_tag(tag)?;
        } else {
            issue.add_tag(tag)?;
        }
        Ok(())
    }

    pub fn set_state(
        &self,
        target: &RepoTarget,
        issue_id: &IssueHandle,
        new_state: State,
    ) -> Result<(), Error> {
        let mut issues = target.open_mut()?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.set_state(new_state)?;
        Ok(())
    }

    pub fn assign(
        &self,
        target: &RepoTarget,
        issue_id: &IssueHandle,
        assignee: Option<&str>,
    ) -> Result<(), Error> {
        let mut issues = target.open_mut()?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.set_assignee(assignee)?;
        Ok(())
    }

    pub fn edit_issue(&self, target: &RepoTarget, issue_id: &IssueHandle) -> Result<(), Error> {
        let mut issues = target.open_mut()?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.edit_description()?;
        Ok(())
    }

    /// Toggle whether `dep_id` is one of `issue_id`'s dependencies.
    ///
    /// Whether this adds or removes is decided *here*, from the committed
    /// state, rather than by the caller: the widget that asks for a toggle
    /// only says "flip this", and whatever it had highlighted came from a list
    /// it loaded some keystrokes ago.  So the mut session's own deserialized
    /// `dependencies` - the anchor issue as committed at the moment this
    /// session opened, which is what `open_mut()` re-reads from the branch -
    /// is the thing consulted, never a UI snapshot.  Deciding from stale state
    /// would turn a toggle into a no-op or a spurious `DepNotFound` whenever
    /// another process or another tab changed the list in between.
    ///
    /// The consequence is that neither of the library's two dependency errors
    /// is reachable in ordinary operation: `add_dependency` is only called when
    /// the dependency is absent (so its idempotent early-return never fires),
    /// and `remove_dependency` only when it is present (so `DepNotFound` cannot
    /// fire), while `DepSelf` is refused above before any session is opened.
    /// That is a consequence and not a contract, though - a concurrent writer
    /// could still slip between the check and the act - so any library error
    /// is returned as an `Error` like every other mutation here, and the event
    /// loop's existing `?` path reports it rather than the TUI panicking.
    pub fn toggle_dependency(
        &self,
        target: &RepoTarget,
        issue_id: &IssueHandle,
        dep_id: &IssueHandle,
    ) -> Result<(), Error> {
        if issue_id == dep_id {
            return Err(Error::SelfDependency);
        }
        let mut issues = target.open_mut()?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        if issue
            .dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains(dep_id))
        {
            issue.remove_dependency(dep_id.clone())?;
        } else {
            issue.add_dependency(dep_id.clone())?;
        }
        Ok(())
    }
}
