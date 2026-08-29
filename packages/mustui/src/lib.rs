//! Music library scanning, exposed as a library so it can be tested
//! independently of the TUI.

pub mod library;

use std::path::PathBuf;

/// Where `--debug` logs when given no path of its own.
pub const DEFAULT_DEBUG_LOG: &str = "/tmp/mustui-debug.log";

/// Split `--debug` / `--debug=FILE` out of the arguments.
///
/// The flag never consumes the argument after it. Music directories are
/// positional, so `mustui --debug /music` would otherwise be ambiguous --
/// and the guess went the wrong way, taking the library path as a log file.
#[must_use]
pub fn take_debug_flag(args: Vec<String>) -> (Vec<String>, Option<PathBuf>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut log = None;

    for arg in args {
        if let Some(path) = arg.strip_prefix("--debug=") {
            log = Some(PathBuf::from(path));
        } else if arg == "--debug" {
            log = Some(PathBuf::from(DEFAULT_DEBUG_LOG));
        } else {
            rest.push(arg);
        }
    }

    (rest, log)
}
