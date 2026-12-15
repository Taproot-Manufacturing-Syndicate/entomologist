use color_eyre::eyre::OptionExt;
use color_eyre::eyre::eyre;
use crossterm::event::EventStream;
use futures::{FutureExt, StreamExt};
// use ratatui::crossterm;
use crossterm::event::Event as CrosstermEvent;
use std::time::Duration;
use tokio::sync::mpsc;

use crate::components::entomologist::Entry;

use entomologist::issue::IssueHandle;

/// The frequency at which tick events are emitted.
const TICK_FPS: f64 = 0.1;

/// Representation of all possible events.
#[derive(Clone, Debug)]
pub enum Event {
    /// An event that is emitted on a regular schedule.
    ///
    /// Use this event to run any code which has to run outside of being a direct response to a user
    /// event. e.g. polling exernal systems, updating animations, or rendering the UI based on a
    /// fixed frame rate.
    Tick,
    /// Crossterm events.
    ///
    /// These events are emitted by the terminal.
    Crossterm(CrosstermEvent),
    /// Application events.
    ///
    /// Use this event to emit custom events that are specific to your application.
    App(AppEvent),
}

/// An event produced by a widget or a popup.
///
/// Widgets don't know which repository the user is looking at, so they emit
/// one of these and [`crate::app::ViewManager`] turns it into an
/// [`AppEvent`] by adding the tab (and therefore the repo) it came from.
#[derive(Clone, Debug)]
pub enum UiEvent {
    /// Quit the application.
    Quit,
    Sync,
    NewIssue,
    AddComment(IssueHandle),
    SetState(entomologist::issue::State),
    Tag(String),
    Assign(Option<String>),
    EditDescription(IssueHandle),
    /// Toggle whether `dep` is a dependency of `issue`, as described on
    /// [`DbEvent::ToggleDependency`] - which is what this turns into.
    ToggleDependency {
        issue: IssueHandle,
        dep: IssueHandle,
    },
    View(Entry),
}

/// An event that reads and writes one repository's issue database.
#[derive(Clone, Debug, PartialEq)]
pub enum DbEvent {
    Sync,
    NewIssue,
    AddComment(IssueHandle),
    SetState(entomologist::issue::State),
    Tag(String),
    Assign(Option<String>),
    EditDescription(IssueHandle),
    /// Toggle whether `dep` is one of `issue`'s dependencies.
    ///
    /// This is the one database event that carries two issue handles, and the
    /// reason is that the other two arguments it could name are already taken:
    /// every other variant here mutates the *selected* issue, which the event
    /// loop reads out of the tab's view, so none of them needs to say which
    /// issue it means.  A dependency is different - it names two issues at
    /// once, the anchor whose `dependencies` list changes and the candidate
    /// dependency sitting under the cursor - and neither of the two can be
    /// inferred from the selection: the selection is the *candidate*, while the
    /// mutation lands on the anchor.  Guessing wrong would silently attach a
    /// dependency to the wrong issue, so both handles travel with the event and
    /// the handler passes them straight through.
    ToggleDependency {
        issue: IssueHandle,
        dep: IssueHandle,
    },
}

/// Application events.
///
/// You can extend this enum with your own custom events.
///
/// `PartialEq` exists so the tests can assert which repo an event was
/// stamped with; nothing in the app needs to compare events.
#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    /// Quit the application.
    Quit,
    /// An event that touches a repository's issue database, carrying the
    /// index of the tab (and so the repo) it was produced in.  Without the
    /// index a key pressed in one tab would mutate whichever repo the
    /// event loop happened to be pointed at.
    Db(usize, DbEvent),
    /// Show an issue's detail view in the tab that asked for it.  This only
    /// touches the tab it comes from, which the view manager knows, so it
    /// needs no index.
    View(Entry),
}

