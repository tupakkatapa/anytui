use nettui::{
    dbm_to_percent, is_ssid_in_known_networks, parse_iwctl_networks, parse_nmcli_output,
    parse_wpa_scan_results, split_escaped, strip_ansi,
};

// ============================================================================
// split_escaped tests
// ============================================================================

#[test]
fn test_split_escaped_simple() {
    assert_eq!(split_escaped("a:b:c", ':'), vec!["a", "b", "c"]);
}

#[test]
fn test_split_escaped_with_escape() {
    assert_eq!(split_escaped(r"a\:b:c", ':'), vec!["a:b", "c"]);
}

#[test]
fn test_split_escaped_escaped_backslash() {
    assert_eq!(split_escaped(r"a\\:b", ':'), vec![r"a\", "b"]);
}

#[test]
fn test_split_escaped_empty_fields() {
    assert_eq!(split_escaped("a::c", ':'), vec!["a", "", "c"]);
    assert_eq!(split_escaped(":b:", ':'), vec!["", "b", ""]);
}

#[test]
fn test_split_escaped_single() {
    assert_eq!(split_escaped("single", ':'), vec!["single"]);
}

// ============================================================================
// parse_nmcli_output tests
// ============================================================================

#[test]
fn test_nmcli_basic() {
    let output = "MyNetwork:75:WPA2-PSK:no\nOpenNet:50:--:no\nConnected:80:WPA:yes";
    let networks = parse_nmcli_output(output);

    assert_eq!(networks.len(), 3);

    assert_eq!(networks[0].ssid, "MyNetwork");
    assert_eq!(networks[0].signal, 75);
    assert!(networks[0].secured);
    assert!(!networks[0].connected);

    assert_eq!(networks[1].ssid, "OpenNet");
    assert!(!networks[1].secured);

    assert_eq!(networks[2].ssid, "Connected");
    assert!(networks[2].connected);
}

#[test]
fn test_nmcli_empty_output() {
    assert!(parse_nmcli_output("").is_empty());
}

#[test]
fn test_nmcli_empty_ssid_skipped() {
    let output = ":50:WPA:no\nValid:60:WPA:no";
    let networks = parse_nmcli_output(output);
    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "Valid");
}

#[test]
fn test_nmcli_escaped_colon_ssid() {
    let output = r"My\:Network:75:WPA:no";
    let networks = parse_nmcli_output(output);
    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "My:Network");
}

#[test]
fn test_nmcli_escaped_backslash_ssid() {
    let output = r"Back\\slash:60:WPA:no";
    let networks = parse_nmcli_output(output);
    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, r"Back\slash");
}

#[test]
fn test_nmcli_malformed_skipped() {
    let output = "TooFew:50\nValid:60:WPA:no";
    let networks = parse_nmcli_output(output);
    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "Valid");
}

// ============================================================================
// parse_wpa_scan_results tests
// ============================================================================

#[test]
fn test_wpa_basic() {
    let output = "bssid / frequency / signal level / flags / ssid\n\
                  aa:bb:cc:dd:ee:ff\t2437\t-45\t[WPA2-PSK-CCMP][ESS]\tMyNetwork";
    let networks = parse_wpa_scan_results(output, None);

    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "MyNetwork");
    assert_eq!(networks[0].signal, 78);
    assert!(networks[0].secured);
    assert!(!networks[0].connected);
}

#[test]
fn test_wpa_tab_joined_ssid() {
    let output = "header\naa:bb:cc:dd:ee:ff\t2437\t-45\t[WPA2]\tMy\tNetwork";
    let networks = parse_wpa_scan_results(output, None);

    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "My\tNetwork");
}

#[test]
fn test_wpa_flags_without_wpa_are_open() {
    let output = "header\naa:bb:cc:dd:ee:ff\t2437\t-50\t[ESS]\tOpenNetwork";
    let networks = parse_wpa_scan_results(output, None);

    assert_eq!(networks.len(), 1);
    assert!(!networks[0].secured);
}

