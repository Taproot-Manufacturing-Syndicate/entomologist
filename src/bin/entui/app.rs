use crate::components::entomologist::{EntManager, CommentsList, Entry, IssuesList, StateSelectorWidget, TagEntryWidget};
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
    Overview {
        issue_list: IssuesList,
    },
    Issue {
        issue: Entry,
        comments: CommentsList,
    },
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState::Overview {
            // TODO: unwrap as lazy
            issue_list: IssuesList::new().unwrap(),
        }
    }
}

impl ViewState {
    pub fn scroll_up(&self) {
        match &self {
            ViewState::Overview {issue_list} => {
                issue_list.select_next();
            }
            ViewState::Issue{comments, ..} => {
                comments.scroll_up();
            },
        }
    }
    pub fn scroll_down(&self) {
        match &self {
            ViewState::Overview {issue_list} => {
                issue_list.select_previous();
            }
            ViewState::Issue{comments, ..} => {
                comments.scroll_down();
            }
        }
    }
}

#[derive(Debug)]
pub enum PopupState<'a> {
    StateSelection{inner_widget: StateSelectorWidget},
    TagEntry{inner_widget: TagEntryWidget<'a>},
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
        match &self {
            PopupState::TagEntry{inner_widget} => {
                match key_event.code {
                    KeyCode::Enter => {
                        let text = inner_widget.get_tag_string();
                        Ok(Some(AppEvent::Tag(text)))
                    },
                    _ => {
                        inner_widget.input(key_event);
                        Ok(None)
                    }
                }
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
                        ViewState::Overview {issue_list} => {
                            if let Some(mut issue) = issue_list.get_selected() {
                                issue.state = state;
                                // TODO: handle this error
                                issue.write_issue_to_db();
                            }
                        }
                        ViewState::Issue{issue, ..} => {
                                // TODO: yuck - don't clone here. 
                                let mut tmp_issue = issue.clone();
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
                ViewState::Overview {issue_list} => {
                    if let Some(issue) = issue_list.get_selected() {
                        if let Ok(comments) = CommentsList::new(issue.clone()) {
                            self.view_state = ViewState::Issue { issue, comments };
                        }
                    }
                }
                ViewState::Issue{..} => {
                }
            }
        }
    }

    pub fn issue_state_popup_toggle(&mut self) {
         match &self.popup_state {
             Some(_) => self.popup_state = None,
             None => self.popup_state = Some(PopupState::StateSelection{inner_widget: StateSelectorWidget::new()}),
         }
    }

    pub fn show_tag_popup(&mut self) {
        self.popup_state = Some(PopupState::TagEntry{inner_widget: TagEntryWidget::new()});
    }

    pub fn get_selected_issue(&self) -> Option<Entry> {
        match &self.view_state {
                ViewState::Overview {issue_list} => {
                    issue_list.get_selected()
                }
                ViewState::Issue{issue, ..} => {
                    Some(issue.clone())
                }
            
        }
    }

    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<Option<AppEvent>> {
        if let Some(popup_state) = &mut self.popup_state {
           popup_state.handle_key_events(key_event)
        } else {
            Ok(None)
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

    pub redirect_text: bool,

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
            redirect_text: false,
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
                    AppEvent::AddComment => {
                        self.stop_tui(&mut terminal)?;
                        if let Some(issue) = self.view_manager.get_selected_issue() {
                            self.ent_manager.add_comment(&issue.id)?;                
                        }
                        self.start_tui(&mut terminal)?;
                    }
                    AppEvent::Tag(tag_string) => {
                        if let Some(issue) = self.view_manager.get_selected_issue() {
                            self.ent_manager.add_tag(&issue.id, &tag_string)?;
                        }
                    }
                },
            }
        }
        Ok(())
    }

    /// Handles the key events and updates the state of [`App`].
    pub fn handle_key_events(&mut self, key_event: KeyEvent) -> color_eyre::Result<()> {
        if self.redirect_text {
            match key_event.code {
                KeyCode::Esc => {
                    self.view_manager.escape();
                    self.redirect_text = false;
                }
                _ => {
                    // cursed
                    if let Some(event) = self.view_manager.handle_key_events(key_event)? {
                        // TODO: this doesn't belong here
                        self.view_manager.escape();
                        self.redirect_text = false;
                        self.events.send(event);
                    }
                }
            }
        }
        else {
            match key_event.code {
                KeyCode::Enter => {
                    self.view_manager.enter();
                }
                KeyCode::Esc => {
                    self.view_manager.escape();
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.view_manager.scroll_up();
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.view_manager.scroll_down();
                }
                KeyCode::Char('q') => self.events.send(AppEvent::Quit),
                KeyCode::Char('c' | 'C') if key_event.modifiers == KeyModifiers::CONTROL => {
                    self.events.send(AppEvent::Quit)
                }
                KeyCode::Char('n') => {
                    self.events.send(AppEvent::NewIssue);
                }
                KeyCode::Char('c') => {
                    self.events.send(AppEvent::AddComment);
                }
                KeyCode::Char('s') => {
                    if key_event.modifiers == KeyModifiers::CONTROL {
                        self.events.send(AppEvent::Sync);
                    } else {
                        self.view_manager.issue_state_popup_toggle();
                    }
                }
                KeyCode::Char('e') => {
                    todo!("edit issue or comment");
                }
                KeyCode::Char('t') => {
                    self.redirect_text = true;
                    self.view_manager.show_tag_popup();
                    // todo!("add tags to issue");
                }
                KeyCode::Char('a') => {
                    todo!("add assignee to issue");
                }
                // Other handlers you could add here.
                _ => {}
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
