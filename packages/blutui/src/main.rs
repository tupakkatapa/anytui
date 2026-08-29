mod bluetooth;

use std::time::{Duration, Instant};

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use tuigreat::{
    Action, App, AppResult, StatusLevel, Theme, Worker,
    widgets::{
        ConfirmEvent, ConfirmPopup, Footer, HelpPopup, SearchDirection, SearchPopup,
        SelectableList, Tabs, centered_rect,
    },
    yank,
};

use bluetooth::{
    Device, PairEvent, cancel_pairing, cleanup, confirm_passkey, connect_device, disconnect_device,
    get_available_devices, get_controller_info, get_paired_devices, poll_pairing, remove_device,
    restart_discovery, scan, set_power, start_pairing,
};

/// Give up on a pairing attempt after this long without a terminal event.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum UiMode {
    #[default]
    Normal,
    Help,
    Search,
    Jump {
        forward: bool,
    },
    PinConfirm,
}

/// Paired and discovered device lists.
///
/// Read on a worker thread: each list costs a `bluetoothctl` subprocess, and
/// polling them from the render loop stalled input every second.
struct DeviceLists {
    paired: Vec<Device>,
    available: Option<Vec<Device>>,
}

struct BtTui {
    theme: Theme,
    tabs: Tabs,
    paired: SelectableList<Device>,
    available: SelectableList<Device>,
    mode: UiMode,
    status: String,
    controller_powered: bool,
    scanning: bool,
    tick_count: u32,
    discovery_tick: u32,
    paired_tick: u32,
    // Pairing state
    pairing_in_progress: bool,
    pairing_device: String,
    pairing_started: Option<Instant>,
    // PIN value for confirmation
    pin_value: String,
    // Background connect (bluetoothctl connect can take ~10s)
    connect_worker: Worker<Result<String, String>>,
    // Background device listing
    list_worker: Worker<DeviceLists>,
    // Confirmation for unpairing
    confirm: Option<ConfirmPopup<String>>,
}

impl BtTui {
    fn new() -> AppResult<Self> {
        let (powered, _) = get_controller_info()?;
        let paired = get_paired_devices().unwrap_or_default();
        let available = get_available_devices().unwrap_or_default();

        // Auto-start scanning if bluetooth is powered on
        let scanning = if powered {
            scan(true);
            true
        } else {
            false
        };

        let tabs = Tabs::new(vec!["Available".to_string(), "Paired".to_string()])
            .with_app_title(concat!("Bluetooth Manager v", env!("CARGO_PKG_VERSION")));

        Ok(Self {
            theme: Theme::default(),
            tabs,
            paired: SelectableList::new(paired, |d| {
                let connected = if d.connected { "*" } else { " " };
                let icon = device_icon(&d.icon);
                format!("{} {} {}", connected, icon, d.name)
            })
            .with_empty_text("No paired devices")
            .with_key_fn(|d| d.address.clone()),
            available: SelectableList::new(available, |d| {
                let icon = device_icon(&d.icon);
                format!("  {} {}", icon, d.name)
            })
            .with_empty_text("No devices — s to scan")
            .with_key_fn(|d| d.address.clone()),
            mode: UiMode::default(),
            status: if scanning {
                " Scanning...".to_string()
            } else if powered {
                " Bluetooth ON".to_string()
            } else {
                " Bluetooth OFF".to_string()
            },
            controller_powered: powered,
            scanning,
            tick_count: 0,
            discovery_tick: 0,
            paired_tick: 0,
            pairing_in_progress: false,
            pairing_device: String::new(),
            pairing_started: None,
            pin_value: String::new(),
            connect_worker: Worker::new(),
            list_worker: Worker::new(),
            confirm: None,
        })
    }

    fn current_tab(&self) -> usize {
        self.tabs.selected()
    }

    fn refresh(&mut self) {
        let (powered, _) = match get_controller_info() {
            Ok(info) => info,
            Err(e) => {
                self.status = format!(" Error: {e}");
                return;
            }
        };
        self.controller_powered = powered;

        let paired = get_paired_devices().unwrap_or_default();
        let available = get_available_devices().unwrap_or_default();

        self.paired.set_items(paired);
        self.available.set_items(available);

        self.status = if powered {
            " Bluetooth ON".to_string()
        } else {
            " Bluetooth OFF".to_string()
        };
    }