#[test]
fn test_wpa_connected() {
    let output = "header\naa:bb:cc:dd:ee:ff\t2437\t-45\t[WPA2]\tMyNetwork";
    let networks = parse_wpa_scan_results(output, Some("MyNetwork"));

    assert_eq!(networks.len(), 1);
    assert!(networks[0].connected);
}

#[test]
fn test_wpa_empty_output() {
    assert!(parse_wpa_scan_results("", None).is_empty());
    assert!(
        parse_wpa_scan_results("bssid / frequency / signal level / flags / ssid", None).is_empty()
    );
}

// ============================================================================
// parse_iwctl_networks tests
// ============================================================================

const IWCTL_SEP: &str =
    "--------------------------------------------------------------------------------";

/// Build realistic iwctl `get-networks` output: title line, then TWO
/// full-width dashed separators with the column-header line between them.
fn iwctl_output(rows: &[&str]) -> String {
    let mut out = String::new();
    out.push_str("                               Available networks\n");
    out.push_str(IWCTL_SEP);
    out.push('\n');
    out.push_str("      Network name                   Security            Signal\n");
    out.push_str(IWCTL_SEP);
    out.push('\n');
    for row in rows {
        out.push_str(row);
        out.push('\n');
    }
    out
}

#[test]
fn test_iwctl_realistic_output_with_ansi_connected_row() {
    let raw = iwctl_output(&[
        "  \x1b[0m>   \x1b[1;90mHomeNet\x1b[0m                    psk                 ****",
        "      Cafe Open                      open                **",
        "      SSID with spaces               psk                 ***",
    ]);
    let networks = parse_iwctl_networks(&strip_ansi(&raw), None);

    assert_eq!(networks.len(), 3);

    assert_eq!(networks[0].ssid, "HomeNet");
    assert!(networks[0].connected);
    assert!(networks[0].secured);
    assert_eq!(networks[0].signal, 100);

    assert_eq!(networks[1].ssid, "Cafe Open");
    assert!(!networks[1].connected);
    assert!(!networks[1].secured);
    assert_eq!(networks[1].signal, 50);

    assert_eq!(networks[2].ssid, "SSID with spaces");
    assert!(networks[2].secured);
    assert_eq!(networks[2].signal, 75);
}

#[test]
fn test_iwctl_ssid_containing_word_open_stays_secured() {
    let output = iwctl_output(&["      open kitchen                   psk                 **"]);
    let networks = parse_iwctl_networks(&output, None);

    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "open kitchen");
    assert!(networks[0].secured);
}

#[test]
fn test_iwctl_unicode_ssid() {
    let output = iwctl_output(&["      Café Ünïcode                   psk                 ***"]);
    let networks = parse_iwctl_networks(&output, None);

    assert_eq!(networks.len(), 1);
    assert_eq!(networks[0].ssid, "Café Ünïcode");
    assert_eq!(networks[0].signal, 75);
}

#[test]
fn test_iwctl_signal_levels() {
    let output = iwctl_output(&[
        "      Strong                         psk                 ****",
        "      Medium                         psk                 **",
        "      Weak                           psk                 *",
    ]);
    let networks = parse_iwctl_networks(&output, None);

    assert_eq!(networks.len(), 3);
    assert_eq!(networks[0].signal, 100);
    assert_eq!(networks[1].signal, 50);
    assert_eq!(networks[2].signal, 25);
}

#[test]
fn test_iwctl_connected_by_name() {
    let output = iwctl_output(&["      HomeNet                        psk                 ****"]);
    let networks = parse_iwctl_networks(&output, Some("HomeNet"));

    assert_eq!(networks.len(), 1);
    assert!(networks[0].connected);
}

#[test]
fn test_iwctl_empty_output() {
    assert!(parse_iwctl_networks("", None).is_empty());
}

