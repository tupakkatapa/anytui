//! Opt-in debug logging.
//!
//! A TUI owns the terminal, so there is nowhere to print: anything written to
//! stdout or stderr lands under the alternate screen and is lost. Logging to a
//! file is the only way to see what a run actually did.
//!
//! Disabled unless [`enable`] is called, and then costs one atomic load per
//! call site.

use std::fmt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// Start logging to `path`, truncating anything already there.
///
/// # Errors
/// Returns an error if the file cannot be created.
pub fn enable(path: &Path) -> std::io::Result<()> {
    let file = File::create(path)?;
    // A second call is a caller mistake, not a reason to fail a run.
    let _ = LOG.set(Mutex::new(file));
    Ok(())
}

/// The log file's descriptor, for pointing other output at it.
#[must_use]
pub fn log_fd() -> Option<std::os::fd::RawFd> {
    use std::os::fd::AsRawFd;
    let log = LOG.get()?;
    let file = log.lock().ok()?;
    Some(file.as_raw_fd())
}

/// Whether logging is on. Use to skip building expensive messages.
#[must_use]
pub fn enabled() -> bool {
    LOG.get().is_some()
}

/// Write one line. Does nothing unless [`enable`] was called.
///
/// Logging must never take down the run it is meant to explain, so every
/// failure here is swallowed.
pub fn write(args: fmt::Arguments) {
    let Some(log) = LOG.get() else { return };
    let Ok(mut file) = log.lock() else { return };

    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let _ = writeln!(file, "[{millis}] {args}");
    let _ = file.flush();
}

/// Log a line when debugging is enabled.
///
/// ```ignore
/// tuigreat::debug!("scan finished: {} artists", artists.len());
/// ```
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => {
        $crate::debug::write(format_args!($($arg)*))
    };
}

/// Where stderr pointed before it was redirected, so it can be put back.
static SAVED_STDERR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Point stderr somewhere harmless for as long as the interface is up.
///
/// Libraries written in C -- ALSA is the usual culprit -- write straight to
/// file descriptor 2. That lands on top of the interface and stays there,
/// and no Rust-level handler can intercept it, so the descriptor itself has
/// to be moved. Goes to the debug log when one is open, otherwise `/dev/null`.
pub fn redirect_stderr() {
    use std::sync::atomic::Ordering;

    if SAVED_STDERR.load(Ordering::Relaxed) >= 0 {
        return;
    }

    // Keep a copy of the real stderr so panics stay visible.
    let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
    if saved < 0 {
        return;
    }

    let target = if let Some(fd) = log_fd() {
        fd
    } else {
        let null = c"/dev/null";
        let fd = unsafe { libc::open(null.as_ptr(), libc::O_WRONLY) };
        if fd < 0 {
            unsafe { libc::close(saved) };
            return;
        }
        fd
    };

    unsafe { libc::dup2(target, libc::STDERR_FILENO) };
    SAVED_STDERR.store(saved, Ordering::Relaxed);
}

/// Put stderr back, so anything printed after the interface closes -- a panic
/// message above all -- is seen.
pub fn restore_stderr() {
    use std::sync::atomic::Ordering;

    let saved = SAVED_STDERR.swap(-1, Ordering::Relaxed);
    if saved >= 0 {
        unsafe {
            libc::dup2(saved, libc::STDERR_FILENO);
            libc::close(saved);
        }
    }
}

/// Handle `--help`, `--version` and `--debug` before the interface starts.
///
/// Returns `false` when the program should exit, having already printed what
/// was asked for. Every tool takes the same three flags, so they are parsed
/// in one place rather than five.
///
/// # Panics
/// Does not panic; a debug log that cannot be created is reported and ignored.
#[must_use]
pub fn handle_common_flags(name: &str, version: &str, usage: &str) -> bool {
    let mut wants_debug = None;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{name} {version}\n\n{usage}");
                return false;
            }
            "-V" | "--version" => {
                println!("{name} {version}");
                return false;
            }
            "--debug" => wants_debug = Some(format!("/tmp/{name}-debug.log")),
            other => {
                if let Some(path) = other.strip_prefix("--debug=") {
                    wants_debug = Some(path.to_string());
                } else if other.starts_with('-') {
                    // Silently ignoring a flag looks like it worked.
                    eprintln!("{name}: unknown option '{other}'\n\n{usage}");
                    return false;
                }
            }
        }
    }

    if let Some(path) = wants_debug
        && let Err(e) = enable(Path::new(&path))
    {
        eprintln!("{name}: cannot write {path}: {e}");
    }

    true
}
