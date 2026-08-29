use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use tuigreat::AppResult;

pub use nettui::WifiNetwork;

static USE_SUDO: OnceLock<bool> = OnceLock::new();

/// Failure modes of privileged command execution.
#[derive(Debug)]
pub enum SudoError {
    /// Sudo needs a password and none was supplied.
    PasswordRequired,
    /// The supplied password was rejected.
    IncorrectPassword,
    /// The command itself failed (or could not be spawned).
    Command(String),
}

impl std::fmt::Display for SudoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PasswordRequired => write!(f, "Sudo password required"),
            Self::IncorrectPassword => write!(f, "Incorrect password"),
            Self::Command(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SudoError {}

fn io_err(e: &std::io::Error) -> SudoError {
    SudoError::Command(e.to_string())
}

/// Find the sudo binary. NixOS requires the wrapped sudo with setuid bit,
/// but we try the standard `sudo` from PATH first for portability.
fn find_sudo() -> &'static str {
    use std::sync::OnceLock;
    static SUDO_PATH: OnceLock<&'static str> = OnceLock::new();
    SUDO_PATH.get_or_init(|| {
        if tuigreat::which("sudo") {
            "sudo"
        } else if std::path::Path::new("/run/wrappers/bin/sudo").exists() {
            "/run/wrappers/bin/sudo"
        } else {
            "sudo" // fallback, will error naturally if missing
        }
    })
}

/// Wi-Fi backend selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WifiBackend {
    Iwd,
    Wpa,
    Nmcli,
}

impl std::fmt::Display for WifiBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Iwd => write!(f, "iwd"),
            Self::Wpa => write!(f, "wpa"),
            Self::Nmcli => write!(f, "nmcli"),
        }
    }
}

/// Detect available Wi-Fi backend, in preference order.
pub fn detect_wifi_backend() -> Option<WifiBackend> {
    if tuigreat::which("iwctl") {
        Some(WifiBackend::Iwd)
    } else if tuigreat::which("wpa_cli") {
        Some(WifiBackend::Wpa)
    } else if tuigreat::which("nmcli") {
        Some(WifiBackend::Nmcli)
    } else {
        None
    }
}

pub fn needs_sudo() -> bool {
    *USE_SUDO.get_or_init(|| unsafe { libc::geteuid() != 0 })
}

/// Check if we have cached sudo credentials (no password needed)
pub fn has_sudo_cached() -> bool {
    if !needs_sudo() {
        return true;
    }
    Command::new(find_sudo())
        .args(["--non-interactive", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Run a command with sudo, using provided password if needed.
pub fn run_with_sudo(
    program: &str,
    args: &[&str],
    password: Option<&str>,
) -> Result<String, SudoError> {
    if !needs_sudo() {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| io_err(&e))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).to_string());
        }
        return Err(SudoError::Command(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    // Try non-interactive first (cached credentials). LC_ALL=C pins sudo's
    // messages to English — the auth-failure detection below matches on them.
    let try_cached = Command::new(find_sudo())
        .env("LC_ALL", "C")
        .args(["--non-interactive", program])
        .args(args)
        .output()
        .map_err(|e| io_err(&e))?;

    if try_cached.status.success() {
        return Ok(String::from_utf8_lossy(&try_cached.stdout).to_string());
    }

    // Distinguish auth failure (sudo -n prints "a password is required")
    // from the command itself failing under cached credentials.
    let cached_stderr = String::from_utf8_lossy(&try_cached.stderr)
        .trim()
        .to_string();
    if !cached_stderr.contains("password is required") {
        return Err(SudoError::Command(cached_stderr));
    }

    let Some(pass) = password else {
        return Err(SudoError::PasswordRequired);
    };
    run_with_password(program, args, pass)
}

/// True when the sudo PAM stack includes `pam_u2f` (hardware-key touch auth).
pub fn sudo_uses_u2f() -> bool {
    std::fs::read_to_string("/etc/pam.d/sudo").is_ok_and(|c| nettui::pam_has_u2f(&c))
}

/// Run a command under sudo relying on hardware-key (`pam_u2f`) touch.
/// Stdin is closed immediately so password auth fails fast on EOF instead of
/// hanging, while `pam_u2f` completes as soon as the key is touched.
pub fn run_with_sudo_touch(program: &str, args: &[&str]) -> Result<String, SudoError> {
    let mut child = Command::new(find_sudo())
        .env("LC_ALL", "C")
        .args(["-S", program])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io_err(&e))?;
    drop(child.stdin.take());

    let output = child.wait_with_output().map_err(|e| io_err(&e))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(SudoError::Command(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }
}

/// Toggle an interface via hardware-key sudo auth (see [`run_with_sudo_touch`]).
pub fn toggle_interface_touch(interface: &str, bring_up: bool) -> Result<String, SudoError> {
    let action = if bring_up { "up" } else { "down" };
    run_with_sudo_touch("networkctl", &[action, interface]).map(|_| format!("{interface} {action}"))
}

/// Run a command via `sudo -S`, feeding the password on stdin.
fn run_with_password(program: &str, args: &[&str], pass: &str) -> Result<String, SudoError> {
    // LC_ALL=C: the password-rejection detection below matches English text.
    let mut child = Command::new(find_sudo())
        .env("LC_ALL", "C")
        .args(["-S", program])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io_err(&e))?;

    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "{pass}").map_err(|e| io_err(&e))?;
    }

    let output = child.wait_with_output().map_err(|e| io_err(&e))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("incorrect password") || stderr.contains("Sorry") {
            Err(SudoError::IncorrectPassword)
        } else {
            Err(SudoError::Command(stderr.trim().to_string()))
        }
    }
}

#[derive(Clone)]
pub struct Interface {
    pub name: String,
    pub itype: String,
    pub oper_state: String,
    pub address: Option<String>,
}

pub fn get_interfaces() -> AppResult<Vec<Interface>> {
    let output = Command::new("networkctl")
        .args(["--json=short", "list"])
        .output()?;

    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or(serde_json::json!({"Interfaces": []}));

    let interfaces = json["Interfaces"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|iface| {
                    let name = iface["Name"].as_str()?.to_string();

                    // Skip loopback
                    if name == "lo" {
                        return None;
                    }

                    let itype = iface["Type"].as_str().unwrap_or("unknown").to_string();
                    let oper_state = iface["OperationalState"]
                        .as_str()
                        .unwrap_or("off")
                        .to_string();

                    // Get IPv4 address from Addresses array
                    let address = iface["Addresses"].as_array().and_then(|addrs| {
                        addrs.iter().find_map(|a| {
                            let bytes = a["Address"].as_array()?;
                            if bytes.len() == 4 {
                                let ip: Vec<String> = bytes
                                    .iter()
                                    .filter_map(|b| b.as_u64().map(|n| n.to_string()))
                                    .collect();
                                if ip.len() == 4 {
                                    return Some(ip.join("."));
                                }
                            }
                            None
                        })
                    });

                    Some(Interface {
                        name,
                        itype,
                        oper_state,
                        address,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(interfaces)
}

pub fn toggle_interface(
    interface: &str,
    bring_up: bool,
    password: Option<&str>,
) -> Result<String, SudoError> {
    let action = if bring_up { "up" } else { "down" };
    run_with_sudo("networkctl", &[action, interface], password)
        .map(|_| format!("{interface} {action}"))
}
