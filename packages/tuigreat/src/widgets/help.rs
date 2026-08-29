use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::Theme;

pub struct HelpPopup;

impl HelpPopup {
    pub fn render(frame: &mut Frame, bindings: &[(&str, &str)], theme: &Theme) {
        // Two rows of the popup go to its border. Splitting into columns when
        // the list would not otherwise fit keeps every binding on screen --
        // previously the overflow was simply not drawn, so the popup quietly
        // lied about what the tool could do.
        let full = frame.area();
        let rows_available = (full.height * 70 / 100).saturating_sub(2).max(1) as usize;
        let columns = if bindings.len() > rows_available {
            2
        } else {
            1
        };

        let lines = Self::layout(bindings, columns, theme);

        // Size to the content: a popup wider than what it holds leaves the
        // second column stranded on the far side of the screen.
        let content = lines.iter().map(Line::width).max().unwrap_or(0);
        let width = u16::try_from(content + 4)
            .unwrap_or(u16::MAX)
            .min(full.width);
        let height = u16::try_from(lines.len() + 2)
            .unwrap_or(u16::MAX)
            .min(full.height);
        let area = centered_rect(width, height, full);

        frame.render_widget(Clear, area);

        let help = Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(Theme::BORDER_TYPE)
                .border_style(theme.border_focused())
                .title(" ? Help ")
                .title_style(theme.title()),
        );

        frame.render_widget(help, area);
    }

    /// Lay the bindings out down each column in turn.
    fn layout<'a>(bindings: &[(&'a str, &'a str)], columns: usize, theme: &Theme) -> Vec<Line<'a>> {
        let rows = bindings.len().div_ceil(columns);

        // Each column is sized to its own contents. Padding every column to
        // the widest entry anywhere pushes the later ones off to the right.
        let widths: Vec<(usize, usize)> = (0..columns)
            .map(|column| {
                bindings
                    .iter()
                    .skip(column * rows)
                    .take(rows)
                    .fold((0, 0), |(key_w, desc_w), (key, desc)| {
                        (key_w.max(key.len()), desc_w.max(desc.len()))
                    })
            })
            .collect();

        (0..rows)
            .map(|row| {
                let mut spans = vec![Span::raw(" ")];
                for (column, &(key_w, desc_w)) in widths.iter().enumerate() {
                    let Some((key, desc)) = bindings.get(column * rows + row) else {
                        break;
                    };
                    if column > 0 {
                        spans.push(Span::raw("   "));
                    }
                    spans.push(Span::styled(format!("{key:>key_w$}"), theme.highlight()));
                    spans.push(Span::raw("  "));
                    // The last column needs no padding after it.
                    if column + 1 == widths.len() {
                        spans.push(Span::styled((*desc).to_string(), theme.normal()));
                    } else {
                        spans.push(Span::styled(format!("{desc:desc_w$}"), theme.normal()));
                    }
                }
                Line::from(spans)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::HelpPopup;
    use crate::Theme;

    fn bindings(count: usize) -> Vec<(&'static str, &'static str)> {
        vec![("j/k", "Navigate"); count]
    }

    #[test]
    fn every_binding_is_rendered() {
        // The popup used to draw a fixed number of rows and silently drop the
        // rest, under-reporting what the tool could do.
        let theme = Theme::truecolor();
        for (count, columns) in [(6, 1), (13, 1), (26, 2), (25, 2)] {
            let lines = HelpPopup::layout(&bindings(count), columns, &theme);
            // Each binding contributes exactly one span holding its key.
            let rendered = lines
                .iter()
                .flat_map(|line| &line.spans)
                .filter(|span| span.content.contains("j/k"))
                .count();
            assert_eq!(
                rendered, count,
                "{count} bindings in {columns} column(s) rendered only {rendered}"
            );
        }
    }

    #[test]
    fn two_columns_halve_the_row_count() {
        let theme = Theme::truecolor();
        let one = HelpPopup::layout(&bindings(26), 1, &theme).len();
        let two = HelpPopup::layout(&bindings(26), 2, &theme).len();
        assert_eq!(one, 26);
        assert_eq!(two, 13);
    }

    #[test]
    fn an_odd_binding_count_still_fits_in_two_columns() {
        let theme = Theme::truecolor();
        // 25 over 2 columns is 13 rows, the last one half empty.
        assert_eq!(HelpPopup::layout(&bindings(25), 2, &theme).len(), 13);
    }
}

#[must_use]
pub fn centered_rect_percent(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

/// Center a fixed-size rectangle within a container
#[must_use]
pub fn centered_rect(width: u16, height: u16, r: Rect) -> Rect {
    let x = r.x.saturating_add((r.width.saturating_sub(width)) / 2);
    let y = r.y.saturating_add((r.height.saturating_sub(height)) / 2);
    Rect::new(x, y, width.min(r.width), height.min(r.height))
}
