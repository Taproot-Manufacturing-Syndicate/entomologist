use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, List, ListDirection, ListItem, Paragraph, Scrollbar, ScrollbarOrientation,
        StatefulWidget, Widget, WidgetRef, Wrap,
    },
};

use strum::IntoEnumIterator;

use entomologist::issue::{IssueHandle, State};

use tui_widget_list::{ListBuilder, ListView};

use crate::components::entomologist::{
    CommentEntry, CommentsList, DepRows, Entry, IssueDetailWidget, OverviewWidget,
    StateSelectorWidget, TabView, TextEntryPopup,
};

/// How a list row names the issue it shows, as title and state; `None` for a
/// State heading, which names no issue and so can be no dependency.  (The
/// lookup this feeds is built from Issue rows only, so the `None` arm is there
/// because the enum has that case, not because the preview can meet it.)
fn name_of(item: &super::IssueListItem) -> Option<(&str, State)> {
    match item {
        super::IssueListItem::Issue(issue) => Some((issue.title(), issue.state)),
        super::IssueListItem::Heading(_) => None,
    }
}

/// The marker on a row that is one of the anchor's dependencies, in dependency
/// mode.
///
/// Text, and not only a colour, for the same reason the state headings are text:
/// what a row means has to survive a terminal without colour, a plain-text capture
/// of the screen, and a test that reads the buffer - and colour is what the
/// selection highlight already spends itself on.
const DEPENDENCY_MARKER: &str = "+ ";

/// The marker on the anchor's own row, in dependency mode.
///
/// The anchor is marked as itself and not as a dependency of itself: the row can
/// never be toggled, and with the cursor away from it the user needs to see which
/// issue all those other marks are relative to.
const ANCHOR_MARKER: &str = "* ";

/// How the two dependency-mode markers are drawn: dim, so they read as part of the
/// frame the list puts around its rows rather than as characters of a title that
/// happened to begin with a `+`.
const DEP_MARKER_STYLE: Style = Style::new().dark_gray();

/// The row for one list item, drawn for whatever mode the list is in.
///
/// A function taking the mode as an argument, and not the context-free `From`
/// impl it replaces: a `List` has exactly one highlight style, so the only way to
/// mark some rows and leave the rest alone is to style each `ListItem` as it is
/// built - and building one needs the mode it is being built in.  A per-row style
/// cannot disturb the highlight either, because ratatui paints the highlight over
/// the finished row.
fn list_item(value: &super::IssueListItem, dep_rows: &DepRows) -> ListItem<'static> {
    match value {
        super::IssueListItem::Heading(state) => {
            let s = format!("\n--- {state} ---\n\n").to_uppercase();
            ListItem::new(Text::from(s).style(Style::default().bold()))
        }
        super::IssueListItem::Issue(issue) => {
            let title = issue.title();
            let comments = match issue.comments.len() {
                0 => String::from("    "),
                n => format!("🗨️ {n}"),
            };
            let text = format!("{comments}  {title}");
            let row = match dep_rows {
                // Out of dependency mode every row is drawn exactly as it always
                // was: the marks belong to the mode, and one left behind would say
                // something untrue about the issue it sits on.
                DepRows::Off => Line::from(text),
                DepRows::Selecting { anchor, .. } if anchor == &issue.id => {
                    marked(ANCHOR_MARKER, text)
                }
                DepRows::Selecting { deps, .. } if deps.contains(&issue.id) => {
                    marked(DEPENDENCY_MARKER, text)
                }
                // Everything else the mode is showing is dimmed rather than left
                // alone, so the candidates are picked out and not merely marked:
                // what `Enter` would add is the short list of bright rows, not
                // everything except one.
                DepRows::Selecting { .. } => Line::from(text).style(Style::default().dark_gray()),
            };
            ListItem::new(row)
        }
    }
}

