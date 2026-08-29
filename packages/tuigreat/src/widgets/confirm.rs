use ratatui::{
    Frame,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::{Action, Theme, widgets::help::centered_rect};

/// What the user did with a confirmation prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmEvent {
    /// Confirmed: carry out the action.
    Accepted,
    /// Declined, or dismissed with Esc.
    Rejected,
    /// Key was not an answer; the prompt stays open.
    Pending,
}

/// A yes/no prompt for actions that cannot be undone.
///
/// Removing a paired device or deleting a sink is one keystroke away from
/// navigation keys (`d` sits beside `Ctrl+d`), and neither can be taken back,
/// so both ask first.
///
/// The prompt carries the `target` it was opened for. Lists refresh in the
/// background, so re-reading the selection when the answer arrives can act on
/// a different item than the question named.
pub struct ConfirmPopup<T> {
    question: String,
    target: T,
}

impl<T> ConfirmPopup<T> {
    pub fn new(question: impl Into<String>, target: T) -> Self {
        Self {
            question: question.into(),
            target,
        }
    }

    /// What the prompt was opened for.
    pub fn target(&self) -> &T {
        &self.target
    }

    /// Answer the prompt. Only an explicit `y` accepts; anything else that is
    /// an answer at all rejects, so a stray keypress can never destroy
    /// something.
    pub fn apply(&self, action: Action) -> ConfirmEvent {
        match action {
            Action::Char('y' | 'Y') => ConfirmEvent::Accepted,
            Action::Char('n' | 'N') | Action::Back | Action::Cancel | Action::Quit => {
                ConfirmEvent::Rejected
            }
            _ => ConfirmEvent::Pending,
        }
    }

    /// Width needed to show both lines in full.
    ///
    /// The answer legend is fixed and wider than most questions, so sizing to
    /// the question alone clips it.
    fn content_width(&self) -> u16 {
        const LEGEND: &str = "y confirm   n/Esc cancel";
        let question = u16::try_from(self.question.chars().count()).unwrap_or(u16::MAX);
        let legend = u16::try_from(LEGEND.chars().count()).unwrap_or(u16::MAX);
        // Two border columns and a space of padding either side.
        question.max(legend).saturating_add(4)
    }

    pub fn render(&self, frame: &mut Frame, theme: &Theme) {
        let width = self.content_width().min(frame.area().width);
        let area = centered_rect(width, 4, frame.area());

        frame.render_widget(Clear, area);

        let body = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(self.question.clone(), theme.normal()),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled("y", theme.highlight()),
                Span::styled(" confirm   ", theme.muted()),
                Span::styled("n/Esc", theme.highlight()),
                Span::styled(" cancel", theme.muted()),
            ]),
        ];

        let popup = Paragraph::new(body).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(Theme::BORDER_TYPE)
                .border_style(theme.warning())
                .title(" Confirm ")
                .title_style(theme.title()),
        );

        frame.render_widget(popup, area);
    }
}

#[cfg(test)]
mod tests {
    use super::ConfirmPopup;

    /// " y confirm   n/Esc cancel " plus two borders.
    const LEGEND_WIDTH: u16 = 24 + 4;

    #[test]
    fn a_short_question_still_fits_the_answer_legend() {
        // Sizing to the question alone clipped the legend to "n/Esc canc".
        let popup = ConfirmPopup::new("Remove Pixel 9?", ());
        assert_eq!(popup.content_width(), LEGEND_WIDTH);
    }

    #[test]
    fn a_long_question_widens_the_popup() {
        let question = "Forget a-very-long-network-name-here?";
        let popup = ConfirmPopup::new(question, ());
        let expected = u16::try_from(question.len()).unwrap() + 4;
        assert_eq!(popup.content_width(), expected);
        assert!(popup.content_width() > LEGEND_WIDTH);
    }
}
