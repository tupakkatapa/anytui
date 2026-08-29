mod backends;
mod network;

use std::time::{Duration, Instant};

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use tuigreat::{
    Action, App, AppResult, StatusLevel, Theme, Worker,
    widgets::{
        ConfirmEvent, ConfirmPopup, Footer, HelpPopup, InputEvent, SearchDirection, SearchPopup,
        SelectableList, Tabs, TextInput,
    },
    yank,
};

use network::{
    Interface, SudoError, WifiBackend, WifiNetwork, detect_wifi_backend, get_interfaces,
    has_sudo_cached, needs_sudo, toggle_interface,
};

/// Re-probe `sudo -n` at most this often.
const SUDO_PROBE_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Default)]
enum UiMode {
    #[default]
    Normal,
    Help,
    Search,
    Jump {
        forward: bool,
    },
    PasswordInput,
    SudoPassword {
        iface: String,
        bring_up: bool,
    },
    SudoForScan,
}

/// Wi-Fi scanning state
#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
struct WifiState {
    available: bool,
    scanned: bool,
    scanning: bool,
    /// True between `trigger_scan` and `get_networks` (two-phase non-blocking scan).
    scan_triggered: bool,
}

/// Pending refresh after interface toggle (tick-based delay instead of `Thread::sleep`)
#[derive(Debug, Clone, Copy, Default)]
struct PendingRefresh {
    ticks_remaining: u32,
}

/// What to do once a hardware-key sudo touch completes (or fails over to
/// the password popup).
#[derive(Debug, Clone)]
enum PendingSudo {
    Toggle { iface: String, bring_up: bool },
    Scan,
}

struct NetTui {
    theme: Theme,
    tabs: Tabs,
    interfaces: SelectableList<Interface>,
    networks: SelectableList<WifiNetwork>,
    mode: UiMode,
    status: String,
    backend: Option<WifiBackend>,
    wifi: WifiState,
    scan_tick: u32,
    iface_tick: u32,
    pending_refresh: PendingRefresh,
    /// Shared masked input for all password popups; `mode` decides whose submit runs.
    input: TextInput,
    pending_ssid: String,
    /// Cached `sudo -n` probe result and when it was taken.
    sudo_probe: Option<(bool, Instant)>,
    /// Background connect jobs; results drain in `tick`.
    worker: Worker<Result<String, String>>,
    /// Background hardware-key (`pam_u2f`) sudo attempts; results drain in `tick`.
    sudo_worker: Worker<Result<String, String>>,
    /// Follow-up for the in-flight or failed-over sudo touch.
    pending_sudo: Option<PendingSudo>,
    /// Confirmation for dropping stored Wi-Fi credentials.
    confirm: Option<ConfirmPopup<String>>,
    /// Background interface listing; `networkctl` is a subprocess, so the
    /// periodic poll must not run on the render thread.
    iface_worker: Worker<Result<Vec<Interface>, String>>,
}

impl NetTui {
    fn new() -> AppResult<Self> {
        let interfaces = get_interfaces()?;

        let backend = detect_wifi_backend();
        let app_title = match backend {
            Some(b) => format!("Network Manager v{} ({b})", env!("CARGO_PKG_VERSION")),
            None => format!("Network Manager v{}", env!("CARGO_PKG_VERSION")),
        };

        Ok(Self {
            theme: Theme::default(),
            tabs: Tabs::new(vec!["Interfaces".to_string(), "Wi-Fi".to_string()])
                .with_app_title(&app_title),
            interfaces: SelectableList::new(interfaces, |i| {
                let addr = i.address.as_deref().unwrap_or("-");
                format!(
                    "{:<14} {:>10}  {:<12}  {}",
                    i.name, i.itype, i.oper_state, addr
                )
            })
            .with_empty_text("No interfaces found")
            .with_key_fn(|i| i.name.clone()),
            networks: SelectableList::new(vec![], |n: &WifiNetwork| {
                let connected = if n.connected { "*" } else { " " };
                let security = if n.secured { "WPA" } else { "   " };
                format!("{} {:3}% {} {}", connected, n.signal, security, n.ssid)
            })
            .with_empty_text("No networks — press r to scan")
            .with_key_fn(|n| n.ssid.clone()),
            mode: UiMode::default(),
            status: String::new(),
            backend,
            wifi: WifiState {
                available: backend.is_some(),
                scanned: false,
                scanning: false,
                scan_triggered: false,
            },
            scan_tick: 0,
            iface_tick: 0,
            pending_refresh: PendingRefresh::default(),
            input: TextInput::new(true),
            pending_ssid: String::new(),
            sudo_probe: None,
            worker: Worker::new(),
            sudo_worker: Worker::new(),
            pending_sudo: None,
            confirm: None,
            iface_worker: Worker::new(),
        })
    }

