use std::process::Command;
use tuigreat::AppResult;

use crate::network::WifiNetwork;
use nettui::parse_nmcli_output;

/// Ticks to wait after triggering scan before fetching results (~1000ms).
pub const SCAN_DELAY_TICKS: u32 = 10;

/// Trigger a Wi-Fi scan (non-blocking, returns immediately).
pub fn trigger_scan(interface: &str) {
    let _ = Command::new("nmcli")
        .args(["dev", "wifi", "rescan", "ifname", interface])
        .output();
}

/// Fetch scan results (non-blocking, reads cached results from `NetworkManager`).
pub fn get_networks(interface: &str) -> AppResult<Vec<WifiNetwork>> {
    let output = Command::new("nmcli")
        .args([
            "-t",
            "-f",
            "SSID,SIGNAL,SECURITY,ACTIVE",
            "dev",
            "wifi",
            "list",
            "ifname",
            interface,
        ])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            stderr
        };
        return Err(msg.into());
    }

    Ok(parse_nmcli_output(&String::from_utf8_lossy(&output.stdout)))
}

/// Check if `NetworkManager` has a saved connection for this SSID.
pub fn has_stored_credentials(ssid: &str) -> bool {
    Command::new("nmcli")
        .args(["-t", "-f", "NAME", "connection", "show"])
        .output()
        .ok()
        .is_some_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|line| line == ssid)
        })
}

/// Delete the saved connection profile for a network.
pub fn forget_network(ssid: &str) -> AppResult<()> {
    let output = Command::new("nmcli")
        .args(["connection", "delete", "id", ssid])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("nmcli connection delete failed: {stderr}").into());
    }
    Ok(())
}

pub fn connect_wifi(interface: &str, ssid: &str, password: Option<&str>) -> AppResult<String> {
    let mut args = vec!["dev", "wifi", "connect", ssid, "ifname", interface];
    if let Some(psk) = password {
        if psk.is_empty() {
            return Err(format!("'{ssid}' requires a password").into());
        }
        args.extend(["password", psk]);
    }

    let output = Command::new("nmcli").args(&args).output()?;

    if output.status.success() {
        Ok(format!("Connecting to {ssid}"))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(format!("Failed to connect to {ssid}").into())
        } else {
            Err(stderr.into())
        }
    }
}
