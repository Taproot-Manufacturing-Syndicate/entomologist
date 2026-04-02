use crate::components::entomologist::{EntManager, CommentsList, Entry, IssueDetailWidget, OverviewWidget, StateSelectorWidget, TextEntryPopup};
use crate::event::{AppEvent, Event, EventHandler, EventManager};
use ratatui::DefaultTerminal;

use ratatui::crossterm::event::KeyEvent;
use crossterm::{cursor, terminal::{enable_raw_mode, disable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen}, event::{KeyCode, KeyModifiers}};
use thiserror::Error;

use std::io::{Stdout, stdout};


#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    EntError(#[from] crate::components::entomologist::Error),
}

/// view states
#[derive(Debug)]
pub enum ViewState {
    Overview(OverviewWidget),
    IssueDetail(IssueDetailWidget),
}

impl Default for ViewState {
    fn default() -> Self {
        // TODO: unwrap as lazy
        ViewState::Overview(OverviewWidget::new().unwrap())
    }
}

impl ViewState {
    pub fn refresh(&mut self) {
        match self {
            ViewState::Overview(inner) => {
                let selected_entry = inner.get_selected();
                let list_offset = inner.get_list_offset();
                *inner = OverviewWidget::new().unwrap();
                if let Some(selected_entry) = selected_entry {
                    inner.select_issue_by_id(&selected_entry.id);
                    inner.set_list_offset(list_offset);
                }
            }
            ViewState::IssueDetail(inner) => {
                let issues = entomologist::Issues::new_from_git("entomologist-data").unwrap();
                let issue = issues.get_issue(&inner.get_issue().id).unwrap();
                let entry = Entry::new_from_id_issue(&issue.id.clone(), issue);
                *inner = IssueDetailWidget::new(entry).unwrap();
            }
        }
    }

    pub fn scroll_up(&self) {
        match &self {
            ViewState::Overview(widget) => {
                widget.select_next();
            }
            ViewState::IssueDetail(widget) => {
                widget.scroll_up();
            },
        }
    }
    pub fn scroll_down(&self) {
        match &self {
            ViewState::Overview(widget) => {
                widget.select_previous();
            }
            ViewState::IssueDetail(widget) => {
                widget.scroll_down();
            }
        }
    }

    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<Option<AppEvent>> {
        match self {
            ViewState::Overview(widget) => {
                widget.handle_key_events(key_event)
            }
            ViewState::IssueDetail(widget) => {
                widget.handle_key_events(key_event)
            }
        }
    }
}

#[derive(Debug)]
pub enum PopupState<'a> {
    StateSelection{inner_widget: StateSelectorWidget},
    TagEntry{inner_widget: TextEntryPopup<'a>},
    AssigneeEntry{inner_widget: TextEntryPopup<'a>},
}

impl PopupState<'_> {
    fn scroll_up(&self) {
        match &self {
            PopupState::StateSelection{ inner_widget } => {
                inner_widget.scroll_up();
            }
            _ => {}
        }
    }
    fn scroll_down(&self) {
        match &self {
            PopupState::StateSelection{ inner_widget } => {
                inner_widget.scroll_down();
            }
            _ => {}
        }
    }
    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<Option<AppEvent>> {
        match self {
            PopupState::StateSelection{inner_widget} => {
                inner_widget.handle_key_events(key_event)
            }
            PopupState::TagEntry{inner_widget} => {
                inner_widget.handle_key_events(key_event)
            }
            PopupState::AssigneeEntry{inner_widget} => {
                inner_widget.handle_key_events(key_event)
            }
            _ => {                
                Ok(None)
            }
        }
    }
}

#[derive(Debug)]
pub struct ViewManager<'a> {
    // TODO: make these not need publicity
    pub view_state: ViewState,
    pub popup_state: Option<PopupState<'a>>,
}

impl Default for ViewManager<'_> {
    fn default() -> Self {
        Self {
            view_state: ViewState::default(),
            popup_state: None,
        }
    }
}

