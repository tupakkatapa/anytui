use std::process::Command;
use tuigreat::AppResult;

use crate::network::WifiNetwork;
use nettui::parse_wpa_scan_results;

/// Ticks to wait after triggering scan before fetching results (~2000ms).
pub const SCAN_DELAY_TICKS: u32 = 20;

/// Trigger a Wi-Fi scan (non-blocking, returns immediately).
pub fn trigger_scan(interface: &str) {
    let _ = Command::new("wpa_cli")
        .args(["-i", interface, "scan"])
        .output();
}

/// Run a `wpa_cli` command and return its trimmed stdout.
fn wpa_cli(interface: &str, args: &[&str]) -> AppResult<String> {
    let output = Command::new("wpa_cli")
        .args(["-i", interface])
        .args(args)
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("wpa_cli {} failed: {stderr}", args.first().unwrap_or(&"")).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Run a `wpa_cli` command that must answer `OK` on stdout
/// (`wpa_cli` exits 0 even when it prints `FAIL`).
fn wpa_cli_ok(interface: &str, args: &[&str]) -> AppResult<()> {
    let stdout = wpa_cli(interface, args)?;
    if stdout.lines().any(|line| line.trim() == "OK") {
        Ok(())
    } else {
        Err(format!("wpa_cli {} failed: {stdout}", args.first().unwrap_or(&"")).into())
    }
}

/// `add_network` must print a numeric network id.
fn add_network(interface: &str) -> AppResult<String> {
    let net_id = wpa_cli(interface, &["add_network"])?;
    if net_id.parse::<u32>().is_err() {
        return Err(format!("wpa_cli add_network returned '{net_id}'").into());
    }
    Ok(net_id)
}

/// Add a network, apply settings, and select it; removes the half-configured
/// network again if any step fails.
fn connect_new_network(
    interface: &str,
    ssid: &str,
    settings: &[(&str, &str)],
) -> AppResult<String> {
    let net_id = add_network(interface)?;

    let configured = settings
        .iter()
        .try_for_each(|(key, value)| wpa_cli_ok(interface, &["set_network", &net_id, key, value]))
        .and_then(|()| wpa_cli_ok(interface, &["select_network", &net_id]));

    if let Err(e) = configured {
        let _ = wpa_cli(interface, &["remove_network", &net_id]);
        return Err(e);
    }
    Ok(format!("Connecting to {ssid}"))
}

/// Fetch scan results (non-blocking, reads cached results from `wpa_supplicant`).
pub fn get_networks(interface: &str) -> AppResult<Vec<WifiNetwork>> {
    let stdout = wpa_cli(interface, &["scan_results"])?;
    let connected_ssid = get_connected_network(interface);
    Ok(parse_wpa_scan_results(&stdout, connected_ssid.as_deref()))
}

/// Check if `wpa_supplicant` has a configured network for this SSID.
pub fn has_stored_credentials(interface: &str, ssid: &str) -> bool {
    find_configured_network(interface, ssid).is_some()
}

/// Remove the configured network and persist the change, so the credentials
/// do not come back on the next `wpa_supplicant` restart.
pub fn forget_network(interface: &str, ssid: &str) -> AppResult<()> {
    let Some(net_id) = find_configured_network(interface, ssid) else {
        return Err(format!("no stored credentials for '{ssid}'").into());
    };
    wpa_cli_ok(interface, &["remove_network", &net_id])?;
    wpa_cli_ok(interface, &["save_config"])
}

pub fn connect_wifi(interface: &str, ssid: &str, password: Option<&str>) -> AppResult<String> {
    let quoted_ssid = format!("\"{ssid}\"");

    // Without a password, try stored credentials first, then open network.
    let Some(psk) = password else {
        if let Some(net_id) = find_configured_network(interface, ssid) {
            wpa_cli_ok(interface, &["select_network", &net_id])?;
            return Ok(format!("Connecting to {ssid}"));
        }
        // No configured network — connect as open (key_mgmt=NONE)
        return connect_new_network(
            interface,
            ssid,
            &[("ssid", quoted_ssid.as_str()), ("key_mgmt", "NONE")],
        );
    };

    if psk.is_empty() {
        return Err(format!("'{ssid}' requires a password").into());
    }

    let quoted_psk = format!("\"{psk}\"");
    connect_new_network(
        interface,
        ssid,
        &[("ssid", quoted_ssid.as_str()), ("psk", quoted_psk.as_str())],
    )
}

/// Find an already-configured network by SSID in `wpa_supplicant`.
fn find_configured_network(interface: &str, ssid: &str) -> Option<String> {
    let output = Command::new("wpa_cli")
        .args(["-i", interface, "list_networks"])
        .output()
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines().skip(1) {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 && parts[1] == ssid {
            return Some(parts[0].to_string());
        }
    }
    None
}

fn get_connected_network(interface: &str) -> Option<String> {
    let output = Command::new("wpa_cli")
        .args(["-i", interface, "status"])
        .output()
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(ssid) = line.strip_prefix("ssid=") {
            return Some(ssid.to_string());
        }
    }
    None
}
