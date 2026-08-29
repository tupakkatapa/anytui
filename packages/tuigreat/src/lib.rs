pub mod app;
pub mod clipboard;
pub mod debug;
pub mod keys;
pub mod status;
pub mod theme;
pub mod widgets;
pub mod worker;

pub use app::{App, AppResult};
pub use clipboard::{paste, yank};
pub use keys::{Action, KeyHandler};
pub use status::{StatusLevel, StatusMessage, status_line};
pub use theme::Theme;
pub use worker::Worker;

use std::process::{Command, Stdio};

/// Strip ANSI escape sequences from CLI tool output before parsing it.
#[must_use]
pub fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut in_escape = false;
    for c in s.chars() {
        if in_escape {
            if c.is_ascii_alphabetic() {
                in_escape = false;
            }
        } else if c == '\x1b' {
            in_escape = true;
        } else {
            result.push(c);
        }
    }
    result
}

/// Check if a command is available on the system PATH.
#[must_use]
pub fn which(cmd: &str) -> bool {
    Command::new("which")
        .arg(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
