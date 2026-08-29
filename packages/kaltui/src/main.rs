use kaltui::{evaluate, format_number, remap_expr_char};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use tuigreat::{
    Action, App, AppResult, Theme, status_line,
    widgets::{Footer, HelpPopup, Tabs, TextInput},
    yank,
};

const MAX_HISTORY: usize = 1000;

struct CalcTui {
    theme: Theme,
    tabs: Tabs,
    input: TextInput,
    result: String,
    history: Vec<(String, String)>,
    /// Highlighted past calculation, newest first; `None` means the input
    /// field has the focus.
    history_selected: Option<usize>,
    show_help: bool,
    status: String,
}

impl CalcTui {
    fn new() -> Self {
        Self {
            theme: Theme::default(),
            tabs: Tabs::new(vec!["Calculator".to_string()])
                .with_app_title(concat!("Calculator v", env!("CARGO_PKG_VERSION"))),
            input: TextInput::new(false),
            result: String::new(),
            history: Vec::new(),
            history_selected: None,
            show_help: false,
            status: String::new(),
        }
    }

    fn evaluate(&mut self) {
        if self.input.is_empty() {
            self.status = " Nothing to evaluate".to_string();
            return;
        }

        match evaluate(self.input.value()) {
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
            '?' => self.show_help = true,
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
            // 'y' is a character an expression may need ("yd"), so yanking is
            // Ctrl+Y on this tab.
            Action::Yank => self.yank_highlighted(),
            Action::Cancel => {
                if self.history_selected.is_some() {
                    self.history_selected = None;
                } else {
                    self.input.clear();
                    self.result.clear();
                    self.status.clear();
                }
            }
            Action::Up => self.history_older(),
            Action::Down => self.history_newer(),
            // Enter acts on the highlight when there is one, otherwise it
            // evaluates what has been typed.
            Action::Select => {
                if self.history_selected.is_some() {
                    self.recall_selected();
                } else {
                    self.evaluate();
                }
            }
            Action::NextTab => self.tabs.next(),
            Action::PrevTab => self.tabs.previous(),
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

    /// The highlighted entry, if any. Recent renders newest first, so the
    /// index counts back from the end.
    fn selected_history(&self) -> Option<&(String, String)> {
        self.history_selected.and_then(|i| {
            self.history
                .len()
                .checked_sub(1 + i)
                .and_then(|idx| self.history.get(idx))
        })
    }

    /// Move the highlight towards older entries.
    fn history_older(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        self.history_selected = Some(match self.history_selected {
            Some(i) if i < last => i + 1,
            Some(i) => i,
            None => 0,
        });
    }

    /// Move the highlight towards newer entries, releasing it past the newest.
    fn history_newer(&mut self) {
        self.history_selected = match self.history_selected {
            Some(0) | None => None,
            Some(i) => Some(i - 1),
        };
    }

    /// Put the highlighted expression back in the input field.
    fn recall_selected(&mut self) {
        let Some(expr) = self.selected_history().map(|(e, _)| e.clone()) else {
            self.status = " Nothing to recall".to_string();
            return;
        };
        self.input.set_value(&expr);
        self.result.clear();
        self.history_selected = None;
        self.status = format!(" Recalled: {expr}");
    }

    fn yank_highlighted(&mut self) {
        let Some(res) = self
            .selected_history()
            .map(|(_, r)| r.clone())
            .or_else(|| (!self.result.is_empty()).then(|| self.result.clone()))
        else {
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
                Constraint::Length(3), // Result
                Constraint::Min(0),    // Recent history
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

        // The result needs one line; the rest of the space is better spent
        // showing what came before it than left empty.
        if calc_chunks[2].height >= 3 {
            self.render_recent(frame, calc_chunks[2]);
        }
    }

    /// The last few calculations, newest first.
    fn render_recent(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border())
            .title(" Recent ")
            .title_style(self.theme.title());

        if self.history.is_empty() {
            let hint = Paragraph::new(Span::styled(
                " Nothing yet — Enter evaluates",
                self.theme.muted(),
            ))
            .block(block);
            frame.render_widget(hint, area);
            return;
        }

        let rows = (area.height as usize).saturating_sub(2);

        // Scroll so the highlight stays on screen; moving it past the last
        // visible row would otherwise make it disappear.
        let first = match self.history_selected {
            Some(i) if i >= rows => i + 1 - rows,
            _ => 0,
        };

        let lines: Vec<Line> = self
            .history
            .iter()
            .rev()
            .skip(first)
            .take(rows)
            .enumerate()
            .map(|(offset, entry)| (offset + first, entry))
            .map(|(i, (expr, result))| {
                if self.history_selected == Some(i) {
                    Line::from(Span::styled(
                        format!(" {expr} = {result}"),
                        self.theme.selected(),
                    ))
                } else {
                    Line::from(vec![
                        Span::styled(format!(" {expr}"), self.theme.muted()),
                        Span::styled(" = ", self.theme.muted()),
                        Span::styled(result.clone(), self.theme.normal()),
                    ])
                }
            })
            .collect();

        frame.render_widget(Paragraph::new(lines).block(block), area);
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
        // Everything is typed into the expression field; the arrows move
        // through past calculations beside it.
        true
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

        Ok(self.handle_calc_action(action))
    }

    fn render(&mut self, frame: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Tabs
                Constraint::Min(5),    // Content
                Constraint::Length(3), // Status
                Constraint::Length(1), // Key hints
            ])
            .split(frame.area());

        // Tabs
        self.tabs.render(frame, chunks[0], &self.theme);

        // Content based on tab
        self.render_calculator_tab(frame, chunks[1]);

        // Status box
        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        let status = Paragraph::new(status_line(&self.status, &self.theme)).block(status_block);
        frame.render_widget(status, chunks[2]);

        // What Enter does depends on whether a past calculation is highlighted.
        let hints: &[(&str, &str)] = if self.history_selected.is_some() {
            &[
                ("Enter", "recall"),
                ("Ctrl+Y", "yank"),
                ("Esc", "back to input"),
                ("?", "help"),
            ]
        } else {
            &[
                ("Enter", "evaluate"),
                ("Up/Down", "past results"),
                ("Ctrl+Y", "yank"),
                ("Esc", "clear"),
                ("?", "help"),
            ]
        };
        Footer::render(frame, chunks[3], hints, &self.theme);

        if self.show_help {
            let bindings = [
                ("Up/Down", "Past calculations"),
                ("Enter", "Recall highlighted"),
                ("0-9 .", "Digits"),
                ("+ - * / ( )", "Operators, parens"),
                ("^", "Power"),
                ("2x+3=7", "Solve for x"),
                ("10 km to mi", "Convert units"),
                ("(1 km to m)+5", "Conversions nest"),
                ("units", "mm cm m km in ft yd mi"),
                ("", "mg g kg t oz lb"),
                ("", "s min h d"),
                ("", "B KB MB GB TB, KiB MiB GiB TiB"),
                ("", "C F K"),
                ("Enter", "Calculate"),
                ("Ctrl+Y", "Yank result"),
                ("Esc", "Clear input and result"),
                ("Arrows/Home/End", "Move cursor"),
                ("Ctrl+V", "Paste"),
                ("C-l", "Redraw"),
                ("Ctrl+C", "Quit"),
            ];
            HelpPopup::render(frame, &bindings, &self.theme);
        }
    }
}

fn main() -> AppResult<()> {
    if !tuigreat::debug::handle_common_flags(
        "kaltui",
        env!("CARGO_PKG_VERSION"),
        "Calculator with unit conversion and linear solving\n\nUSAGE:\n    kaltui\n\nExamples:\n    2+3*4\n    10 km to mi\n    2x + 3 = 7\n\nOPTIONS:\n    -h, --help       Print this help message\n    -V, --version    Print the version\n    --debug          Log what the run is doing to /tmp/kaltui-debug.log\n    --debug=FILE     Log to FILE instead",
    ) {
        return Ok(());
    }

    let app = CalcTui::new();
    tuigreat::app::run(app)
}
