use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    widgets::{Block, Clear, Paragraph, Tabs, Widget},
};

use crate::app::{App, EmptyState, PopupState, ViewManager};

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

/// What a `--discover` launch says when it walked the directory and came back
/// with nothing: there was no repository with an issue database anywhere under
/// here, so the only thing to say is what was looked at and where else to look.
const EMPTY_DISCOVERY_MESSAGE: &str = concat!(
    "No repositories with issues were found under here.\n\n",
    "Start again from a directory that holds them.",
);

/// What a plain launch says when it was not started inside a git repository:
/// there is no repository here to show, and no scan of elsewhere was asked for,
/// so the message names the flag that would have found one.
const NOT_A_GIT_REPO_MESSAGE: &str = concat!(
    "This is not a git repository, so there are no issues to show.\n\n",
    "To browse the repositories under here, run with --discover.",
);

impl Widget for &ViewManager<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // No repositories: no tab bar to label, no tab to draw.  The empty
        // state takes the screen, naming the reason there is nothing to show -
        // a scan that found nothing, or a launch that was not inside a
        // repository to begin with - because the two leave the user somewhere
        // different and the message is the only thing that can say so.
        if self.tabs.is_empty() {
            let (title, message) = match self.empty {
                Some(EmptyState::NotAGitRepo) => ("NOT A REPOSITORY", NOT_A_GIT_REPO_MESSAGE),
                // `NothingDiscovered` is the other reason, and the default for
                // an empty `tabs` that was not otherwise explained.
                _ => ("NOTHING DISCOVERED", EMPTY_DISCOVERY_MESSAGE),
            };
            Paragraph::new(message)
                .block(Block::bordered().title(title))
                .alignment(Alignment::Center)
                .render(area, buf);
            return;
        }

        let Some(tab) = self.active() else {
            return;
        };

        // In a multi-repo (discovered) launch the repo names go in a tab bar
        // above the body, so the user can see which repo every key will act
        // on - even when the scan found just the one.  A plain single-repo
        // launch shows no tab bar at all, and the body gets the whole area,
        // exactly as it always did.
        let body_area = if self.show_tabs {
            let [tab_bar_area, body_area] =
                Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(area);

            let titles: Vec<&str> = self.tabs.iter().map(|tab| tab.target.name()).collect();
            Tabs::new(titles)
                .select(self.active_tab)
                .highlight_style(Style::new().reversed())
                .render(tab_bar_area, buf);

            body_area
        } else {
            area
        };

        tab.view.render(body_area, buf);
        if let Some(popup) = &tab.popup_state {
            popup.render(area, buf);
        }
    }
}

impl Widget for &App<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.view_manager.render(area, buf);
    }
}
