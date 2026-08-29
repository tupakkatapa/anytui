//! Network TUI parsing utilities.

/// A Wi-Fi network discovered during scanning.
#[derive(Clone, Debug, PartialEq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    pub connected: bool,
}

/// Split a string by delimiter, respecting backslash escaping.
#[must_use]
pub fn split_escaped(s: &str, delimiter: char) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut escape = false;

    for c in s.chars() {
        if escape {
            current.push(c);
            escape = false;
        } else if c == '\\' {
            escape = true;
        } else if c == delimiter {
            fields.push(current.clone());
            current.clear();
        } else {
            current.push(c);
        }
    }
    fields.push(current);
    fields
}

/// Parse nmcli -t output.
/// Format: SSID:SIGNAL:SECURITY:ACTIVE (colon-separated, with \: escaping)
#[must_use]
pub fn parse_nmcli_output(output: &str) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();

    for line in output.lines() {
        let fields = split_escaped(line, ':');
        if fields.len() < 4 {
            continue;
        }

        let ssid = fields[0].clone();
        if ssid.is_empty() {
            continue;
        }

        let signal: u8 = fields[1].parse().unwrap_or(0);
        let secured = !fields[2].is_empty() && fields[2] != "--";
        let connected = fields[3] == "yes";

        networks.push(WifiNetwork {
            ssid,
            signal,
            secured,
            connected,
        });
    }

    networks
}

/// Parse `wpa_cli` `scan_results` output.
/// Format: `bssid\tfrequency\tsignal_level\tflags\tssid`
#[must_use]
pub fn parse_wpa_scan_results(output: &str, connected: Option<&str>) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();

    for line in output.lines().skip(1) {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 5 {
            continue;
        }

        let signal_dbm: i32 = parts[2].parse().unwrap_or(-100);
        let signal = dbm_to_percent(signal_dbm);

        let flags = parts[3];
        let secured = flags.contains("WPA") || flags.contains("WEP");
        let ssid = parts[4..].join("\t");

        if ssid.is_empty() {
            continue;
        }

        let is_connected = connected.is_some_and(|c| c == ssid);

        networks.push(WifiNetwork {
            ssid,
            signal,
            secured,
            connected: is_connected,
        });
    }

    networks
}

/// Parse iwctl `get-networks` output (expects ANSI-stripped input).
///
/// Data rows start after the second full-width dashed separator line
/// (the column-header line sits between the two separators). The
/// connected network is marked with a leading `>`; signal strength is a
/// trailing run of asterisks (`*` to `****`).
#[must_use]
pub fn parse_iwctl_networks(output: &str, connected: Option<&str>) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();
    let mut in_data = false;
    let mut header_count = 0;

    for line in output.lines() {
        if line.contains("----") {
            header_count += 1;
            if header_count >= 2 {
                in_data = true;
            }
            continue;
        }

        if !in_data {
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let is_connected_indicator = trimmed.starts_with('>');
        let line_clean = trimmed.trim_start_matches('>').trim_start();

        // Signal strength: trailing asterisks (one star = 25%).
        let signal_count = line_clean
            .chars()
            .rev()
            .take_while(|c| *c == '*' || c.is_whitespace())
            .filter(|c| *c == '*')
            .count();
        let signal = u8::try_from((signal_count * 25).min(100)).unwrap_or(100);

        let without_signal = line_clean.trim_end_matches(|c: char| c == '*' || c.is_whitespace());
        let parts: Vec<&str> = without_signal.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }

        // Last column is security; SSID is everything before it.
        let security = parts.last().copied().unwrap_or("");
        let secured = security != "open";
        let ssid = parts[..parts.len() - 1].join(" ");

        if ssid.is_empty() || ssid == "Network name" {
            continue;
        }

        let is_connected = is_connected_indicator || connected.is_some_and(|c| c == ssid);

        networks.push(WifiNetwork {
            ssid,
            signal,
            secured,
            connected: is_connected,
        });
    }

    networks
}

/// Convert dBm signal strength to percentage (0-100).
#[must_use]
pub fn dbm_to_percent(dbm: i32) -> u8 {
    u8::try_from(((dbm + 100).clamp(0, 100) * 100 / 70).clamp(0, 100)).unwrap_or(100)
}

pub use tuigreat::strip_ansi;

/// Check whether a PAM service file enables `pam_u2f` on an active auth line.
#[must_use]
pub fn pam_has_u2f(pam_conf: &str) -> bool {
    pam_conf.lines().any(|line| {
        let line = line.trim();
        !line.starts_with('#') && line.starts_with("auth") && line.contains("pam_u2f.so")
    })
}

/// Check if an SSID appears in iwctl known-networks output (already ANSI-stripped).
#[must_use]
pub fn is_ssid_in_known_networks(output: &str, ssid: &str) -> bool {
    let mut in_data = false;
    let mut header_count = 0;

    for line in output.lines() {
        if line.contains("────") || line.contains("----") {
            header_count += 1;
            if header_count >= 2 {
                in_data = true;
            }
            continue;
        }
        if !in_data {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(ssid)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return true;
        }
    }
    false
}
