use kaltui::{format_number, parse_and_eval};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use tuigreat::{
    Action, App, AppResult, Theme, status_line,
    widgets::{HelpPopup, Tabs, TextInput},
    yank,
};

const MAX_HISTORY: usize = 1000;

/// Map a typed or pasted char to its expression equivalent; anything the
/// evaluator can't consume is dropped ('x'/':' are common aliases for '*'/'/').
fn remap_expr_char(c: char) -> Option<char> {
    match c {
        '0'..='9' | '.' | '+' | '-' | '*' | '/' | '^' | '(' | ')' | '\'' | ' ' => Some(c),
        'x' | 'X' => Some('*'),
        ':' => Some('/'),
        _ => None,
    }
}

struct CalcTui {
    theme: Theme,
    tabs: Tabs,
    input: TextInput,
    result: String,
    history: Vec<(String, String)>,
    history_state: ListState,
    show_help: bool,
    status: String,
}

impl CalcTui {
    fn new() -> Self {
        Self {
            theme: Theme::default(),
            tabs: Tabs::new(vec!["Calculator".to_string(), "History".to_string()])
                .with_app_title(concat!("Calculator v", env!("CARGO_PKG_VERSION"))),
            input: TextInput::new(false),
            result: String::new(),
            history: Vec::new(),
            history_state: ListState::default(),
            show_help: false,
            status: String::new(),
        }
    }

    fn current_tab(&self) -> usize {
        self.tabs.selected()
    }

    fn evaluate(&mut self) {
        if self.input.is_empty() {
            self.status = " Nothing to evaluate".to_string();
            return;
        }

        match parse_and_eval(self.input.value()) {
            Ok(value) if value.is_finite() => {
                self.result = format_number(value);
                let expr = self.input.take();
                self.history.push((expr, self.result.clone()));
                if self.history.len() > MAX_HISTORY {
                    self.history.drain(0..(self.history.len() - MAX_HISTORY));
                }
                self.status = " Calculated".to_string();
            }
            Ok(_) => {
                self.result = "Error".to_string();
                self.status = " Error: Invalid result".to_string();
            }
            Err(e) => {
                self.result.clear();
                self.status = format!(" Error: {e}");
            }
        }
    }

    /// Input-mode character dispatch on the calculator tab: valid expression
    /// characters edit the field, a few command characters keep working, and
    /// everything else is ignored (quit is Ctrl+C here).
    fn handle_calc_char(&mut self, c: char) {
        match c {
            '=' => self.evaluate(),
            '?' => self.show_help = true,
            'y' => self.yank_result(),
            _ => {
                if let Some(mapped) = remap_expr_char(c) {
                    self.input.apply(Action::Char(mapped));
                    self.status.clear();
                }
            }
        }
    }

    fn handle_calc_action(&mut self, action: Action) -> bool {
        match action {
            // Ctrl+C. Must be handled before feeding the TextInput: its
            // `apply` maps Quit to Cancelled, which would swallow the quit.
            Action::Quit => return false,
            Action::Char(c) => self.handle_calc_char(c),
            Action::Cancel => {
                self.input.clear();
                self.result.clear();
                self.status.clear();
            }
            Action::Select => self.evaluate(),
            Action::NextTab => self.tabs.next(),
            // Pasted text goes through the same expression filter as typing
            Action::Paste => {
                if let Some(text) = tuigreat::paste() {
                    let expr: String = text.chars().filter_map(remap_expr_char).collect();
                    self.input.paste_str(&expr);
                    self.status.clear();
                }
            }
            Action::Back
            | Action::Delete
            | Action::Left
            | Action::Right
            | Action::Top
            | Action::Bottom => {
                self.input.apply(action);
            }
            _ => {}
        }
        true
    }

    fn handle_history_action(&mut self, action: Action) -> bool {
        match action {
            Action::Quit => return false,
            Action::Help => self.show_help = true,
            Action::NextTab | Action::Right => self.tabs.next(),
            Action::Left => self.tabs.previous(),
            Action::Up => self.history_prev(),
            Action::Down => self.history_next(),
            Action::Top if !self.history.is_empty() => {
                self.history_state.select(Some(0));
            }
            Action::Bottom if !self.history.is_empty() => {
                self.history_state.select(Some(self.history.len() - 1));
            }
            Action::Select => self.recall_selected(),
            Action::Yank => self.yank_selected_history(),
            _ => {}
        }
        true
    }

    /// History entry for the current list selection (list renders newest
    /// first, so the index is reversed).
    fn selected_history(&self) -> Option<&(String, String)> {
        self.history_state.selected().and_then(|i| {
            self.history
                .len()
                .checked_sub(1 + i)
                .and_then(|idx| self.history.get(idx))
        })
    }