#[test]
fn test_iwctl_headers_only() {
    let output = iwctl_output(&[]);
    assert!(parse_iwctl_networks(&output, None).is_empty());
}

// ============================================================================
// dbm_to_percent tests
// ============================================================================

#[test]
fn test_dbm_conversion_exact() {
    assert_eq!(dbm_to_percent(-45), 78);
    assert_eq!(dbm_to_percent(-65), 50);
    assert_eq!(dbm_to_percent(-30), 100);
    assert_eq!(dbm_to_percent(-100), 0);
}

#[test]
fn test_dbm_conversion_clamps() {
    assert_eq!(dbm_to_percent(0), 100);
    assert_eq!(dbm_to_percent(-200), 0);
}

// ============================================================================
// strip_ansi tests
// ============================================================================

#[test]
fn test_strip_ansi_plain_text() {
    assert_eq!(strip_ansi("hello world"), "hello world");
}

#[test]
fn test_strip_ansi_color_codes() {
    assert_eq!(strip_ansi("\x1b[1;31mred\x1b[0m"), "red");
}

#[test]
fn test_strip_ansi_mixed() {
    assert_eq!(
        strip_ansi("  \x1b[1mMyNetwork\x1b[0m            psk"),
        "  MyNetwork            psk"
    );
}

#[test]
fn test_strip_ansi_empty() {
    assert_eq!(strip_ansi(""), "");
}

// ============================================================================
// is_ssid_in_known_networks tests
// ============================================================================

#[test]
fn test_known_networks_found() {
    let output = "\
                Available known networks
  ────────────────────────────────────────
  Name                  Security  Hidden
  ────────────────────────────────────────
  MyNetwork             psk       no
  OfficeWifi            psk       no";
    assert!(is_ssid_in_known_networks(output, "MyNetwork"));
    assert!(is_ssid_in_known_networks(output, "OfficeWifi"));
}

#[test]
fn test_known_networks_not_found() {
    let output = "\
                Available known networks
  ────────────────────────────────────────
  Name                  Security  Hidden
  ────────────────────────────────────────
  MyNetwork             psk       no";
    assert!(!is_ssid_in_known_networks(output, "Unknown"));
}

#[test]
fn test_known_networks_prefix_no_false_positive() {
    let output = "\
                Available known networks
  ────────────────────────────────────────
  Name                  Security  Hidden
  ────────────────────────────────────────
  NetworkLong           psk       no";
    assert!(!is_ssid_in_known_networks(output, "Network"));
    assert!(is_ssid_in_known_networks(output, "NetworkLong"));
}

#[test]
fn test_known_networks_empty_output() {
    assert!(!is_ssid_in_known_networks("", "Anything"));
}

#[test]
fn test_known_networks_no_data_rows() {
    let output = "\
  Name       Security
  ──────────────────";
    assert!(!is_ssid_in_known_networks(output, "Anything"));
}

// ============================================================================
// PAM u2f detection
// ============================================================================

#[test]
fn test_pam_has_u2f_detects_auth_line() {
    let conf = "account required pam_unix.so\n\
                auth sufficient /nix/store/xxx-pam_u2f-1.4.0/lib/security/pam_u2f.so # u2f\n\
                auth sufficient pam_unix.so likeauth try_first_pass\n";
    assert!(nettui::pam_has_u2f(conf));
}

#[test]
fn test_pam_has_u2f_ignores_comments_and_other_stacks() {
    // Commented-out line does not count
    assert!(!nettui::pam_has_u2f(
        "# auth sufficient pam_u2f.so\nauth required pam_unix.so\n"
    ));
    // pam_u2f outside an auth line does not count
    assert!(!nettui::pam_has_u2f(
        "session optional pam_u2f.so\nauth required pam_deny.so\n"
    ));
    assert!(!nettui::pam_has_u2f(""));
}
