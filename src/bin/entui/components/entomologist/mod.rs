pub mod ui;

use core::cell::RefCell;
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

    /// Reload this tab's body from its repo, keeping the selected issue and
    /// the scroll position where they were.
    pub fn refresh(&mut self, target: &RepoTarget) {
        match self {
            TabView::Overview(widget) => {
                let selected = widget.get_selected();
                let offset = widget.get_list_offset();
                *self = match OverviewWidget::new_in(target) {
                    Ok(inner) => {
                        if let Some(selected) = selected {
                            inner.select_issue_by_id(&selected.id);
                            inner.set_list_offset(offset);
                        }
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

impl From<&IssueListItem> for ratatui::widgets::ListItem<'_> {
    fn from(value: &IssueListItem) -> Self {
        match value {
            IssueListItem::Heading(state) => {
                let s = format!("\n--- {state} ---\n\n").to_uppercase();
                ratatui::widgets::ListItem::new(
                    ratatui::text::Text::from(s).style(ratatui::style::Style::default().bold()),
                )
            }
            IssueListItem::Issue(issue) => {
                let title = issue.title();
                let comments = match issue.comments.len() {
                    0 => String::from("    "),
                    n => format!("🗨️ {n}"),
                };
                ratatui::widgets::ListItem::new(format!("{comments}  {title}"))
            }
        }
    }
}

#[derive(Debug)]
pub struct OverviewWidget {
    // issues: Issues,

    // This is the contents of the List in the main "Issue List" view. It
    // contains Heading (showing State) and Issue (showing an Issue).
    list_items: Vec<IssueListItem>,

    // safety: this is only accessed from the UI thread
    list_state: RefCell<ListState>,
    selected_issue: RefCell<Option<Entry>>,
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
        })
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

    pub fn get_selected(&self) -> Option<Entry> {
        self.selected_issue.borrow().clone()
    }
    pub fn handle_key_events(
        &mut self,
        key_event: KeyEvent,
    ) -> color_eyre::Result<Option<UiEvent>> {
        match key_event.code {
            KeyCode::Enter => {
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
            _ => Ok(None),
        }
    }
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
}
