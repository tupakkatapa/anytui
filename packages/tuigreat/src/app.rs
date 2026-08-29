use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
    },
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::io;

use crate::{Action, Theme, keys::KeyHandler};

pub type AppResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub trait App {
    fn title(&self) -> &str;
    fn theme(&self) -> &Theme;

    /// Handle an action and return whether to continue running.
    ///
    /// # Errors
    /// Returns an error if the action handling fails.
    fn handle_action(&mut self, action: Action) -> AppResult<bool>;
    fn render(&mut self, frame: &mut ratatui::Frame);

    /// Called on each tick of the event loop.
    ///
    /// # Errors
    /// Returns an error if the tick processing fails.
    fn tick(&mut self) -> AppResult<()> {
        Ok(())
    }
    /// When true, bypass vim keybindings and pass raw characters
    fn input_mode(&self) -> bool {
        false
    }
}

/// Restore the terminal to its normal state; safe to call multiple times.
fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    // Put stderr back before anything else prints, so a panic message lands
    // where it can be read.
    crate::debug::restore_stderr();
}

/// Run the TUI application event loop.
///
/// # Errors
/// Returns an error if terminal setup, rendering, or event handling fails.
pub fn run<A: App>(mut app: A) -> AppResult<()> {
    enable_raw_mode()?;
    crate::debug::redirect_stderr();
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, SetTitle(app.title()))?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Restore the terminal even when the app panics, so the shell isn't left
    // in raw mode on the alternate screen with the panic message invisible.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let result = run_loop(&mut terminal, &mut app);

    restore_terminal();
    terminal.show_cursor()?;

    result
}

fn run_loop<A: App>(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut A,
) -> AppResult<()> {
    loop {
        terminal.draw(|f| app.render(f))?;

        if event::poll(std::time::Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
        {
            let action = if app.input_mode() {
                KeyHandler::parse_input_mode(key)
            } else {
                KeyHandler::parse(key)
            };
            // Repainting is the same for every app: ratatui only writes cells
            // it believes changed, so output from another process stays on
            // screen until the buffer is discarded.
            if action == Action::Redraw {
                terminal.clear()?;
            } else if !app.handle_action(action)? {
                return Ok(());
            }
        }

        app.tick()?;
    }
}
