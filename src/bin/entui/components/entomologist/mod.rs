pub mod ui;

use core::cell::RefCell;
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
use crate::event::AppEvent;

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

#[derive(Debug, Clone)]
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

    // TODO: move this to the ent manager
    pub fn write_issue_to_db(&self) -> Result<(), Error> {
        let git_ref = "entomologist-data";
        let mut issues = IssuesMut::new_from_git(git_ref)?;

        // TODO: for now only update state
        if let Some(issue) = issues.get_issue_mut(&self.id) {
            issue.set_state(self.state)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct TextEntryPopup<'a> {
    pub title: String,
    pub placeholder_text: String,
    pub textarea: RefCell<TextArea<'a>>,
    pub make_done_event: fn(String) -> crate::event::AppEvent,
}

impl TextEntryPopup<'_> {
    pub fn new(
        title: &str,
        placeholder_text: &str,
        make_done_event: fn(String) -> crate::event::AppEvent,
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
    ) -> color_eyre::Result<Option<AppEvent>> {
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
    ) -> color_eyre::Result<Option<AppEvent>> {
        match key_event.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_up();
                Ok(None)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_down();
                Ok(None)
            }
            KeyCode::Enter => Ok(Some(AppEvent::SetState(self.get_selected()))),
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
    pub fn new() -> Result<Self, Error> {
        let git_ref = "entomologist-data";
        let issues = entomologist::Issues::new_from_git(git_ref)?;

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
    ) -> color_eyre::Result<Option<AppEvent>> {
        match key_event.code {
            KeyCode::Enter => {
                if let Some(issue) = self.get_selected() {
                    Ok(Some(AppEvent::View(issue)))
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
            KeyCode::Char('q') => Ok(Some(AppEvent::Quit)),
            KeyCode::Char('n') => Ok(Some(AppEvent::NewIssue)),
            KeyCode::Char('c') => {
                if let Some(issue) = self.get_selected() {
                    Ok(Some(AppEvent::AddComment(issue.id)))
                } else {
                    Ok(None)
                }
            }
            KeyCode::Char('e') => {
                if let Some(event) = self.get_selected() {
                    Ok(Some(AppEvent::EditDescription(event.id)))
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
    pub fn new(entry: Entry) -> Result<Self, Error> {
        let git_ref = "entomologist-data";
        let issues = entomologist::Issues::new_from_git(git_ref)?;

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
    pub fn new(issue: Entry) -> Result<Self, Error> {
        let comments = CommentsList::new(issue.clone())?;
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
    ) -> color_eyre::Result<Option<AppEvent>> {
        match key_event.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_up();
                Ok(None)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_down();
                Ok(None)
            }
            KeyCode::Char('c') => {
                Ok(Some(AppEvent::AddComment(self.issue.id.clone())))
            }
            KeyCode::Char('e') => {
                Ok(Some(AppEvent::EditDescription(self.issue.id.clone())))
            }
            KeyCode::Char('q') => Ok(Some(AppEvent::Quit)),
            _ => Ok(None),
        }
    }
}

#[derive(Debug)]
pub struct EntManager {
    remote: String,
    git_ref: String,
}

impl EntManager {
    pub fn new(remote: &str, git_ref: &str) -> Self {
        Self {
            remote: String::from(remote),
            git_ref: String::from(git_ref),
        }
    }

    pub fn sync(&self) -> Result<(), Error> {
        let issues = IssuesMut::new_from_git(&self.git_ref)?;
        entomologist::git::sync(issues.path(), &self.remote, &self.git_ref)?;
        Ok(())
    }

    pub fn create_issue(&self) -> Result<(), Error> {
        let issues = IssuesMut::new_from_git(&self.git_ref)?;
        match entomologist::issue::Issue::new(issues.path(), &None) {
            Ok(_issue) => (),
            Err(entomologist::IssueError::EmptyDescription) => (), // user changed their mind, no new issue
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    pub fn add_comment(&self, issue_id: &IssueHandle) -> Result<(), Error> {
        let mut issues = IssuesMut::new_from_git(&self.git_ref)?;
        if let Some(issue) = issues.get_issue_mut(issue_id) {
            issue.add_comment(&None)?;
            Ok(())
        } else {
            Err(Error::InvalidIssue)
        }
    }

    pub fn add_tag(&self, issue_id: &IssueHandle, tag: &str) -> Result<(), Error> {
        if tag.is_empty() {
            return Err(Error::InvalidTag);
        }
        let mut issues = IssuesMut::new_from_git(&self.git_ref)?;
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

    pub fn set_state(&self, issue_id: &IssueHandle, new_state: State) -> Result<(), Error> {
        let mut issues = IssuesMut::new_from_git(&self.git_ref)?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.set_state(new_state)?;
        Ok(())
    }

    pub fn assign(&self, issue_id: &IssueHandle, assignee: Option<&str>) -> Result<(), Error> {
        let mut issues = IssuesMut::new_from_git(&self.git_ref)?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.set_assignee(assignee)?;
        Ok(())
    }

    pub fn edit_issue(&self, issue_id: &IssueHandle) -> Result<(), Error> {
        let mut issues = entomologist::IssuesMut::new_from_git(&self.git_ref)?;
        let Some(issue) = issues.get_issue_mut(issue_id) else {
            return Err(Error::InvalidIssue);
        };
        issue.edit_description()?;
        Ok(())
    }
}