/// A row with one of the dependency mode's markers in front of its text.
fn marked(marker: &'static str, text: String) -> Line<'static> {
    Line::from(vec![Span::styled(marker, DEP_MARKER_STYLE), Span::raw(text)])
}

/// The first eight characters of a handle: the form a dependency the list cannot
/// name is shown in.
///
/// Taken as chars rather than by index so that a handle too short to slice cannot
/// panic a render: this path draws whatever the database held, and a malformed
/// handle that a dependency happens to name is data, not a bug of ours.
fn short_handle(handle: &IssueHandle) -> String {
    handle.chars().take(8).collect()
}

/// The anchor's row, as an [`Entry`], or `None` when the list has stopped showing
/// it.
///
/// The mode keeps the anchor by handle, and a handle is only worth rendering once
/// it has been resolved against the rows the widget holds - the same rule
/// [`dependency_lines`] follows for dependencies, and for the same reason: naming
/// anything else would mean reading the database from inside a frame.
fn anchor_entry(items: &[super::IssueListItem], anchor: &IssueHandle) -> Option<Entry> {
    items.iter().find_map(|item| match item {
        super::IssueListItem::Issue(issue) if &issue.id == anchor => {
            Some(Entry::new_from_id_issue(&issue.id, issue))
        }
        _ => None,
    })
}

/// What to call the anchor in a label: its title, or the short form of its handle
/// when the list no longer shows it.
fn anchor_label(items: &[super::IssueListItem], anchor: &IssueHandle) -> String {
    anchor_entry(items, anchor)
        .map(|entry| entry.title)
        .unwrap_or_else(|| short_handle(anchor))
}

/// The `DEPENDENCIES:` section of a preview, one line per dependency, in the
/// order the entry lists them; empty for an issue that depends on nothing, so
/// the section stays out of the preview rather than announcing its absence.
///
/// A dependency the list shows is named by title and state, as in
/// `the library (new)`.  That naming is what makes the section worth reading:
/// the bare handle an issue holds says nothing a user could act on.
///
/// A dependency the list does not show is named by the first eight characters
/// of its UUID, followed by `(not listed)`.  Those are overwhelmingly the
/// dependencies one *expects* to see, because `OverviewWidget::new_in` keeps
/// only the non-terminal states while a dependency points at whatever it
/// points at, and a dependency whose work is finished is Done.  Resolving such
/// a handle to a title would mean reading the database, and a render pass must
/// never block on I/O, so the handle is what gets shown - not omitted, so the
/// dependency is at least visible, and not a guess at a title.
fn dependency_lines(
    entry: &Entry,
    listed: &HashMap<&IssueHandle, &super::IssueListItem>,
) -> Vec<String> {
    let Some(deps) = entry.dependencies.as_ref() else {
        return Vec::new();
    };
    deps.iter()
        .map(|dep| match listed.get(dep).copied().and_then(name_of) {
            Some((title, state)) => format!("- {title} ({state})"),
            None => format!("- {} (not listed)", short_handle(dep)),
        })
        .collect()
}

/// The preview's text for `entry`, with each dependency named through
/// `listed` - the widget's own snapshot of the issues it shows, so that a
/// handle can be read as a title without a database read.
///
/// Dependencies sit between the metadata and the description rather than after
/// it: they are part of what the issue *is*, in a pane whose description is
/// open-ended and can scroll off whatever is put below it.
fn entry_text(entry: &Entry, listed: &HashMap<&IssueHandle, &super::IssueListItem>) -> String {
    let text = format!(
        "TITLE: {}\nID: {}\nSTATE: {}",
        entry.title, entry.id, entry.state
    );
    let text = if !entry.tags.is_empty() {
        format!("{text}\nTAGS: {:?}", entry.tags)
    } else {
        text
    };
    let text = match &entry.assignee {
        Some(assignee) => format!("{text}\nASSIGNEE: {}", assignee),
        None => format!("{text}\nASSIGNEE: NONE"),
    };
    let dependencies = dependency_lines(entry, listed);
    let text = if dependencies.is_empty() {
        text
    } else {
        format!("{text}\n\nDEPENDENCIES:\n{}", dependencies.join("\n"))
    };
    format!("{text}\n\nDESCRIPTION:\n{}", entry.description)
}

// have to do this since neither Widget nor Issue were defined in this crate
//
// The one entry point `Widget` allows is the value alone, so this path has no
// list snapshot to name dependencies with and shows none of them: rendering an
// entry here with an empty lookup would list every dependency as an anonymous
// short UUID, which reads as a bug.  The overview's preview pane, where the
// snapshot exists and the dependency selector will live, renders through
// `entry_text` with `OverviewWidget::dependency_lookup` instead - that is the
// place this section is meant to be read.
impl Widget for &Entry {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let block = Block::bordered().title("ENTRY");
        let text = entry_text(self, &HashMap::new());
        let pg = Paragraph::new(text).wrap(Wrap { trim: false }).block(block);

        pg.render(area, buf);
    }
}

