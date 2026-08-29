use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::Theme;

/// A single line of context-relevant key hints.
///
/// The help popup lists everything a tool can do; this line shows only what is
/// useful where the cursor currently is, so the common actions never need the
/// popup at all. Hints that do not fit are dropped rather than wrapped -- a
/// truncated hint is worse than a missing one.
pub struct Footer;

impl Footer {
    pub fn render(frame: &mut Frame, area: Rect, hints: &[(&str, &str)], theme: &Theme) {
        if area.height == 0 {
            return;
        }

        let mut spans = vec![Span::raw(" ")];
        let mut used = 1usize; // the leading space

        for (key, desc) in hints {
            // A separating space, the key, a space, then the description.
            let width = key.len() + desc.len() + 2;
            if used + width > area.width as usize {
                break;
            }
            used += width;

            spans.push(Span::styled((*key).to_string(), theme.highlight()));
            spans.push(Span::raw(" "));
            spans.push(Span::styled((*desc).to_string(), theme.muted()));
            spans.push(Span::raw(" "));
        }

        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}