    fn current_tab(&self) -> usize {
        self.tabs.selected()
    }

    fn has_wifi_enabled(&self) -> bool {
        self.interfaces
            .items()
            .iter()
            .any(|i| i.itype == "wlan" && i.oper_state != "off")
    }

    /// Cached `sudo -n` probe; re-checks at most every [`SUDO_PROBE_INTERVAL`].
    fn sudo_cached(&mut self) -> bool {
        if !needs_sudo() {
            return true;
        }
        if let Some((value, at)) = self.sudo_probe
            && at.elapsed() < SUDO_PROBE_INTERVAL
        {
            return value;
        }
        let value = has_sudo_cached();
        self.sudo_probe = Some((value, Instant::now()));
        value
    }

    /// Force a fresh probe after any sudo-using action.
    fn invalidate_sudo_probe(&mut self) {
        self.sudo_probe = None;
    }

    /// Refresh the interface list; on failure keep the previous list and
    /// surface the error in the status bar.
    fn refresh(&mut self) {
        match get_interfaces() {
            Ok(items) => self.interfaces.set_items(items),
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    /// Start a background interface listing, unless one is already running.
    fn start_interface_poll(&mut self) {
        if self.iface_worker.busy() {
            return;
        }
        self.iface_worker
            .spawn(|| get_interfaces().map_err(|e| e.to_string()));
    }

    /// Phase 1: Trigger a Wi-Fi scan (non-blocking).
    fn trigger_wifi_scan(&mut self) {
        let Some(backend) = self.backend else { return };
        if let Some(iface) = self.selected_wifi_interface().map(|i| i.name.clone()) {
            backends::trigger_scan(backend, &iface);
            self.wifi.scanning = true;
            self.wifi.scan_triggered = true;
            self.scan_tick = 0;
            // Don't clobber " Connecting to ..." while a connect is in flight
            if !self.worker.busy() {
                self.status = " Scanning...".to_string();
            }
        }
    }

    /// Phase 2: Fetch scan results (non-blocking, reads cached results).
    /// On backend failure the previous list is kept and the error shown.
    fn fetch_wifi_networks(&mut self) {
        let Some(backend) = self.backend else { return };
        let Some(iface_name) = self.selected_wifi_interface().map(|i| i.name.clone()) else {
            return;
        };

        self.wifi.scanned = true;
        self.wifi.scanning = false;
        self.wifi.scan_triggered = false;

        match backends::get_networks(backend, &iface_name) {
            Ok(networks) => {
                let count = networks.len();
                self.networks.set_items(networks);
                if !self.worker.busy() {
                    self.status = format!(" {count} networks found");
                }
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    /// Toggle an interface up/down, opening the sudo popup when needed.
    fn apply_interface_toggle(&mut self, iface: &str, bring_up: bool, password: Option<&str>) {
        let result = toggle_interface(iface, bring_up, password);
        self.invalidate_sudo_probe();
        match result {
            Ok(msg) => {
                self.status = format!(" {msg}");
                // Schedule a refresh after a short delay (3 ticks = 300ms)
                self.pending_refresh.ticks_remaining = 3;
            }
            Err(SudoError::PasswordRequired) => {
                // Prefer a hardware-key touch when the PAM stack has pam_u2f;
                // the password popup remains the fallback.
                if network::sudo_uses_u2f() {
                    self.start_sudo_touch(PendingSudo::Toggle {
                        iface: iface.to_string(),
                        bring_up,
                    });
                } else {
                    self.input.clear();
                    self.mode = UiMode::SudoPassword {
                        iface: iface.to_string(),
                        bring_up,
                    };
                }
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    /// Run the pending privileged action on the sudo worker, authenticating
    /// via hardware-key touch; `poll_sudo_worker` handles the outcome.
    fn start_sudo_touch(&mut self, pending: PendingSudo) {
        if self.sudo_worker.busy() {
            self.status = " Waiting for security key...".to_string();
            return;
        }
        self.status = " Touch your security key...".to_string();
        match &pending {
            PendingSudo::Toggle { iface, bring_up } => {
                let (iface, bring_up) = (iface.clone(), *bring_up);
                self.sudo_worker.spawn(move || {
                    network::toggle_interface_touch(&iface, bring_up).map_err(|e| e.to_string())
                });
            }
            PendingSudo::Scan => {
                self.sudo_worker.spawn(|| {
                    network::run_with_sudo_touch("true", &[])
                        .map(|_| "Authenticated".to_string())
                        .map_err(|e| e.to_string())
                });
            }
        }
        self.pending_sudo = Some(pending);
    }

    /// Drain hardware-key sudo results: success runs the follow-up, failure
    /// (no touch / timeout) falls back to the password popup.
    fn poll_sudo_worker(&mut self) {
        for msg in self.sudo_worker.poll() {
            self.invalidate_sudo_probe();
            let pending = self.pending_sudo.take();
            if let Ok(m) = msg {
                self.status = format!(" {m}");
                match pending {
                    Some(PendingSudo::Toggle { .. }) => {
                        self.pending_refresh.ticks_remaining = 3;
                    }
                    Some(PendingSudo::Scan) => self.trigger_wifi_scan(),
                    None => {}
                }
            } else {
                self.input.clear();
                self.status = " Key not touched — enter sudo password".to_string();
                match pending {
                    Some(PendingSudo::Toggle { iface, bring_up }) => {
                        self.mode = UiMode::SudoPassword { iface, bring_up };
                    }
                    Some(PendingSudo::Scan) => self.mode = UiMode::SudoForScan,
                    None => {}
                }
            }
        }
    }

    fn toggle_selected_interface(&mut self) {
        let Some(iface) = self.interfaces.selected() else {
            return;
        };
        let bring_up = iface.oper_state == "off";
        let name = iface.name.clone();
        self.apply_interface_toggle(&name, bring_up, None);
    }

    /// The wireless interface to act on: the highlighted one when it is
    /// wireless, otherwise the first.
    ///
    /// Reading only the first meant that with two adapters, connecting and
    /// forgetting acted on one while the cursor sat on the other.
    fn selected_wifi_interface(&self) -> Option<&Interface> {
        self.interfaces
            .selected()
            .filter(|i| i.itype == "wlan")
            .or_else(|| self.interfaces.items().iter().find(|i| i.itype == "wlan"))
    }

    /// Ask before dropping stored credentials for the selected network.
    fn ask_forget_network(&mut self) {
        let Some(backend) = self.backend else { return };
        let Some(iface) = self.selected_wifi_interface().map(|i| i.name.clone()) else {
            self.status = " No Wi-Fi interface".to_string();
            return;
        };
        let Some(ssid) = self.networks.selected().map(|n| n.ssid.clone()) else {
            return;
        };

        if backends::has_stored_credentials(backend, &iface, &ssid) {
            self.confirm = Some(ConfirmPopup::new(format!("Forget {ssid}?"), ssid));
        } else {
            self.status = format!(" No stored credentials for {ssid}");
        }
    }

    /// Drop stored credentials for a specific network.
    ///
    /// Takes the SSID rather than reading the selection, so a scan landing
    /// between the prompt and the answer cannot redirect it.
    fn forget_network(&mut self, ssid: &str) {
        let Some(backend) = self.backend else { return };
        let Some(iface) = self.selected_wifi_interface().map(|i| i.name.clone()) else {
            return;
        };

        match backends::forget_network(backend, &iface, ssid) {
            Ok(()) => {
                self.status = format!(" Forgot {ssid}");
                self.refresh();
            }
            Err(e) => self.status = format!(" Failed to forget {ssid}: {e}"),
        }
    }

    /// Spawn a background connect; the result lands in `tick` via the worker.
    fn spawn_connect(&mut self, ssid: String, password: Option<String>) {
        if self.worker.busy() {
            self.status = " Connection already in progress".to_string();
            return;
        }
        let Some(backend) = self.backend else { return };
        let Some(iface) = self.selected_wifi_interface() else {
            return;
        };
        let iface_name = iface.name.clone();

        self.status = format!(" Connecting to {ssid}...");
        self.worker.spawn(move || {
            backends::connect_wifi(backend, &iface_name, &ssid, password.as_deref())
                .map_err(|e| e.to_string())
        });
    }

    fn connect_to_network(&mut self) {
        if self.worker.busy() {
            self.status = " Connection already in progress".to_string();
            return;
        }
        let Some(network) = self.networks.selected() else {
            return;
        };
        let ssid = network.ssid.clone();
        let secured = network.secured;

        let Some(iface) = self.selected_wifi_interface() else {
            return;
        };
        let iface_name = iface.name.clone();
        let Some(backend) = self.backend else { return };

        if secured && !backends::has_stored_credentials(backend, &iface_name, &ssid) {
            // Secured network without stored credentials — prompt for password
            self.pending_ssid = ssid;
            self.input.clear();
            self.mode = UiMode::PasswordInput;
            return;
        }

        // Open network or has stored credentials — connect directly
        self.spawn_connect(ssid, None);
    }

    /// Drain finished background jobs into the status bar.
    fn poll_worker(&mut self) {
        for msg in self.worker.poll() {
            match msg {
                Ok(m) => {
                    // Refresh lists so the connected marker / credentials
                    // state is re-checked immediately.
                    self.refresh();
                    self.fetch_wifi_networks();
                    self.status = format!(" {m}");
                }
                Err(e) => self.status = format!(" Error: {e}"),
            }
        }
    }

    /// Cache sudo credentials, then start the pending Wi-Fi scan.
    fn authenticate_and_scan(&mut self, pass: &str) {
        let result = network::run_with_sudo("true", &[], Some(pass));
        self.invalidate_sudo_probe();
        match result {
            Ok(_) => {
                self.status = " Authenticated".to_string();
                self.trigger_wifi_scan();
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    fn handle_input_popup_action(&mut self, action: Action) {
        match self.input.apply(action) {
            InputEvent::Submitted => self.submit_input(),
            InputEvent::Cancelled => self.cancel_input(),
            InputEvent::Edited | InputEvent::Ignored => {}
        }
    }

    fn submit_input(&mut self) {
        // Guard before consuming the field so a busy worker can't eat the
        // typed password; the popup stays open for a retry.
        if matches!(self.mode, UiMode::PasswordInput) && self.worker.busy() {
            self.status = " Connection already in progress".to_string();
            return;
        }
        let pass = self.input.take();
        match std::mem::take(&mut self.mode) {
            UiMode::PasswordInput => {
                let ssid = std::mem::take(&mut self.pending_ssid);
                self.spawn_connect(ssid, Some(pass));
            }
            UiMode::SudoPassword { iface, bring_up } => {
                self.apply_interface_toggle(&iface, bring_up, Some(&pass));
            }
            UiMode::SudoForScan => self.authenticate_and_scan(&pass),
            other => self.mode = other,
        }
    }

    fn cancel_input(&mut self) {
        self.input.clear();
        match std::mem::take(&mut self.mode) {
            UiMode::PasswordInput => {
                self.pending_ssid.clear();
                self.status = " Cancelled".to_string();
            }
            UiMode::SudoPassword { .. } => self.status = " Cancelled".to_string(),
            UiMode::SudoForScan => self.tabs.previous(), // Go back to interfaces tab
            other => self.mode = other,
        }
    }

    fn start_search(&mut self, direction: SearchDirection) {
        match self.current_tab() {
            0 => self.interfaces.start_search(direction),
            1 => self.networks.start_search(direction),
            _ => {}
        }
        self.mode = UiMode::Search;
    }

    fn search_push(&mut self, c: char) {
        match self.current_tab() {
            0 => self.interfaces.search_push(c),
            1 => self.networks.search_push(c),
            _ => {}
        }
    }

    fn search_pop(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.search_pop(),
            1 => self.networks.search_pop(),
            _ => {}
        }
    }

    fn focused_search_query(&self) -> &str {
        match self.current_tab() {
            0 => self.interfaces.search_query(),
            1 => self.networks.search_query(),
            _ => "",
        }
    }

    fn focused_match_info(&self) -> Option<(usize, usize)> {
        match self.current_tab() {
            0 => self.interfaces.match_info(),
            1 => self.networks.match_info(),
            _ => None,
        }
    }

    fn clear_search(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.clear_search(),
            1 => self.networks.clear_search(),
            _ => {}
        }
        self.mode = UiMode::Normal;
    }

    fn next_match(&mut self) {
        match self.current_tab() {
            0 => {
                self.interfaces.next_match();
            }
            1 => {
                self.networks.next_match();
            }
            _ => {}
        }
    }

    fn prev_match(&mut self) {
        match self.current_tab() {
            0 => {
                self.interfaces.prev_match();
            }
            1 => {
                self.networks.prev_match();
            }
            _ => {}
        }
    }

    fn half_page_down(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.half_page_down(),
            1 => self.networks.half_page_down(),
            _ => {}
        }
    }

    fn half_page_up(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.half_page_up(),
            1 => self.networks.half_page_up(),
            _ => {}
        }
    }

    fn full_page_down(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.page_down(),
            1 => self.networks.page_down(),
            _ => {}
        }
    }

    fn full_page_up(&mut self) {
        match self.current_tab() {
            0 => self.interfaces.page_up(),
            1 => self.networks.page_up(),
            _ => {}
        }
    }

    fn render_status_bar(&self, frame: &mut Frame, area: ratatui::layout::Rect, sudo_cached: bool) {
        let sudo_indicator = if !needs_sudo() {
            Span::styled(" [ROOT]", self.theme.success())
        } else if sudo_cached {
            Span::styled(" [SUDO]", self.theme.highlight())
        } else {
            Span::styled(" [USER]", self.theme.muted())
        };

        let scan_indicator = if self.wifi.scanning {
            Span::styled(" [SCAN]", self.theme.highlight())
        } else {
            Span::raw("")
        };

        let connect_indicator = if self.worker.busy() {
            Span::styled(" [CONNECTING]", self.theme.highlight())
        } else {
            Span::raw("")
        };

        let touch_indicator = if self.sudo_worker.busy() {
            Span::styled(" [TOUCH KEY]", self.theme.warning())
        } else {
            Span::raw("")
        };

        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        let status_style = StatusLevel::from_text(&self.status).style(&self.theme);
        let status = Paragraph::new(Line::from(vec![
            sudo_indicator,
            scan_indicator,
            connect_indicator,
            touch_indicator,
            Span::styled(self.status.clone(), status_style),
        ]))
        .block(status_block);
        frame.render_widget(status, area);
    }

    fn search_popup_title(&self) -> &'static str {
        if self.current_tab() == 0 {
            " Search Interfaces "
        } else {
            " Search Networks "
        }
    }

    fn render_input_popup(&self, frame: &mut Frame) {
        let (title, hint) = match &self.mode {
            UiMode::PasswordInput => (
                format!(" Password for {} ", self.pending_ssid),
                "[Enter] Connect  [Ctrl+V] Paste  [Esc] Cancel",
            ),
            UiMode::SudoPassword { iface, bring_up } => {
                let action = if *bring_up { "up" } else { "down" };
                (
                    format!(" Sudo: {action} {iface} "),
                    "[Enter] Authenticate  [Ctrl+V] Paste  [Esc] Cancel",
                )
            }
            UiMode::SudoForScan => (
                " Sudo: Wi-Fi scan ".to_string(),
                "[Enter] Authenticate  [Ctrl+V] Paste  [Esc] Cancel",
            ),
            _ => return,
        };
        self.input.render_popup(frame, &title, hint, &self.theme);
    }

    fn yank_selected(&mut self) {
        let text = match self.current_tab() {
            0 => self.interfaces.selected().map(|i| i.name.clone()),
            1 => self.networks.selected().map(|n| n.ssid.clone()),
            _ => None,
        };

        if let Some(text) = text {
            if yank(&text) {
                self.status = format!(" Yanked: {text}");
            } else {
                self.status = " Yank failed".to_string();
            }
        } else {
            self.status = " Nothing to yank".to_string();
        }
    }

    fn handle_search_action(&mut self, action: Action) {
        match action {
            Action::Back => {
                if self.focused_search_query().is_empty() {
                    self.clear_search();
                } else {
                    self.search_pop();
                }
            }
            Action::Quit | Action::Cancel => self.clear_search(),
            Action::Select => {
                self.mode = UiMode::Normal;
                if let Some((cur, total)) = self.focused_match_info() {
                    self.status = format!(" Match {cur}/{total}");
                }
            }
            Action::Char(c) => self.search_push(c),
            _ => {}
        }
    }

    /// Returns `false` when the app should quit.
    fn handle_normal_action(&mut self, action: Action) -> bool {
        let prev_tab = self.current_tab();

        match action {
            Action::Quit => return false,
            Action::Help => self.mode = UiMode::Help,
            Action::Refresh => {
                self.refresh();
                if self.current_tab() == 1 {
                    self.trigger_wifi_scan();
                }
            }
            Action::Down => match self.current_tab() {
                0 => self.interfaces.next(),
                1 => self.networks.next(),
                _ => {}
            },
            Action::Up => match self.current_tab() {
                0 => self.interfaces.previous(),
                1 => self.networks.previous(),
                _ => {}
            },
            Action::Left | Action::PrevTab => self.tabs.previous(),
            Action::Right | Action::NextTab => self.tabs.next(),
            Action::Top => match self.current_tab() {
                0 => self.interfaces.first(),
                1 => self.networks.first(),
                _ => {}
            },
            Action::Bottom => match self.current_tab() {
                0 => self.interfaces.last(),
                1 => self.networks.last(),
                _ => {}
            },
            Action::Select => match self.current_tab() {
                0 => self.toggle_selected_interface(),
                1 => self.connect_to_network(),
                _ => {}
            },
            // Forgetting is how a wrong saved password gets corrected, and
            // it cannot be undone, so it asks first.
            Action::Delete if self.current_tab() == 1 => self.ask_forget_network(),
            Action::PageUp => self.half_page_up(),
            Action::PageDown => self.half_page_down(),
            Action::FullPageUp => self.full_page_up(),
            Action::FullPageDown => self.full_page_down(),
            Action::Search => self.start_search(SearchDirection::Forward),
            Action::SearchNext => self.next_match(),
            Action::SearchPrev => self.prev_match(),
            Action::Yank => self.yank_selected(),
            Action::JumpTo => {
                self.mode = UiMode::Jump { forward: true };
                self.status = " Jump to: ".to_string();
            }
            Action::JumpBack => {
                self.mode = UiMode::Jump { forward: false };
                self.status = " Jump back to: ".to_string();
            }
            _ => {}
        }

        // Entering WiFi tab
        if self.current_tab() == 1 && prev_tab != 1 && self.has_wifi_enabled() && !self.wifi.scanned
        {
            if needs_sudo() && !self.sudo_cached() {
                if network::sudo_uses_u2f() {
                    self.start_sudo_touch(PendingSudo::Scan);
                } else {
                    self.input.clear();
                    self.mode = UiMode::SudoForScan;
                }
            } else {
                self.trigger_wifi_scan();
            }
        }

        true
    }
}

impl App for NetTui {
    fn title(&self) -> &'static str {
        "net-tui"
    }

    fn theme(&self) -> &Theme {
        &self.theme
    }

    fn input_mode(&self) -> bool {
        // A confirmation reads plain characters: in normal mode `y` parses as
        // Yank and `n` as SearchNext, so the prompt would never see an answer.
        self.confirm.is_some()
            || matches!(
                self.mode,
                UiMode::PasswordInput
                    | UiMode::Search
                    | UiMode::Jump { .. }
                    | UiMode::SudoPassword { .. }
                    | UiMode::SudoForScan
            )
    }

    fn tick(&mut self) -> AppResult<()> {
        self.poll_worker();
        self.poll_sudo_worker();

        // Handle pending refresh (tick-based delay for interface toggle)
        if self.pending_refresh.ticks_remaining > 0 {
            self.pending_refresh.ticks_remaining -= 1;
            if self.pending_refresh.ticks_remaining == 0 {
                self.refresh();
            }
        }

        // Apply finished interface listings, keeping the previous list on error
        for result in self.iface_worker.poll() {
            match result {
                Ok(items) => self.interfaces.set_items(items),
                Err(e) => self.status = format!(" Error: {e}"),
            }
        }

        // Periodic interface refresh when on interfaces tab (~3s at 100ms tick)
        if self.current_tab() == 0 && self.mode == UiMode::Normal && self.confirm.is_none() {
            self.iface_tick += 1;
            if self.iface_tick >= 30 {
                self.iface_tick = 0;
                self.start_interface_poll();
            }
        }

        // Two-phase non-blocking WiFi scan. Phase 2 advances regardless of
        // the current tab/UI mode so a triggered scan always completes and
        // [SCAN] can't wedge; only the auto-(re)trigger stays scoped to the
        // Wi-Fi tab in Normal mode (it would otherwise race the sudo popup).
        if self.wifi.available && self.has_wifi_enabled() {
            self.scan_tick += 1;

            if self.wifi.scan_triggered {
                // Phase 2: fetch results after backend-specific delay
                let delay = self.backend.map_or(5, backends::scan_delay_ticks);
                if self.scan_tick >= delay {
                    self.fetch_wifi_networks();
                }
            } else if self.current_tab() == 1
                && self.mode == UiMode::Normal
                && (!self.wifi.scanned || self.scan_tick >= 100)
            {
                // Phase 1: trigger scan
                self.trigger_wifi_scan();
            }
        }
        Ok(())
    }

    fn handle_action(&mut self, action: Action) -> AppResult<bool> {
        // Jump mode - waiting for character
        if let UiMode::Jump { forward } = self.mode {
            match action {
                Action::Char(c) => {
                    let found = match self.current_tab() {
                        0 => self.interfaces.jump_to_char(c, forward),
                        1 => self.networks.jump_to_char(c, forward),
                        _ => false,
                    };
                    self.status = if found {
                        format!(" Jumped to '{c}'")
                    } else {
                        format!(" No match for '{c}'")
                    };
                }
                _ => {
                    self.status = " Jump cancelled".to_string();
                }
            }
            self.mode = UiMode::Normal;
            return Ok(true);
        }

        if let Some(confirm) = &self.confirm {
            match confirm.apply(action) {
                ConfirmEvent::Accepted => {
                    let ssid = confirm.target().clone();
                    self.confirm = None;
                    self.forget_network(&ssid);
                }
                ConfirmEvent::Rejected => {
                    self.confirm = None;
                    self.status = " Cancelled".to_string();
                }
                ConfirmEvent::Pending => {}
            }
            return Ok(true);
        }

        match &self.mode {
            UiMode::Search => {
                self.handle_search_action(action);
                Ok(true)
            }
            UiMode::PasswordInput | UiMode::SudoPassword { .. } | UiMode::SudoForScan => {
                // Ctrl+C quits the app even from a popup; Esc merely cancels
                if action == Action::Quit {
                    return Ok(false);
                }
                self.handle_input_popup_action(action);
                Ok(true)
            }
            UiMode::Help => {
                if matches!(action, Action::Help | Action::Back | Action::Quit) {
                    self.mode = UiMode::Normal;
                }
                Ok(true)
            }
            UiMode::Normal => Ok(self.handle_normal_action(action)),
            UiMode::Jump { .. } => unreachable!("Jump mode handled before match"),
        }
    }

    fn render(&mut self, frame: &mut Frame) {
        let sudo_cached = self.sudo_cached();

        let main_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Tabs
                Constraint::Min(5),    // Content
                Constraint::Length(3), // Status box
                Constraint::Length(1), // Key hints
            ])
            .split(frame.area());

        // Tabs
        self.tabs.render(frame, main_chunks[0], &self.theme);

        // Content based on tab
        match self.current_tab() {
            0 => {
                self.interfaces
                    .render(frame, main_chunks[1], "", &self.theme, true);
            }
            1 => {
                if !self.wifi.available {
                    let block = Block::default()
                        .borders(Borders::ALL)
                        .border_type(Theme::BORDER_TYPE)
                        .border_style(self.theme.border());
                    let msg =
                        Paragraph::new(" No WiFi backend found (install iwctl, wpa_cli, or nmcli)")
                            .block(block);
                    frame.render_widget(msg, main_chunks[1]);
                } else if !self.has_wifi_enabled() {
                    let block = Block::default()
                        .borders(Borders::ALL)
                        .border_type(Theme::BORDER_TYPE)
                        .border_style(self.theme.border());
                    let msg =
                        Paragraph::new(" Wi-Fi interface is down - enable it in Interfaces tab")
                            .block(block);
                    frame.render_widget(msg, main_chunks[1]);
                } else {
                    self.networks
                        .render(frame, main_chunks[1], "", &self.theme, true);
                }
            }
            _ => {}
        }

        self.render_status_bar(frame, main_chunks[2], sudo_cached);

        // Naming the tab Tab leads to beats repeating the word "tab".
        let hints: &[(&str, &str)] = if self.current_tab() == 0 {
            &[
                ("Enter", "toggle"),
                ("r", "refresh"),
                ("Tab", "Wi-Fi"),
                ("?", "help"),
            ]
        } else {
            &[
                ("Enter", "connect"),
                ("d", "forget"),
                ("r", "scan"),
                ("Tab", "Interfaces"),
                ("?", "help"),
            ]
        };
        Footer::render(frame, main_chunks[3], hints, &self.theme);

        if let Some(confirm) = &self.confirm {
            confirm.render(frame, &self.theme);
        }

        if self.mode == UiMode::Help {
            let bindings = [
                ("j/k", "Navigate"),
                ("h/l/Tab", "Switch tab"),
                ("g/G", "Top/Bottom"),
                ("C-u/C-d", "Half page"),
                ("C-b/C-f", "Full page"),
                ("/", "Search"),
                ("n/N", "Next/Prev match"),
                ("y", "Yank (copy)"),
                ("f/F", "Jump to char"),
                ("Enter", "Toggle/Connect"),
                ("d", "Forget network"),
                ("r", "Refresh"),
                ("Tab/S-Tab", "Next/Prev tab"),
                ("C-l", "Redraw"),
                ("q", "Quit"),
            ];
            HelpPopup::render(frame, &bindings, &self.theme);
        }

        if self.mode == UiMode::Search {
            SearchPopup::render(
                frame,
                self.search_popup_title(),
                self.focused_search_query(),
                self.focused_match_info(),
                &self.theme,
            );
        }

        self.render_input_popup(frame);
    }
}

fn main() -> AppResult<()> {
    if !tuigreat::debug::handle_common_flags(
        "nettui",
        env!("CARGO_PKG_VERSION"),
        "Network manager (iwd, wpa_supplicant or NetworkManager)\n\nUSAGE:\n    nettui\n\nBackends are detected at runtime: iwctl, wpa_cli, else nmcli.\n\nOPTIONS:\n    -h, --help       Print this help message\n    -V, --version    Print the version\n    --debug          Log what the run is doing to /tmp/nettui-debug.log\n    --debug=FILE     Log to FILE instead",
    ) {
        return Ok(());
    }

    let app = NetTui::new()?;
    tuigreat::app::run(app)
}