impl ViewManager<'_> {
    /// Called when the underlying Issues has changed and the view needs
    /// to refresh to reflect the new underlying data.
    pub fn refresh(&mut self) {
        self.view_state.refresh();
    }

    pub fn view_issue(&mut self, issue: Entry) {
        if let Ok(widget) = IssueDetailWidget::new(issue) {
            self.view_state = ViewState::IssueDetail(widget);
        }
    }
    
    pub fn scroll_up(&self) {
        if let Some(popup_state) = &self.popup_state {
            popup_state.scroll_up();
        } else {
            self.view_state.scroll_up();
        }
    }

    pub fn scroll_down(&self) {
        if let Some(popup_state) = &self.popup_state {
            popup_state.scroll_down();
        } else {
            self.view_state.scroll_down();
        }
    }
    // TODO: make this not need mutability
    pub fn escape(&mut self) {
        if let Some(_) = self.popup_state {            
            self.popup_state = None;
        }
        else {
            self.view_state = ViewState::default();
        }
    }

    pub fn enter(&mut self) {
        if let Some(popup_state) = &self.popup_state {
            match popup_state {
                PopupState::StateSelection {inner_widget} => {
                    let state = inner_widget.get_selected();
                    // TODO: this is super gross
                    match &self.view_state {
                        ViewState::Overview(widget) => {
                            if let Some(mut issue) = widget.get_selected() {
                                issue.state = state;
                                // TODO: handle this error
                                issue.write_issue_to_db();
                            }
                        }
                        ViewState::IssueDetail(widget) => {
                                // TODO: yuck - don't clone here. 
                                let mut tmp_issue = widget.get_issue();
                                tmp_issue.state = state;
                                // TODO: handle this error
                                tmp_issue.write_issue_to_db();
                        }
                    }
                }
                _ => {}
            }
            self.popup_state = None;
        }
        else {
            match &self.view_state {    
                ViewState::Overview(widget) => {
                    if let Some(issue) = widget.get_selected() {
                        if let Ok(widget) = IssueDetailWidget::new(issue) {
                            self.view_state = ViewState::IssueDetail(widget);
                        }
                    }
                }
                ViewState::IssueDetail(_) => {
                }
            }
        }
    }

    pub fn issue_state_popup_toggle(&mut self) {
        if let Some(issue) = self.get_selected_issue() {
            match &self.popup_state {
                Some(_) => self.popup_state = None,
                None => self.popup_state = Some(PopupState::StateSelection{inner_widget: StateSelectorWidget::new(issue)}),
            }
        }
    }

    pub fn show_tag_popup(&mut self) {
        self.popup_state = Some(PopupState::TagEntry {
            inner_widget: TextEntryPopup::new(
                "ADD/REMOVE TAGS",
                "enter tag to add or -tag to remove",
                |s| crate::event::AppEvent::Tag(s),
            ),
        });
    }

    pub fn show_assignee_popup(&mut self) {
        self.popup_state = Some(PopupState::AssigneeEntry {
            inner_widget: TextEntryPopup::new(
                "SET/REMOVE ASSIGNEE",
                "enter assignee, or leave blank to un-assign",
                |s| crate::event::AppEvent::Assign(s),
            ),
        });
    }

    pub fn get_selected_issue(&self) -> Option<Entry> {
        match &self.view_state {
                ViewState::Overview(widget) => {
                    widget.get_selected()
                }
                ViewState::IssueDetail(widget) => {
                    Some(widget.get_issue())
                }
            
        }
    }

    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<Option<AppEvent>> {
        // first, handle view-manager key events:        
        match key_event.code {
            KeyCode::Esc => {
                self.escape();
                Ok(None)
            }
            // pass everything else off to the other sub-systems 
            key => {
                if let Some(popup_state) = &mut self.popup_state {
                    popup_state.handle_key_events(key_event)
                } else {
                    // TODO: this is still kind of gross, move these handlers
                    // elsewhere maybe
                    match key {
                        KeyCode::Char('s') => {
                            if key_event.modifiers == KeyModifiers::CONTROL {
                                Ok(Some(AppEvent::Sync))
                            } else {
                                self.issue_state_popup_toggle();
                                Ok(None)
                            }
                        }
                        KeyCode::Char('t') => {
                            self.show_tag_popup();
                            Ok(None)
                        }
                        KeyCode::Char('a') => {
                            self.show_assignee_popup();
                            Ok(None)
                        }
                        _ => self.view_state.handle_key_events(key_event)
                    }
                }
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
    pub fn stop_tui(&mut self, terminal: &mut DefaultTerminal) -> color_eyre::Result<()> {
        self.events.stop();
        crossterm::execute!(stdout(), LeaveAlternateScreen, cursor::Hide)?;
        disable_raw_mode()?;
        Ok(())
    }
    /// Constructs a new instance of [`App`].
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            running: true,
            events: EventManager::new(),
            // TODO: .unwrap() as laziness
            view_manager: ViewManager::default(),
            ent_manager: EntManager::new("origin", "entomologist-data"),
        })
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
                Event::App(app_event) => match app_event {
                    AppEvent::Quit => self.quit(),
                    AppEvent::Sync => {
                        self.ent_manager.sync();
                    }
                    AppEvent::NewIssue => {
                        self.stop_tui(&mut terminal)?;
                        self.ent_manager.create_issue()?;                
                        self.start_tui(&mut terminal)?;
                    }
                    AppEvent::AddComment(issue_id) => {
                        self.stop_tui(&mut terminal)?;
                        self.ent_manager.add_comment(&issue_id)?;                
                        self.start_tui(&mut terminal)?;
                    }
                    AppEvent::Tag(tag_string) => {
                        if let Some(issue) = self.view_manager.get_selected_issue() {
                            self.ent_manager.add_tag(&issue.id, &tag_string)?;
                            self.view_manager.refresh();
                        }
                    }
                    AppEvent::Assign(assign_string) => {
                        if let Some(issue) = self.view_manager.get_selected_issue() {
                            self.ent_manager.assign(&issue.id, &assign_string)?;
                        }
                    }
                    AppEvent::SetState(new_state) => {
                        if let Some(issue) = self.view_manager.get_selected_issue() {
                            self.ent_manager.set_state(&issue.id, new_state)?;
                        }
                    }
                    AppEvent::View(entry) => {
                        self.view_manager.view_issue(entry);
                    }
                },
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
            key => {
                // cursed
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