    /// Keys worth showing for the tab in view.
    fn footer_hints(&self) -> &'static [(&'static str, &'static str)] {
        // Naming the tab Tab leads to beats repeating the word "tab".
        if self.current_tab() == 0 {
            &[
                ("Enter", "pair"),
                ("s", "scan"),
                ("P", "power"),
                ("Tab", "Paired"),
                ("?", "help"),
            ]
        } else {
            &[
                ("Enter", "connect"),
                ("d", "remove"),
                ("P", "power"),
                ("Tab", "Available"),
                ("?", "help"),
            ]
        }
    }

    /// Start a background device listing, unless one is already running.
    fn start_device_poll(&mut self, include_available: bool) {
        if self.list_worker.busy() {
            return;
        }
        self.list_worker.spawn(move || DeviceLists {
            paired: get_paired_devices().unwrap_or_default(),
            available: include_available.then(|| get_available_devices().unwrap_or_default()),
        });
    }

    /// Apply a finished device listing.
    fn apply_device_lists(&mut self, lists: DeviceLists) {
        self.paired.set_items(lists.paired);
        if let Some(available) = lists.available {
            let count = available.len();
            self.available.set_items(available);
            if self.scanning && !self.pairing_in_progress && !self.connect_worker.busy() {
                self.status = format!(" Scanning... ({count} found)");
            }
        }
    }

    fn toggle_power(&mut self) {
        let turning_on = !self.controller_powered;
        // Stop the scanner before cutting power so no child is left behind
        if !turning_on && self.scanning {
            self.scanning = false;
            scan(false);
        }
        if let Err(e) = set_power(turning_on) {
            self.status = format!(" Error: {e}");
            return;
        }
        self.refresh();
        // Start scanning when turning on
        if turning_on && self.controller_powered {
            self.start_scan();
        }
    }

    fn start_scan(&mut self) {
        self.scanning = true;
        self.status = " Scanning...".to_string();
        scan(true);
    }

    fn stop_scan(&mut self) {
        self.scanning = false;
        scan(false);
        self.refresh();
    }

    fn connect_selected(&mut self) {
        if !self.controller_powered {
            self.status = " Bluetooth is off".to_string();
            return;
        }
        match self.current_tab() {
            0 => self.pair_selected(),
            1 => self.toggle_connection_selected(),
            _ => {}
        }
    }

    /// Available tab: start pairing with the selected device.
    fn pair_selected(&mut self) {
        if self.pairing_in_progress {
            self.status = " Pairing already in progress".to_string();
            return;
        }
        let Some((addr, name)) = self
            .available
            .selected()
            .map(|d| (d.address.clone(), d.name.clone()))
        else {
            return;
        };
        match start_pairing(&addr) {
            Ok(()) => {
                self.pairing_device.clone_from(&name);
                self.pairing_in_progress = true;
                self.pairing_started = Some(Instant::now());
                self.status = format!(" Pairing with {name}...");
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    /// Paired tab: connect (in the background) or disconnect.
    fn toggle_connection_selected(&mut self) {
        let Some((addr, name, connected)) = self
            .paired
            .selected()
            .map(|d| (d.address.clone(), d.name.clone(), d.connected))
        else {
            return;
        };
        if connected {
            match disconnect_device(&addr) {
                Ok(()) => {
                    self.refresh();
                    self.status = format!(" Disconnected from {name}");
                }
                Err(e) => self.status = format!(" Failed to disconnect: {e}"),
            }
        } else {
            if self.connect_worker.busy() {
                self.status = " Connection already in progress".to_string();
                return;
            }
            self.status = format!(" Connecting to {name}...");
            self.connect_worker
                .spawn(move || connect_device(&addr).map(|()| format!("Connected to {name}")));
        }
    }

    fn confirm_pin(&mut self) {
        confirm_passkey(true);
        self.mode = UiMode::Normal;
        self.pin_value.clear();
        // Pairing stays in progress; the truthful result (success/failure/
        // timeout) arrives via poll_pairing() in tick.
        self.status = format!(" Pairing with {}...", self.pairing_device);
    }

    fn reject_pin(&mut self) {
        confirm_passkey(false);
        self.finish_pairing(" Pairing cancelled".to_string());
    }

    /// Reset all pairing state and show the final status.
    fn finish_pairing(&mut self, status: String) {
        self.pairing_in_progress = false;
        self.pairing_started = None;
        self.pairing_device.clear();
        self.pin_value.clear();
        if self.mode == UiMode::PinConfirm {
            self.mode = UiMode::Normal;
        }
        self.status = status;
    }

    /// Remove a specific paired device.
    ///
    /// Takes the address rather than reading the selection, so a background
    /// refresh between the prompt and the answer cannot redirect it.
    fn remove_device_by_address(&mut self, addr: &str) {
        if !self.controller_powered {
            self.status = " Bluetooth is off".to_string();
            return;
        }
        let name = self
            .paired
            .items()
            .iter()
            .find(|d| d.address == addr)
            .map_or_else(|| addr.to_string(), |d| d.name.clone());

        match remove_device(addr) {
            Ok(()) => {
                self.refresh();
                self.status = format!(" Removed {name}");
            }
            Err(e) => self.status = format!(" Failed to remove: {e}"),
        }
    }

    fn focused_list(&mut self) -> &mut SelectableList<Device> {
        if self.current_tab() == 0 {
            &mut self.available
        } else {
            &mut self.paired
        }
    }

    fn start_search(&mut self, direction: SearchDirection) {
        self.focused_list().start_search(direction);
        self.mode = UiMode::Search;
    }

    fn search_push(&mut self, c: char) {
        self.focused_list().search_push(c);
    }

    fn search_pop(&mut self) {
        self.focused_list().search_pop();
    }

    fn focused_search_query(&self) -> &str {
        if self.current_tab() == 0 {
            self.available.search_query()
        } else {
            self.paired.search_query()
        }
    }

    fn focused_match_info(&self) -> Option<(usize, usize)> {
        if self.current_tab() == 0 {
            self.available.match_info()
        } else {
            self.paired.match_info()
        }
    }

    fn clear_search(&mut self) {
        self.focused_list().clear_search();
        self.mode = UiMode::Normal;
    }

    fn next_match(&mut self) {
        self.focused_list().next_match();
    }

    fn prev_match(&mut self) {
        self.focused_list().prev_match();
    }

    fn half_page_down(&mut self) {
        self.focused_list().half_page_down();
    }

    fn half_page_up(&mut self) {
        self.focused_list().half_page_up();
    }

    fn full_page_down(&mut self) {
        self.focused_list().page_down();
    }

    fn full_page_up(&mut self) {
        self.focused_list().page_up();
    }

    fn search_popup_title(&self) -> &'static str {
        if self.current_tab() == 0 {
            " Search Available "
        } else {
            " Search Paired "
        }
    }

    /// Drain finished background connects into the status bar.
    fn poll_connect_worker(&mut self) {
        for result in self.connect_worker.poll() {
            match result {
                Ok(msg) => {
                    self.refresh();
                    self.status = format!(" {msg}");
                }
                Err(e) => self.status = format!(" Failed to connect: {e}"),
            }
        }
    }

    /// Advance the pairing state machine: timeout, passkey prompt, result.
    fn poll_pairing_state(&mut self) {
        if !self.pairing_in_progress {
            return;
        }
        if self
            .pairing_started
            .is_some_and(|t| t.elapsed() > PAIRING_TIMEOUT)
        {
            cancel_pairing();
            self.finish_pairing(" Pairing timed out".to_string());
            return;
        }
        match poll_pairing() {
            PairEvent::PasskeyRequest(pin) if self.mode != UiMode::PinConfirm => {
                self.pin_value = pin;
                self.mode = UiMode::PinConfirm;
                self.status = format!(" Confirm PIN for {}", self.pairing_device);
            }
            PairEvent::Success => {
                let device = self.pairing_device.clone();
                self.refresh();
                self.finish_pairing(format!(" Paired with {device}"));
            }
            PairEvent::Failed(msg) => self.finish_pairing(format!(" Pairing failed: {msg}")),
            PairEvent::PasskeyRequest(_) | PairEvent::None => {}
        }
    }

    fn render_pin_popup(&self, frame: &mut Frame) {
        let area = centered_rect(40, 7, frame.area());
        frame.render_widget(Clear, area);

        let block = Block::default()
            .title(format!(" Pair with {} ", self.pairing_device))
            .title_style(self.theme.title())
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border_focused());

        let content = vec![
            Line::from(""),
            Line::from(vec![
                Span::raw("  PIN: "),
                Span::styled(&self.pin_value, self.theme.highlight()),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "  [Enter] Accept  [Esc] Reject",
                self.theme.muted(),
            )),
        ];

        let popup = Paragraph::new(content).block(block);
        frame.render_widget(popup, area);
    }

    fn yank_selected(&mut self) {
        let text = if self.current_tab() == 0 {
            self.available.selected().map(|d| d.name.clone())
        } else {
            self.paired.selected().map(|d| d.name.clone())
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

    fn handle_jump(&mut self, action: Action, forward: bool) {
        if let Action::Char(c) = action {
            let found = self.focused_list().jump_to_char(c, forward);
            self.status = if found {
                format!(" Jumped to '{c}'")
            } else {
                format!(" No match for '{c}'")
            };
        } else {
            self.status = " Jump cancelled".to_string();
        }
        self.mode = UiMode::Normal;
    }

    fn handle_search(&mut self, action: Action) {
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

    fn handle_pin_confirm(&mut self, action: Action) {
        match action {
            Action::Select => self.confirm_pin(),
            Action::Quit | Action::Back | Action::Cancel => self.reject_pin(),
            _ => {}
        }
    }

    /// Normal-mode dispatch; returns `false` to quit.
    fn handle_normal(&mut self, action: Action) -> bool {
        match action {
            Action::Quit => {
                self.scanning = false;
                cleanup();
                return false;
            }
            Action::Help => self.mode = UiMode::Help,
            // `r` refreshes in every other tool, so it refreshes here too;
            // starting and stopping discovery moved to `s`.
            Action::Refresh => self.refresh(),
            Action::Char('s') => {
                if self.scanning {
                    self.stop_scan();
                } else {
                    self.start_scan();
                }
            }
            Action::Down => self.focused_list().next(),
            Action::Up => self.focused_list().previous(),
            Action::Left | Action::PrevTab => self.tabs.previous(),
            Action::Right | Action::NextTab => self.tabs.next(),
            Action::Top => self.focused_list().first(),
            Action::Bottom => self.focused_list().last(),
            Action::Select => self.connect_selected(),
            Action::Char('P') => self.toggle_power(),
            // Unpairing cannot be undone, and `d` sits beside the Ctrl+d used
            // for paging, so ask first.
            Action::Delete if self.current_tab() == 1 => {
                if let Some(device) = self.paired.selected() {
                    let (name, addr) = (device.name.clone(), device.address.clone());
                    self.confirm = Some(ConfirmPopup::new(format!("Remove {name}?"), addr));
                }
            }
            // Esc while pairing cancels the attempt
            Action::Back if self.pairing_in_progress => {
                cancel_pairing();
                self.finish_pairing(" Pairing cancelled".to_string());
            }
            // Page navigation
            Action::PageUp => self.half_page_up(),
            Action::PageDown => self.half_page_down(),
            Action::FullPageUp => self.full_page_up(),
            Action::FullPageDown => self.full_page_down(),
            // Search
            Action::Search => self.start_search(SearchDirection::Forward),
            Action::SearchNext => self.next_match(),
            Action::SearchPrev => self.prev_match(),
            // Yank
            Action::Yank => self.yank_selected(),
            // Jump to char (vim-style f/F)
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
        true
    }
}

fn device_icon(icon: &str) -> &str {
    match icon {
        "audio-headphones" | "audio-headset" => "[H]",
        "audio-speakers" => "[S]",
        "input-keyboard" => "[K]",
        "input-mouse" => "[M]",
        "input-gaming" => "[G]",
        "phone" => "[P]",
        "computer" => "[C]",
        _ => "[?]",
    }
}

impl App for BtTui {
    fn title(&self) -> &'static str {
        "bt-tui"
    }

    fn theme(&self) -> &Theme {
        &self.theme
    }

    fn input_mode(&self) -> bool {
        // A confirmation reads plain characters: in normal mode `y` parses as
        // Yank and `n` as SearchNext, so the prompt would never see an answer.
        matches!(self.mode, UiMode::Search | UiMode::Jump { .. }) || self.confirm.is_some()
    }

    fn tick(&mut self) -> AppResult<()> {
        // Background connect results and pairing progress are polled in
        // every mode so popups can't stall them.
        self.poll_connect_worker();
        self.poll_pairing_state();

        // Device listings always land, even behind a popup, so the lists are
        // current the moment it closes.
        for lists in self.list_worker.poll() {
            self.apply_device_lists(lists);
        }

        // Don't move the lists under an open popup or an active search
        if self.mode != UiMode::Normal || self.confirm.is_some() {
            return Ok(());
        }

        // Periodic device listing: ~1s while scanning, ~2s otherwise
        if self.controller_powered {
            self.paired_tick += 1;
            self.tick_count += 1;

            if self.scanning && self.tick_count >= 10 {
                self.tick_count = 0;
                self.paired_tick = 0;
                self.start_device_poll(true);
            } else if !self.scanning && self.paired_tick >= 20 {
                self.paired_tick = 0;
                self.start_device_poll(false);
            }
        }

        if self.scanning {
            self.discovery_tick += 1;
            // Restart discovery every ~15 seconds to keep it active
            // (BlueZ stops discovery after timeout)
            if self.discovery_tick >= 150 {
                self.discovery_tick = 0;
                restart_discovery();
            }
        }
        Ok(())
    }

    fn handle_action(&mut self, action: Action) -> AppResult<bool> {
        // Jump mode - waiting for character
        if let UiMode::Jump { forward } = self.mode {
            self.handle_jump(action, forward);
            return Ok(true);
        }

        // Search mode
        if self.mode == UiMode::Search {
            self.handle_search(action);
            return Ok(true);
        }

        // PIN confirmation mode
        if self.mode == UiMode::PinConfirm {
            self.handle_pin_confirm(action);
            return Ok(true);
        }

        if self.mode == UiMode::Help {
            if matches!(
                action,
                Action::Help | Action::Back | Action::Quit | Action::Cancel
            ) {
                self.mode = UiMode::Normal;
            }
            return Ok(true);
        }

        if let Some(confirm) = &self.confirm {
            match confirm.apply(action) {
                ConfirmEvent::Accepted => {
                    let addr = confirm.target().clone();
                    self.confirm = None;
                    self.remove_device_by_address(&addr);
                }
                ConfirmEvent::Rejected => {
                    self.confirm = None;
                    self.status = " Cancelled".to_string();
                }
                ConfirmEvent::Pending => {}
            }
            return Ok(true);
        }

        Ok(self.handle_normal(action))
    }

    fn render(&mut self, frame: &mut Frame) {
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
                self.available
                    .render(frame, main_chunks[1], "", &self.theme, true);
            }
            1 => {
                self.paired
                    .render(frame, main_chunks[1], "", &self.theme, true);
            }
            _ => {}
        }

        // Status box
        let power_indicator = if self.controller_powered {
            Span::styled(" [ON]", self.theme.success())
        } else {
            Span::styled(" [OFF]", self.theme.error())
        };

        let scan_indicator = if self.scanning {
            Span::styled("[SCAN]", self.theme.highlight())
        } else {
            Span::raw("")
        };

        let connect_indicator = if self.connect_worker.busy() {
            Span::styled("[CONNECTING]", self.theme.highlight())
        } else {
            Span::raw("")
        };

        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        let status_style = StatusLevel::from_text(&self.status).style(&self.theme);
        let status = Paragraph::new(Line::from(vec![
            power_indicator,
            scan_indicator,
            connect_indicator,
            Span::styled(self.status.clone(), status_style),
        ]))
        .block(status_block);
        frame.render_widget(status, main_chunks[2]);

        Footer::render(frame, main_chunks[3], self.footer_hints(), &self.theme);

        if let Some(confirm) = &self.confirm {
            confirm.render(frame, &self.theme);
        }

        if self.mode == UiMode::Help {
            let bindings = [
                ("j/k", "Navigate up/down"),
                ("h/l", "Switch panel"),
                ("Tab", "Switch tab"),
                ("g/G", "Top/Bottom"),
                ("C-u/C-d", "Half page"),
                ("C-b/C-f", "Full page"),
                ("/", "Search"),
                ("n/N", "Next/Prev match"),
                ("y", "Yank (copy)"),
                ("f/F", "Jump to char"),
                ("Enter", "Connect/Pair"),
                ("Esc", "Cancel pairing"),
                ("d", "Remove paired"),
                ("P", "Toggle adapter power"),
                ("s", "Start/Stop scan"),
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

        if self.mode == UiMode::PinConfirm {
            self.render_pin_popup(frame);
        }
    }
}

fn main() -> AppResult<()> {
    if !tuigreat::debug::handle_common_flags(
        "blutui",
        env!("CARGO_PKG_VERSION"),
        "Bluetooth manager (BlueZ)\n\nUSAGE:\n    blutui\n\nRequires bluetoothctl and a running bluetooth service.\n\nOPTIONS:\n    -h, --help       Print this help message\n    -V, --version    Print the version\n    --debug          Log what the run is doing to /tmp/blutui-debug.log\n    --debug=FILE     Log to FILE instead",
    ) {
        return Ok(());
    }

    let app = BtTui::new()?;
    let result = tuigreat::app::run(app);
    // Reap background children (scan + pairing agent) on every exit path
    cleanup();
    result
}