    /// Recall the selected history expression into the input field and
    /// return to the calculator tab.
    fn recall_selected(&mut self) {
        let Some(expr) = self.selected_history().map(|(e, _)| e.clone()) else {
            self.status = " Nothing to recall".to_string();
            return;
        };
        self.input.set_value(&expr);
        self.result.clear();
        self.tabs.next();
        self.status = format!(" Recalled: {expr}");
    }

    fn yank_result(&mut self) {
        if self.result.is_empty() {
            self.status = " Nothing to yank".to_string();
            return;
        }
        if yank(&self.result) {
            self.status = format!(" Yanked: {}", self.result);
        } else {
            self.status = " Yank failed".to_string();
        }
    }

    fn yank_selected_history(&mut self) {
        let Some(res) = self.selected_history().map(|(_, r)| r.clone()) else {
            self.status = " Nothing to yank".to_string();
            return;
        };
        if yank(&res) {
            self.status = format!(" Yanked: {res}");
        } else {
            self.status = " Yank failed".to_string();
        }
    }

    fn render_calculator_tab(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let calc_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Input
                Constraint::Min(3),    // Result
            ])
            .split(area);

        // Input field with a real cursor
        let input = Paragraph::new(self.input.display_line(&self.theme)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(Theme::BORDER_TYPE)
                .border_style(self.theme.border_focused()),
        );
        frame.render_widget(input, calc_chunks[0]);

        // Result field
        let result_style = if self.result.is_empty() {
            self.theme.muted()
        } else {
            self.theme.highlight()
        };
        let result = Paragraph::new(Span::styled(&self.result, result_style)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(Theme::BORDER_TYPE)
                .border_style(self.theme.border()),
        );
        frame.render_widget(result, calc_chunks[1]);
    }

    fn render_history_tab(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let history_items: Vec<ListItem> = self
            .history
            .iter()
            .rev()
            .map(|(expr, res)| {
                ListItem::new(Line::from(vec![
                    Span::styled(expr, self.theme.muted()),
                    Span::raw(" = "),
                    Span::styled(res, self.theme.normal()),
                ]))
            })
            .collect();

        let history = List::new(history_items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(Theme::BORDER_TYPE)
                    .border_style(self.theme.border_focused()),
            )
            .highlight_style(self.theme.selected())
            .highlight_symbol(" > ");

        frame.render_stateful_widget(history, area, &mut self.history_state);
    }

    fn history_next(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let i = match self.history_state.selected() {
            Some(i) => {
                if i >= self.history.len() - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.history_state.select(Some(i));
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let i = match self.history_state.selected() {
            Some(i) => {
                if i == 0 {
                    self.history.len() - 1
                } else {
                    i - 1
                }
            }
            None => self.history.len() - 1,
        };
        self.history_state.select(Some(i));
    }
}

impl App for CalcTui {
    fn title(&self) -> &'static str {
        "calc-tui"
    }

    fn theme(&self) -> &Theme {
        &self.theme
    }

    fn input_mode(&self) -> bool {
        // Calculator tab types into the expression field; History tab uses
        // normal-mode navigation keys.
        self.current_tab() == 0
    }

    fn handle_action(&mut self, action: Action) -> AppResult<bool> {
        if self.show_help {
            // Calc tab delivers input-mode actions ('?' arrives as a raw
            // char, Esc as Cancel); History tab delivers normal-mode ones.
            if matches!(
                action,
                Action::Help | Action::Back | Action::Quit | Action::Cancel | Action::Char('?')
            ) {
                self.show_help = false;
            }
            return Ok(true);
        }

        let keep_running = if self.current_tab() == 0 {
            self.handle_calc_action(action)
        } else {
            self.handle_history_action(action)
        };
        Ok(keep_running)
    }

    fn render(&mut self, frame: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Tabs
                Constraint::Min(5),    // Content
                Constraint::Length(3), // Status
            ])
            .split(frame.area());

        // Tabs
        self.tabs.render(frame, chunks[0], &self.theme);

        // Content based on tab
        match self.current_tab() {
            0 => self.render_calculator_tab(frame, chunks[1]),
            1 => self.render_history_tab(frame, chunks[1]),
            _ => {}
        }

        // Status box
        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        let status = Paragraph::new(status_line(&self.status, &self.theme)).block(status_block);
        frame.render_widget(status, chunks[2]);

        if self.show_help {
            let bindings = [
                ("Tab", "Switch tab"),
                ("0-9 .", "Digits"),
                ("+ - * / ( )", "Operators, parens"),
                ("^", "Power"),
                ("Enter", "Calculate"),
                ("Esc", "Clear input and result"),
                ("Arrows/Home/End", "Move cursor"),
                ("Ctrl+V", "Paste"),
                ("y", "Yank result"),
                ("j/k, Enter", "History: navigate, recall"),
                ("q", "Quit (History tab)"),
                ("Ctrl+C", "Quit"),
            ];
            HelpPopup::render(frame, &bindings, &self.theme);
        }
    }
}

fn main() -> AppResult<()> {
    let app = CalcTui::new();
    tuigreat::app::run(app)
}
