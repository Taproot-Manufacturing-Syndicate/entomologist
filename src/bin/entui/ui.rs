use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    widgets::{Block, Clear, List, ListDirection, ListItem, Paragraph, Widget, WidgetRef},
};

use crate::app::{App, PopupState, ViewManager, ViewState};

impl Widget for &ViewState {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match &self {
            ViewState::Overview(widget) => {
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
            ViewState::IssueDetail(widget) => {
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
        }
    }
}

impl Widget for &PopupState<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match &self {
            PopupState::StateSelection { inner_widget } => {
                let popup_block = Block::bordered().title("SET STATE");
                let centered_area =
                    area.centered(Constraint::Percentage(60), Constraint::Percentage(20));
                let clear = Clear {};
                clear.render(centered_area, buf);
                let inner_area = popup_block.inner(centered_area);
                popup_block.render(centered_area, buf);
                inner_widget.render(inner_area, buf);
            }
            PopupState::TagEntry { inner_widget } => {
                let popup_block = Block::bordered().title(inner_widget.title());
                let centered_area =
                    area.centered(Constraint::Percentage(60), Constraint::Percentage(20));
                let clear = Clear {};
                clear.render(centered_area, buf);
                let inner_area = popup_block.inner(centered_area);
                popup_block.render(centered_area, buf);
                inner_widget.render(inner_area, buf);
            }
            PopupState::AssigneeEntry { inner_widget } => {
                let popup_block = Block::bordered().title(inner_widget.title());
                let centered_area =
                    area.centered(Constraint::Percentage(60), Constraint::Percentage(20));
                let clear = Clear {};
                clear.render(centered_area, buf);
                let inner_area = popup_block.inner(centered_area);
                popup_block.render(centered_area, buf);
                inner_widget.render(inner_area, buf);
            }
        }
    }
}

impl Widget for &ViewManager<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.view_state.render(area, buf);
        if let Some(popup) = &self.popup_state {
            popup.render(area, buf);
        }
    }
}

impl Widget for &App<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.view_manager.render(area, buf);
    }
}