impl AppEvent {
    /// Stamp a widget's event with the index of the tab it came from.
    pub fn stamp(repo: usize, event: UiEvent) -> AppEvent {
        match event {
            UiEvent::Quit => AppEvent::Quit,
            UiEvent::View(entry) => AppEvent::View(entry),
            UiEvent::Sync => AppEvent::Db(repo, DbEvent::Sync),
            UiEvent::NewIssue => AppEvent::Db(repo, DbEvent::NewIssue),
            UiEvent::AddComment(id) => AppEvent::Db(repo, DbEvent::AddComment(id)),
            UiEvent::SetState(state) => AppEvent::Db(repo, DbEvent::SetState(state)),
            UiEvent::Tag(tag) => AppEvent::Db(repo, DbEvent::Tag(tag)),
            UiEvent::Assign(assignee) => AppEvent::Db(repo, DbEvent::Assign(assignee)),
            UiEvent::EditDescription(id) => AppEvent::Db(repo, DbEvent::EditDescription(id)),
            UiEvent::ToggleDependency { issue, dep } => {
                AppEvent::Db(repo, DbEvent::ToggleDependency { issue, dep })
            }
        }
    }
}

#[derive(Debug)]
pub struct EventManager {
    handler: Option<EventHandler>,
}

impl EventManager {
    pub fn new() -> Self {
        Self { handler: None }
    }

    pub fn start(&mut self) {
        self.handler = Some(EventHandler::new());
    }

    pub fn stop(&mut self) {
        self.handler = None;
    }

    pub async fn next(&mut self) -> color_eyre::Result<Event> {
        if let Some(handler) = &mut self.handler {
            handler.next().await
        } else {
            Err(eyre!("event handler is stopped"))
        }
    }

    pub fn send(&mut self, event: AppEvent) {
        if let Some(handler) = &mut self.handler {
            handler.send(event);
        }
    }
}

/// Terminal event handler.
#[derive(Debug)]
pub struct EventHandler {
    /// Event sender channel.
    sender: mpsc::UnboundedSender<Event>,
    /// Event receiver channel.
    receiver: mpsc::UnboundedReceiver<Event>,
}

impl EventHandler {
    /// Constructs a new instance of [`EventHandler`] and spawns a new thread to handle events.
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let actor = EventTask::new(sender.clone());
        tokio::spawn(async { actor.run().await });
        Self { sender, receiver }
    }

    /// Receives an event from the sender.
    ///
    /// This function blocks until an event is received.
    ///
    /// # Errors
    ///
    /// This function returns an error if the sender channel is disconnected. This can happen if an
    /// error occurs in the event thread. In practice, this should not happen unless there is a
    /// problem with the underlying terminal.
    pub async fn next(&mut self) -> color_eyre::Result<Event> {
        self.receiver
            .recv()
            .await
            .ok_or_eyre("Failed to receive event")
    }

    /// Queue an app event to be sent to the event receiver.
    ///
    /// This is useful for sending events to the event handler which will be processed by the next
    /// iteration of the application's event loop.
    pub fn send(&mut self, app_event: AppEvent) {
        // Ignore the result as the reciever cannot be dropped while this struct still has a
        // reference to it
        let _ = self.sender.send(Event::App(app_event));
    }
}

/// A thread that handles reading crossterm events and emitting tick events on a regular schedule.
struct EventTask {
    /// Event sender channel.
    sender: mpsc::UnboundedSender<Event>,
}

impl EventTask {
    /// Constructs a new instance of [`EventThread`].
    fn new(sender: mpsc::UnboundedSender<Event>) -> Self {
        Self { sender }
    }

    /// Runs the event thread.
    ///
    /// This function emits tick events at a fixed rate and polls for crossterm events in between.
    async fn run(self) -> color_eyre::Result<()> {
        let tick_rate = Duration::from_secs_f64(1.0 / TICK_FPS);
        let mut reader = EventStream::new();
        let mut tick = tokio::time::interval(tick_rate);
        loop {
            let tick_delay = tick.tick();
            let crossterm_event = reader.next().fuse();
            tokio::select! {
              _ = self.sender.closed() => {
                break;
              }
              _ = tick_delay => {
                self.send(Event::Tick);
              }
              Some(Ok(evt)) = crossterm_event => {
                self.send(Event::Crossterm(evt));
              }
            };
        }
        Ok(())
    }

    /// Sends an event to the receiver.
    fn send(&self, event: Event) {
        // Ignores the result because shutting down the app drops the receiver, which causes the send
        // operation to fail. This is expected behavior and should not panic.
        let _ = self.sender.send(event);
    }
}
