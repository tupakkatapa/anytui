use std::process::{Command, Output};
use tuigreat::AppResult;

use crate::network::WifiNetwork;
use nettui::{parse_iwctl_networks, strip_ansi};

/// Ticks to wait after triggering scan before fetching results (~500ms).
pub const SCAN_DELAY_TICKS: u32 = 5;

/// Trigger a Wi-Fi scan (non-blocking, returns immediately).
pub fn trigger_scan(interface: &str) {
    let _ = Command::new("iwctl")
        .args(["station", interface, "scan"])
        .output();
}

/// Human-readable error text for a failed iwctl invocation.
/// iwctl prints most errors to stdout, so fall back to it when stderr is empty.
fn command_error(output: &Output) -> String {
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    let stderr = stderr.trim();
    if stderr.is_empty() {
        strip_ansi(&String::from_utf8_lossy(&output.stdout))
            .trim()
            .to_string()
    } else {
        stderr.to_string()
    }
}

/// Fetch scan results (non-blocking, reads cached results from iwd).
pub fn get_networks(interface: &str) -> AppResult<Vec<WifiNetwork>> {
    let output = Command::new("iwctl")
        .args(["station", interface, "get-networks"])
        .output()?;

    if !output.status.success() {
        return Err(command_error(&output).into());
    }

    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    let connected = get_connected_network(interface);
    Ok(parse_iwctl_networks(&stdout, connected.as_deref()))
}

/// Check if iwd has stored credentials for a network.
pub fn has_stored_credentials(ssid: &str) -> bool {
    let Ok(output) = Command::new("iwctl")
        .args(["known-networks", "list"])
        .output()
    else {
        return false;
    };

    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    nettui::is_ssid_in_known_networks(&stdout, ssid)
}

/// Drop iwd's stored credentials for a network.
pub fn forget_network(ssid: &str) -> AppResult<()> {
    let output = Command::new("iwctl")
        .args(["known-networks", ssid, "forget"])
        .output()?;

    if !output.status.success() {
        return Err(command_error(&output).into());
    }
    Ok(())
}

pub fn connect_wifi(interface: &str, ssid: &str, password: Option<&str>) -> AppResult<String> {
    let output = if let Some(psk) = password {
        if psk.is_empty() {
            return Err(format!("'{ssid}' requires a password").into());
        }
        Command::new("iwctl")
            .args(["--passphrase", psk, "station", interface, "connect", ssid])
            .output()?
    } else {
        Command::new("iwctl")
            .args(["station", interface, "connect", ssid])
            .output()?
    };

    if output.status.success() {
        Ok(format!("Connecting to {ssid}"))
    } else {
        let msg = command_error(&output);
        if msg.is_empty() {
            Err(format!("Failed to connect to {ssid}").into())
        } else {
            Err(msg.into())
        }
    }
}

/// Get currently connected network from iwctl station show.
fn get_connected_network(interface: &str) -> Option<String> {
    let output = Command::new("iwctl")
        .args(["station", interface, "show"])
        .output()
        .ok()?;

    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Connected network") {
            let parts: Vec<&str> = trimmed.splitn(2, "Connected network").collect();
            if parts.len() == 2 {
                return Some(parts[1].trim().to_string());
            }
        }
    }
    None
}