impl Widget for &TabView {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match &self {
            TabView::Overview(widget) => {
                let layout = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints(vec![
                        Constraint::Percentage(100),
                        // Constraint::Percentage(50),
                    ])
                    .split(area);

                // BLOCK 0 - ISSUE LIST
                widget.render(layout[0], buf);
            }
            TabView::IssueDetail(widget) => {
                let layout = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints(vec![
                        Constraint::Percentage(100),
                        // Constraint::Percentage(50),
                    ])
                    .split(area);

                // BLOCK 0 - ISSUE LIST
                widget.render(layout[0], buf);
            }
            // This tab's repo has no usable issue database; say so in the
            // tab's own area instead of failing the whole app.
            TabView::Unavailable(reason) => {
                let pg = Paragraph::new(reason.as_str())
                    .block(Block::bordered().title("NO DATABASE"))
                    .alignment(Alignment::Center);
                pg.render(area, buf);
            }
        }
    }
}

impl Widget for &StateSelectorWidget {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let list = State::iter()
            .map(|state| {
                let string = Into::<&'static str>::into(state);
                ListItem::new(string)
            })
            .collect::<List>()
            .style(Style::new().white())
            .highlight_style(Style::new().bg(Color::White).fg(Color::Black))
            .direction(ListDirection::TopToBottom);
        let state = &mut *self.list_state.borrow_mut();
        StatefulWidget::render(list, area, buf, state);

        let state_list: Vec<_> = State::iter().collect();
        match state.selected() {
            Some(index) => self.selected_state.replace(state_list[index].clone()),
            None => self.selected_state.replace(State::New {}),
        };
    }
}

impl Widget for &TextEntryPopup<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.textarea
            .borrow_mut()
            .set_cursor_line_style(Style::default());
        self.textarea
            .borrow_mut()
            .set_placeholder_text(&self.placeholder_text);
        // let layout = Layout::default().constraints([Constraint::Length(3), Constraint::Min(1)]);
        self.textarea.borrow().render(area, buf);
    }
}

