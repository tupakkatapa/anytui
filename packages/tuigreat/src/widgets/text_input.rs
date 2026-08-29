use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::{Action, Theme, clipboard};

/// Outcome of feeding an [`Action`] to a [`TextInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// The field content or cursor changed (or an edit was attempted).
    Edited,
    /// Enter was pressed; the caller should consume the value.
    Submitted,
    /// Esc (or Ctrl+C) was pressed; the caller should close the input.
    Cancelled,
    /// The action is not an input action; the caller may handle it.
    Ignored,
}

/// Single-line editable text field with cursor movement, optional masking,
/// and clipboard paste.
pub struct TextInput {
    value: String,
    /// Cursor position in chars (not bytes).
    cursor: usize,
    masked: bool,
}

impl TextInput {
    /// Create an empty field; `masked` renders every char as `*` (passwords).
    #[must_use]
    pub fn new(masked: bool) -> Self {
        Self {
            value: String::new(),
            cursor: 0,
            masked,
        }
    }

    /// Current content of the field.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// True when the field contains no text.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }

    /// Return the value and reset the field.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.value)
    }

    /// Empty the field and reset the cursor.
    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }

    /// Replace the content, placing the cursor at the end.
    pub fn set_value(&mut self, value: &str) {
        self.value = value.to_string();
        self.cursor = self.value.chars().count();
    }

    /// Insert text at the cursor, dropping control characters (newlines etc).
    pub fn paste_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        let byte = self.byte_at(self.cursor);
        self.value.insert_str(byte, &clean);
        self.cursor += clean.chars().count();
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.value
            .char_indices()
            .nth(char_idx)
            .map_or(self.value.len(), |(b, _)| b)
    }

    fn char_len(&self) -> usize {
        self.value.chars().count()
    }

    /// Feed an action; returns what happened so callers can react.
    pub fn apply(&mut self, action: Action) -> InputEvent {
        match action {
            Action::Char(c) => {
                let byte = self.byte_at(self.cursor);
                self.value.insert(byte, c);
                self.cursor += 1;
                InputEvent::Edited
            }
            Action::Back => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    let byte = self.byte_at(self.cursor);
                    self.value.remove(byte);
                }
                InputEvent::Edited
            }
            Action::Delete => {
                if self.cursor < self.char_len() {
                    let byte = self.byte_at(self.cursor);
                    self.value.remove(byte);
                }
                InputEvent::Edited
            }
            Action::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                InputEvent::Edited
            }
            Action::Right => {
                self.cursor = (self.cursor + 1).min(self.char_len());
                InputEvent::Edited
            }
            Action::Top => {
                self.cursor = 0;
                InputEvent::Edited
            }
            Action::Bottom => {
                self.cursor = self.char_len();
                InputEvent::Edited
            }
            Action::Paste => {
                if let Some(text) = clipboard::paste() {
                    self.paste_str(&text);
                }
                InputEvent::Edited
            }
            Action::Select => InputEvent::Submitted,
            Action::Cancel | Action::Quit => InputEvent::Cancelled,
            _ => InputEvent::Ignored,
        }
    }

    /// Display line with a reversed-video cursor cell (masked values render
    /// as `*` per char).
    #[must_use]
    pub fn display_line(&self, theme: &Theme) -> Line<'static> {
        let shown: Vec<char> = if self.masked {
            std::iter::repeat_n('*', self.char_len()).collect()
        } else {
            self.value.chars().collect()
        };
        let before: String = shown[..self.cursor].iter().collect();
        let (at, after): (String, String) = if self.cursor < shown.len() {
            (
                shown[self.cursor].to_string(),
                shown[self.cursor + 1..].iter().collect(),
            )
        } else {
            (" ".to_string(), String::new())
        };
        Line::from(vec![
            Span::raw(format!(" {before}")),
            Span::styled(at, theme.highlight().add_modifier(Modifier::REVERSED)),
            Span::raw(after),
        ])
    }

    /// Centered popup: bordered box with a title, the input line, and a hint.
    pub fn render_popup(&self, frame: &mut Frame, title: &str, hint: &str, theme: &Theme) {
        let area = popup_rect(frame.area());
        frame.render_widget(Clear, area);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(theme.border_focused())
            .title(title)
            .title_style(theme.title());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(inner);

        frame.render_widget(Paragraph::new(self.display_line(theme)), rows[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(format!(" {hint}"), theme.muted()))),
            rows[1],
        );
    }
}

/// A small centered rect for a single-line input popup.
fn popup_rect(area: Rect) -> Rect {
    let width = (u32::from(area.width) * 60 / 100)
        .max(30)
        .min(u32::from(area.width));
    let width = u16::try_from(width).unwrap_or(area.width);
    let height = 4u16.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}