impl Widget for &OverviewWidget {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![Constraint::Fill(1), Constraint::Length(20)])
            .split(area);

        // ISSUE LIST
        let issue_list_area = layout[0];

        // Read out once, before the list state is borrowed mutably to draw with:
        // a row that asked the widget for the mode as it went would borrow it again
        // from inside that.
        let dep_rows = self.dep_rows();

        // The list's border is where the mode announces itself, the way every other
        // entui mode puts its name on the border of the thing it has taken over.
        // Naming the anchor in the same breath means the user can see what the marks
        // are relative to without walking the cursor back to it.
        let title = match &dep_rows {
            DepRows::Off => Line::from("ISSUES"),
            DepRows::Selecting { anchor, .. } => Line::from(vec![
                Span::styled("DEPENDENCY MODE (d to exit)", Style::default().bold()),
                Span::raw(format!(" of {}", anchor_label(&self.list_items, anchor))),
            ]),
        };

        let issues_list_widget = List::new(
            self.list_items
                .iter()
                .map(|item| list_item(item, &dep_rows)),
        )
        .block(Block::bordered().title(title))
        .style(Style::new().white())
        .highlight_style(Style::new().bg(Color::White).fg(Color::Black))
        .direction(ListDirection::TopToBottom);

        // wooooooooof :(
        let state = &mut *self.list_state.borrow_mut();
        StatefulWidget::render(issues_list_widget, issue_list_area, buf, state);

        match state.selected() {
            Some(index) => match &self.list_items[index] {
                super::IssueListItem::Heading(_) => self.selected_issue.replace(None),
                super::IssueListItem::Issue(issue) => self
                    .selected_issue
                    .replace(Some(Entry::new_from_id_issue(&issue.id, issue))),
            },
            None => self.selected_issue.replace(None),
        };

        // ISSUE PREVIEW
        let preview_area = layout[1];
        match &(*self.selected_issue.borrow()) {
            Some(entry) => {
                // .unwrap() as this should never fail and i can't handle an error
                // inside this trait rn (lazy)
                //
                // Not `entry.render(..)`: that is the same block drawn without
                // this widget's snapshot of its own list, and so without the
                // handles a dependency names being readable as titles.  Both
                // borrows here are immutable, one of `selected_issue` and one
                // of `list_items`, so the lookup lives beside the entry it
                // names dependencies for.
                let listed = self.dependency_lookup();
                let text = entry_text(entry, &listed);
                // In dependency mode the preview names the anchor's own dependencies
                // too, above the entry it is otherwise previewing: the entry's
                // description runs as long as it likes and scrolls whatever is put
                // under it off the pane, and the anchor's list is the one thing being
                // consulted on every keystroke in this mode.
                //
                // Skipped when the previewed entry is the anchor itself: its own
                // `DEPENDENCIES:` section, drawn just above by the same machinery,
                // *is* the anchor's list, and naming it twice reads as two lists.
                let text = match &dep_rows {
                    DepRows::Selecting { anchor, .. } if &entry.id != anchor => {
                        // Three cases, and only one of them is "nothing": the anchor
                        // with an empty list, which is what explains a list with no
                        // marked rows in it (every `Enter` from here is an addition);
                        // the anchor with a list to name; and the anchor the list has
                        // stopped showing, because it was moved to a terminal state or
                        // deleted while the mode was open.  Its list cannot be named
                        // from a snapshot at all, so the line says that rather than
                        // claiming there is nothing in it.
                        let body = match anchor_entry(&self.list_items, anchor)
                            .map(|anchor| dependency_lines(&anchor, &listed))
                        {
                            Some(lines) if lines.is_empty() => String::from("- none"),
                            Some(lines) => lines.join("\n"),
                            None => format!("- {} is no longer listed", short_handle(anchor)),
                        };
                        format!(
                            "DEPENDENCIES OF {}:\n{body}\n\n{text}",
                            anchor_label(&self.list_items, anchor),
                        )
                    }
                    DepRows::Off | DepRows::Selecting { .. } => text,
                };
                Paragraph::new(text)
                    .wrap(Wrap { trim: true })
                    .block(Block::bordered().title("ENTRY"))
                    .render(preview_area, buf);
            }
            None => {
                let text = "NO ISSUE SELECTED";
                let preview_block = Block::bordered().title("PREVIEW");
                let pg = Paragraph::new(text)
                    .block(preview_block)
                    .alignment(Alignment::Center);
                pg.render(preview_area, buf);
            }
        }
    }
}

impl Widget for &IssueDetailWidget {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let layout = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(vec![Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);

        self.issue.render(layout[0], buf);
        self.comments.render_ref(layout[1], buf);
    }
}

impl Widget for CommentEntry {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let title_text = format!("{} - {}", self.author, self.creation_time);
        let block = Block::bordered().title(title_text);
        let text = format!("{}", self.description);
        let pg = Paragraph::new(text).wrap(Wrap { trim: false }).block(block);
        pg.render(area, buf);
    }
}

impl WidgetRef for CommentsList {
    fn render_ref(&self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let builder = ListBuilder::new(|context| {
            let item = CommentEntry::new_from_comment(&self.comments[context.index]);

            // annoyingly we have to do this because we need the size pre-calculated
            // we could probably set the area in the item as part of the builder
            // or maybe some other way of moving this information so we don't
            // calculate it twice, but for now, lazy
            let title_text = format!("{} - {}", item.author, item.creation_time);
            let block = Block::bordered().title(title_text);
            let text = format!("{}", item.description);
            let pg = Paragraph::new(text).wrap(Wrap { trim: false }).block(block);

            let main_axis_size = pg.line_count(area.width) as u16;

            (item, main_axis_size)
        });

        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("┐"))
            .end_symbol(Some("┘"));
        // let list = ListView::new(builder, 50)
        //     .block(Block::default().borders(Borders::ALL))

        let list_v = ListView::new(builder, self.comments.len()).scrollbar(scrollbar);
        // let state = self.list_state.borrow_mut();

        let state = &mut *self.list_state.borrow_mut();
        StatefulWidget::render(list_v, area, buf, state);
    }
}

// TODO:
// sort comments list in reverse order, or set scroll to bottom
// filter out issues that are done / break other issues up better
// allow scrolling through comments / issue text
