mod audio;
mod backends;

use std::process::Command;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};
use tuigreat::{
    Action, App, AppResult, Theme, Worker, status_line,
    widgets::{
        ConfirmEvent, ConfirmPopup, Footer, HelpPopup, SearchDirection, SearchPopup,
        SelectableList, Tabs,
    },
    yank,
};

use audio::{AppStream, AudioBackend, Sink, Source};

fn volume_bar(volume: u8) -> String {
    let filled = (usize::from(volume) / 10).min(10);
    let empty = 10 - filled;
    format!("[{}{}]", "=".repeat(filled), " ".repeat(empty))
}

fn format_sink(s: &Sink) -> String {
    let default = if s.is_default { "*" } else { " " };
    let mute = if s.muted { "M" } else { " " };
    let bar = volume_bar(s.volume);
    format!(
        "{}{} {} {:3}% {}",
        default, mute, bar, s.volume, s.description
    )
}

fn format_source(s: &Source) -> String {
    let default = if s.is_default { "*" } else { " " };
    let mute = if s.muted { "M" } else { " " };
    let bar = volume_bar(s.volume);
    format!(
        "{}{} {} {:3}% {}",
        default, mute, bar, s.volume, s.description
    )
}

fn format_app_stream(s: &AppStream) -> String {
    let mute = if s.muted { "M" } else { " " };
    let bar = volume_bar(s.volume);
    format!(" {} {} {:3}% {}", mute, bar, s.volume, s.app_name)
}

/// One complete reading of the audio backend.
///
/// Collected on a worker thread: every field costs a `pactl`/`amixer`
/// subprocess, and doing that on the render thread stalled input for as long
/// as the tools took to answer -- once a second, forever.
struct Snapshot {
    sinks: Vec<Sink>,
    sources: Vec<Source>,
    apps: Vec<AppStream>,
    combined: Vec<(u32, String)>,
}

struct PwTui {
    theme: Theme,
    tabs: Tabs,
    sinks: SelectableList<Sink>,
    sources: SelectableList<Source>,
    apps: SelectableList<AppStream>,
    show_help: bool,
    status: String,
    refresh_tick: u32,
    // Multi-select for combined sinks
    selected_for_combine: std::collections::HashSet<String>,
    combined_modules: Vec<(u32, String)>,
    combined_selected: usize,
    // Which panel is focused in Combine tab: false = left (sinks), true = right (combined)
    combine_right_focus: bool,
    // Search mode
    search_mode: bool,
    // Jump mode (vim-style f/F)
    jump_mode: Option<bool>, // Some(true) = forward, Some(false) = backward
    // Audio backend
    backend: AudioBackend,
    // Background worker for the slow PipeWire restart
    restart_worker: Worker<Result<String, String>>,
    // Background worker for the periodic backend poll
    poll_worker: Worker<Result<Snapshot, String>>,
    // Confirmation for removing a combined sink
    confirm: Option<ConfirmPopup<u32>>,
    // The Combine tab comes and goes with the sinks it needs
    app_title: String,
}

/// Run a systemctl command, returning stderr as the error on non-zero exit.
fn run_systemctl(args: &[&str]) -> Result<(), String> {
    let output = Command::new("systemctl")
        .args(args)
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "systemctl {} failed: {}",
            args.join(" "),
            stderr.trim()
        ))
    }
}

impl PwTui {
    fn new(backend: AudioBackend) -> AppResult<Self> {
        let sinks = backends::get_sinks(backend)?;
        let sources = backends::get_sources(backend)?;
        let app_streams = backends::get_app_streams(backend)?;
        let combined_modules = if backend == AudioBackend::PulseAudio {
            backends::pactl::get_combined_modules()?
        } else {
            vec![]
        };

        // Combining two sinks into one needs two sinks to combine.
        let has_combine_tab = backend == AudioBackend::PulseAudio && sinks.len() >= 2;
        let mut tab_names = vec!["Output".to_string(), "Input".to_string()];
        if backend == AudioBackend::PulseAudio {
            tab_names.push("Apps".to_string());
            if has_combine_tab {
                tab_names.push("Combine".to_string());
            }
        }
        let app_title = format!("Audio Manager v{} ({backend})", env!("CARGO_PKG_VERSION"));

        Ok(Self {
            theme: Theme::default(),
            tabs: Tabs::new(tab_names).with_app_title(&app_title),
            sinks: SelectableList::new(sinks, format_sink)
                .with_empty_text("No sinks found")
                .with_key_fn(|s| s.name.clone()),
            sources: SelectableList::new(sources, format_source)
                .with_empty_text("No sources found")
                .with_key_fn(|s| s.name.clone()),
            apps: SelectableList::new(app_streams, format_app_stream)
                .with_empty_text("No application streams")
                .with_key_fn(|s| s.index.to_string()),
            show_help: false,
            status: String::new(),
            refresh_tick: 0,
            selected_for_combine: std::collections::HashSet::new(),
            combined_modules,
            combined_selected: 0,
            combine_right_focus: false,
            search_mode: false,
            jump_mode: None,
            backend,
            restart_worker: Worker::new(),
            poll_worker: Worker::new(),
            confirm: None,
            app_title,
        })
    }

    fn refresh(&mut self) -> AppResult<()> {
        self.sinks.set_items(backends::get_sinks(self.backend)?);
        self.sources.set_items(backends::get_sources(self.backend)?);
        self.apps
            .set_items(backends::get_app_streams(self.backend)?);
        if self.backend == AudioBackend::PulseAudio {
            self.combined_modules = backends::pactl::get_combined_modules()?;
        }
        // Ensure combined_selected stays in bounds after refresh
        if self.combined_modules.is_empty() {
            self.combined_selected = 0;
        } else {
            self.combined_selected = self.combined_selected.min(self.combined_modules.len() - 1);
        }
        self.sync_tabs();
        Ok(())
    }

    /// Refresh, keeping the previous lists and surfacing the error on failure.
    fn refresh_with_status(&mut self) {
        if let Err(e) = self.refresh() {
            self.status = format!(" Error: {e}");
        }
    }

    /// Only the keys that do something where the cursor is now.
    fn footer_hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.current_tab() == 3 {
            &[
                ("Enter", "select"),
                ("c", "combine"),
                ("d", "remove"),
                ("Tab", "panel"),
                ("?", "help"),
            ]
        } else {
            &[
                ("+/-", "volume"),
                ("m", "mute"),
                ("Enter", "default"),
                ("Tab", "next tab"),
                ("?", "help"),
            ]
        }
    }

    /// Start a background read of the backend, unless one is already running.
    fn start_poll(&mut self) {
        if self.poll_worker.busy() {
            return;
        }
        let backend = self.backend;
        self.poll_worker.spawn(move || {
            let sinks = backends::get_sinks(backend).map_err(|e| e.to_string())?;
            let sources = backends::get_sources(backend).map_err(|e| e.to_string())?;
            let apps = backends::get_app_streams(backend).map_err(|e| e.to_string())?;
            let combined = if backend == AudioBackend::PulseAudio {
                backends::pactl::get_combined_modules().map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            Ok(Snapshot {
                sinks,
                sources,
                apps,
                combined,
            })
        });
    }

    /// Apply a finished poll, keeping the previous listing on failure.
    fn apply_snapshot(&mut self, snapshot: Result<Snapshot, String>) {
        match snapshot {
            Ok(snapshot) => {
                self.sinks.set_items(snapshot.sinks);
                self.sources.set_items(snapshot.sources);
                self.apps.set_items(snapshot.apps);
                if self.backend == AudioBackend::PulseAudio {
                    self.combined_modules = snapshot.combined;
                }
                self.combined_selected = self
                    .combined_selected
                    .min(self.combined_modules.len().saturating_sub(1));
                self.sync_tabs();
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    fn current_tab(&self) -> usize {
        self.tabs.selected()
    }

    fn set_volume(&mut self, delta: i8) -> AppResult<()> {
        match self.current_tab() {
            0 => {
                if let Some(sink) = self.sinks.selected() {
                    backends::adjust_sink_volume(self.backend, &sink.name, delta)?;
                }
            }
            1 => {
                if let Some(source) = self.sources.selected() {
                    backends::adjust_source_volume(self.backend, &source.name, delta)?;
                }
            }
            2 => {
                if let Some(app) = self.apps.selected() {
                    backends::adjust_app_volume(self.backend, app.index, delta)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Volume of the currently selected item, as reported by the backend.
    fn selected_volume(&self) -> Option<u8> {
        match self.current_tab() {
            0 => self.sinks.selected().map(|s| s.volume),
            1 => self.sources.selected().map(|s| s.volume),
            2 => self.apps.selected().map(|s| s.volume),
            _ => None,
        }
    }

    /// Adjust volume, then report the *actual* post-refresh value.
    fn change_volume(&mut self, delta: i8) {
        if let Err(e) = self.set_volume(delta) {
            self.status = format!(" Error: {e}");
            return;
        }
        match self.refresh() {
            Ok(()) => {
                if let Some(vol) = self.selected_volume() {
                    self.status = format!(" Volume: {vol}%");
                }
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    fn toggle_mute(&mut self) -> AppResult<()> {
        match self.current_tab() {
            0 => {
                if let Some(sink) = self.sinks.selected() {
                    backends::toggle_sink_mute(self.backend, &sink.name)?;
                    self.status = if sink.muted { " Unmuted" } else { " Muted" }.to_string();
                }
            }
            1 => {
                if let Some(source) = self.sources.selected() {
                    backends::toggle_source_mute(self.backend, &source.name)?;
                    self.status = if source.muted { " Unmuted" } else { " Muted" }.to_string();
                }
            }
            2 => {
                if let Some(app) = self.apps.selected() {
                    backends::toggle_app_mute(self.backend, app.index)?;
                    self.status = if app.muted { " Unmuted" } else { " Muted" }.to_string();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn restart_pipewire(&mut self) {
        if self.restart_worker.busy() {
            self.status = " PipeWire restart already in progress".to_string();
            return;
        }
        self.status = " Restarting PipeWire...".to_string();
        self.restart_worker.spawn(|| {
            // Stop all services
            run_systemctl(&[
                "--user",
                "stop",
                "pipewire",
                "pipewire-pulse",
                "wireplumber",
            ])?;

            // Small delay
            std::thread::sleep(std::time::Duration::from_millis(500));

            // Start services in order
            run_systemctl(&[
                "--user",
                "start",
                "pipewire",
                "wireplumber",
                "pipewire-pulse",
            ])?;

            // Wait for services to stabilize
            std::thread::sleep(std::time::Duration::from_secs(1));

            Ok(" PipeWire restarted".to_string())
        });
    }

    /// Combining two sinks into one needs two sinks to combine.
    fn wants_combine_tab(&self) -> bool {
        self.backend == AudioBackend::PulseAudio && self.sinks.items().len() >= 2
    }

    fn combine_tab(&self) -> usize {
        if self.tabs.len() > 3 {
            3
        } else {
            usize::MAX // unreachable — the Combine tab isn't there
        }
    }

    /// Add or drop the Combine tab as sinks appear and disappear.
    ///
    /// Combining needs at least two sinks; offering the tab with one is an
    /// action that cannot work.
    fn sync_tabs(&mut self) {
        let wanted = self.wants_combine_tab();
        if wanted == (self.tabs.len() > 3) {
            return;
        }

        let mut names = vec!["Output".to_string(), "Input".to_string()];
        if self.backend == AudioBackend::PulseAudio {
            names.push("Apps".to_string());
            if wanted {
                names.push("Combine".to_string());
            }
        }

        // Keep the current tab if it still exists, otherwise fall back to the
        // last one rather than off the end.
        let selected = self.tabs.selected().min(names.len() - 1);
        let title = self.app_title.clone();
        self.tabs = Tabs::new(names).with_app_title(title);
        self.tabs.select(selected);

        if !wanted {
            self.selected_for_combine.clear();
            self.combine_right_focus = false;
        }
    }

    fn set_default(&mut self) {
        match self.current_tab() {
            0 => {
                if let Some(sink) = self.sinks.selected() {
                    match backends::set_default_sink(self.backend, &sink.name) {
                        Ok(()) => self.status = format!(" Default: {}", sink.description),
                        Err(e) => self.status = format!(" Error: {e}"),
                    }
                }
            }
            1 => {
                if let Some(source) = self.sources.selected() {
                    match backends::set_default_source(self.backend, &source.name) {
                        Ok(()) => self.status = format!(" Default: {}", source.description),
                        Err(e) => self.status = format!(" Error: {e}"),
                    }
                }
            }
            _ => {}
        }
    }

    fn toggle_combine_selection(&mut self) {
        if let Some(sink) = self.sinks.selected() {
            if self.selected_for_combine.contains(&sink.name) {
                self.selected_for_combine.remove(&sink.name);
                self.status = format!(" Deselected: {}", sink.description);
            } else {
                self.selected_for_combine.insert(sink.name.clone());
                self.status = format!(
                    " Selected: {} ({} total)",
                    sink.description,
                    self.selected_for_combine.len()
                );
            }
        }
    }

    fn create_combined(&mut self) {
        if self.selected_for_combine.len() < 2 {
            self.status = " Select at least 2 sinks".to_string();
            return;
        }

        let sink_names: Vec<&str> = self
            .selected_for_combine
            .iter()
            .map(String::as_str)
            .collect();

        // Find the next available number for combined sink
        let mut next_num = 1u32;
        for (_, name) in &self.combined_modules {
            if let Some(num_str) = name.strip_prefix("combined_")
                && let Ok(num) = num_str.parse::<u32>()
            {
                next_num = next_num.max(num.saturating_add(1));
            }
        }
        // Also check existing sinks in case module detection failed
        for sink in self.sinks.items() {
            if let Some(num_str) = sink.name.strip_prefix("combined_")
                && let Ok(num) = num_str.parse::<u32>()
            {
                next_num = next_num.max(num.saturating_add(1));
            }
        }
        let combined_name = format!("combined_{next_num}");

        match backends::pactl::create_combined_sink(&combined_name, &sink_names) {
            Ok(()) => {
                self.status = format!(" Created: Combined {next_num}");
                self.selected_for_combine.clear();
                self.refresh_with_status();
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    /// Unload a specific combined-sink module.
    ///
    /// Takes the module id rather than reading the selection index, so a
    /// refresh between the prompt and the answer cannot redirect it.
    fn remove_combined_module(&mut self, module_id: u32) {
        let display_name = self
            .combined_modules
            .iter()
            .find(|(id, _)| *id == module_id)
            .map_or_else(
                || format!("module {module_id}"),
                |(_, name)| {
                    name.strip_prefix("combined_")
                        .map_or_else(|| name.clone(), |n| format!("Combined {n}"))
                },
            );

        match backends::pactl::remove_combined_sink(module_id) {
            Ok(()) => {
                self.status = format!(" Removed: {display_name}");
                self.refresh_with_status();
            }
            Err(e) => self.status = format!(" Error: {e}"),
        }
    }

    fn combined_next(&mut self) {
        if !self.combined_modules.is_empty() {
            self.combined_selected = (self.combined_selected + 1) % self.combined_modules.len();
        }
    }

    fn combined_previous(&mut self) {
        if !self.combined_modules.is_empty() {
            self.combined_selected = self
                .combined_selected
                .checked_sub(1)
                .unwrap_or(self.combined_modules.len().saturating_sub(1));
        }
    }

    fn start_search(&mut self, direction: SearchDirection) {
        match self.current_tab() {
            0 | 3 => self.sinks.start_search(direction),
            1 => self.sources.start_search(direction),
            2 => self.apps.start_search(direction),
            _ => {}
        }
        self.search_mode = true;
    }

    fn search_push(&mut self, c: char) {
        match self.current_tab() {
            0 | 3 => self.sinks.search_push(c),
            1 => self.sources.search_push(c),
            2 => self.apps.search_push(c),
            _ => {}
        }
    }

    fn search_pop(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.search_pop(),
            1 => self.sources.search_pop(),
            2 => self.apps.search_pop(),
            _ => {}
        }
    }

    fn focused_search_query(&self) -> &str {
        match self.current_tab() {
            0 | 3 => self.sinks.search_query(),
            1 => self.sources.search_query(),
            2 => self.apps.search_query(),
            _ => "",
        }
    }

    fn focused_match_info(&self) -> Option<(usize, usize)> {
        match self.current_tab() {
            0 | 3 => self.sinks.match_info(),
            1 => self.sources.match_info(),
            2 => self.apps.match_info(),
            _ => None,
        }
    }

    fn clear_search(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.clear_search(),
            1 => self.sources.clear_search(),
            2 => self.apps.clear_search(),
            _ => {}
        }
        self.search_mode = false;
    }

    fn next_match(&mut self) {
        match self.current_tab() {
            0 | 3 => {
                self.sinks.next_match();
            }
            1 => {
                self.sources.next_match();
            }
            2 => {
                self.apps.next_match();
            }
            _ => {}
        }
    }

    fn prev_match(&mut self) {
        match self.current_tab() {
            0 | 3 => {
                self.sinks.prev_match();
            }
            1 => {
                self.sources.prev_match();
            }
            2 => {
                self.apps.prev_match();
            }
            _ => {}
        }
    }

    fn half_page_down(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.half_page_down(),
            1 => self.sources.half_page_down(),
            2 => self.apps.half_page_down(),
            _ => {}
        }
    }

    fn half_page_up(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.half_page_up(),
            1 => self.sources.half_page_up(),
            2 => self.apps.half_page_up(),
            _ => {}
        }
    }

    fn full_page_down(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.page_down(),
            1 => self.sources.page_down(),
            2 => self.apps.page_down(),
            _ => {}
        }
    }

    fn full_page_up(&mut self) {
        match self.current_tab() {
            0 | 3 => self.sinks.page_up(),
            1 => self.sources.page_up(),
            2 => self.apps.page_up(),
            _ => {}
        }
    }

    fn render_combine_tab(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let content_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(60), // Sinks
                Constraint::Percentage(40), // Combined modules
            ])
            .split(area);

        // Sinks with selection indicators (exclude combined sinks)
        let filtered_sinks: Vec<(usize, &Sink)> = self
            .sinks
            .items()
            .iter()
            .enumerate()
            .filter(|(_, sink)| !sink.name.starts_with("combined_"))
            .collect();

        let items: Vec<ListItem> = filtered_sinks
            .iter()
            .map(|(original_idx, sink)| {
                let selected = self.selected_for_combine.contains(&sink.name);
                let checkbox = if selected { "[x]" } else { "[ ]" };
                let text = format!("{} {}", checkbox, sink.description);
                let style = if Some(*original_idx) == self.sinks.selected_index()
                    && !self.combine_right_focus
                {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else if selected {
                    self.theme.highlight()
                } else {
                    Style::default()
                };
                ListItem::new(text).style(style)
            })
            .collect();

        let left_border = if self.combine_right_focus {
            self.theme.border()
        } else {
            self.theme.border_focused()
        };
        let block = Block::default()
            .title(" Select Sinks ")
            .title_style(self.theme.title())
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(left_border);
        let list = List::new(items).block(block);
        frame.render_widget(list, content_chunks[0]);

        // Combined modules list with selection
        let combined_items: Vec<ListItem> = self
            .combined_modules
            .iter()
            .enumerate()
            .map(|(i, (_, name))| {
                let style = if i == self.combined_selected && self.combine_right_focus {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                let display_name = name
                    .strip_prefix("combined_")
                    .map_or_else(|| name.clone(), |n| format!("Combined {n}"));
                ListItem::new(format!("  {display_name}")).style(style)
            })
            .collect();

        let right_border = if self.combine_right_focus {
            self.theme.border_focused()
        } else {
            self.theme.border()
        };
        let combined_block = Block::default()
            .title(" Combined Sinks ")
            .title_style(self.theme.title())
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(right_border);

        if combined_items.is_empty() {
            let msg = Paragraph::new(" No combined sinks").block(combined_block);
            frame.render_widget(msg, content_chunks[1]);
        } else {
            let list = List::new(combined_items).block(combined_block);
            frame.render_widget(list, content_chunks[1]);
        }
    }

    fn search_popup_title(&self) -> &'static str {
        match self.current_tab() {
            0 => " Search Output ",
            1 => " Search Input ",
            2 => " Search Apps ",
            _ => " Search Sinks ",
        }
    }

    fn yank_selected(&mut self) {
        let text = match self.current_tab() {
            0 | 3 => self.sinks.selected().map(|s| s.description.clone()),
            1 => self.sources.selected().map(|s| s.description.clone()),
            2 => self.apps.selected().map(|s| s.app_name.clone()),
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
                self.search_mode = false;
                if let Some((cur, total)) = self.focused_match_info() {
                    self.status = format!(" Match {cur}/{total}");
                }
            }
            Action::Char(c) => self.search_push(c),
            _ => {}
        }
    }

    /// Move to next non-combined sink (for Combine tab navigation)
    fn next_non_combined(&mut self) {
        let items = self.sinks.items();
        if items.is_empty() {
            return;
        }
        let start = self.sinks.selected_index().map_or(0, |i| i + 1);
        for i in 0..items.len() {
            let idx = (start + i) % items.len();
            if !items[idx].name.starts_with("combined_") {
                self.sinks.select(idx);
                return;
            }
        }
    }

    /// Move to previous non-combined sink (for Combine tab navigation)
    fn prev_non_combined(&mut self) {
        let items = self.sinks.items();
        if items.is_empty() {
            return;
        }
        let start = self
            .sinks
            .selected_index()
            .unwrap_or(0)
            .checked_sub(1)
            .unwrap_or(items.len() - 1);
        for i in 0..items.len() {
            let idx = (start + items.len() - i) % items.len();
            if !items[idx].name.starts_with("combined_") {
                self.sinks.select(idx);
                return;
            }
        }
    }

    fn handle_navigation(&mut self, action: Action) {
        let ct = self.combine_tab();
        match action {
            Action::Down => match self.current_tab() {
                1 => self.sources.next(),
                2 => self.apps.next(),
                t if t == ct && self.combine_right_focus => self.combined_next(),
                t if t == ct => self.next_non_combined(),
                0 => self.sinks.next(),
                _ => {}
            },
            Action::Up => match self.current_tab() {
                1 => self.sources.previous(),
                2 => self.apps.previous(),
                t if t == ct && self.combine_right_focus => self.combined_previous(),
                t if t == ct => self.prev_non_combined(),
                0 => self.sinks.previous(),
                _ => {}
            },
            Action::Left => {
                if self.current_tab() == ct && self.combine_right_focus {
                    self.combine_right_focus = false;
                    self.status = " Focus: Select Sinks".to_string();
                } else {
                    self.tabs.previous();
                }
            }
            Action::Right => {
                if self.current_tab() == ct && !self.combine_right_focus {
                    self.combine_right_focus = true;
                    self.status = " Focus: Combined Sinks".to_string();
                } else {
                    self.tabs.next();
                }
            }
            Action::Top => match self.current_tab() {
                0 | 3 => self.sinks.first(),
                1 => self.sources.first(),
                2 => self.apps.first(),
                _ => {}
            },
            Action::Bottom => match self.current_tab() {
                0 | 3 => self.sinks.last(),
                1 => self.sources.last(),
                2 => self.apps.last(),
                _ => {}
            },
            Action::PageUp => self.half_page_up(),
            Action::PageDown => self.half_page_down(),
            Action::FullPageUp => self.full_page_up(),
            Action::FullPageDown => self.full_page_down(),
            _ => {}
        }
    }

    /// Combine-tab Tab semantics: flip focus between the two panels.
    fn toggle_combine_focus(&mut self) {
        self.combine_right_focus = !self.combine_right_focus;
        self.status = if self.combine_right_focus {
            " Focus: Combined Sinks".to_string()
        } else {
            " Focus: Select Sinks".to_string()
        };
    }

    fn handle_combine_action(&mut self, action: Action) {
        match action {
            Action::Char('c') => self.create_combined(),
            Action::Delete => {
                if self.combine_right_focus && !self.combined_modules.is_empty() {
                    // Unloading a module cannot be undone, and `d` sits next
                    // to the Ctrl+d used for paging.
                    if let Some((index, name)) =
                        self.combined_modules.get(self.combined_selected).cloned()
                    {
                        self.confirm = Some(ConfirmPopup::new(format!("Remove {name}?"), index));
                    }
                } else if !self.combine_right_focus {
                    self.status = " Press l to focus Combined Sinks, then d to delete".to_string();
                }
            }
            // Pass navigation actions through
            action => self.handle_navigation(action),
        }
    }
}

impl App for PwTui {
    fn title(&self) -> &'static str {
        "vol-tui"
    }

    fn theme(&self) -> &Theme {
        &self.theme
    }

    fn input_mode(&self) -> bool {
        // A confirmation reads plain characters: in normal mode `y` parses as
        // Yank and `n` as SearchNext, so the prompt would never see an answer.
        self.search_mode || self.jump_mode.is_some() || self.confirm.is_some()
    }

    fn tick(&mut self) -> AppResult<()> {
        // Drain finished background restarts first so results are never missed
        for result in self.restart_worker.poll() {
            match result {
                Ok(msg) => {
                    self.status = msg;
                    self.refresh_with_status();
                }
                Err(e) => self.status = format!(" Error: {e}"),
            }
        }
        // Apply finished polls, keeping the previous listing on failure
        for snapshot in self.poll_worker.poll() {
            self.apply_snapshot(snapshot);
        }

        // Don't move the lists out from under a popup or an active search
        if self.show_help || self.search_mode || self.jump_mode.is_some() || self.confirm.is_some()
        {
            return Ok(());
        }
        self.refresh_tick += 1;
        // Poll every ~1 second (10 ticks at 100ms each)
        if self.refresh_tick >= 10 {
            self.refresh_tick = 0;
            self.start_poll();
        }
        Ok(())
    }

    fn handle_action(&mut self, action: Action) -> AppResult<bool> {
        // Jump mode - waiting for character
        if let Some(forward) = self.jump_mode {
            match action {
                Action::Char(c) => {
                    let found = match self.current_tab() {
                        0 | 3 => self.sinks.jump_to_char(c, forward),
                        1 => self.sources.jump_to_char(c, forward),
                        2 => self.apps.jump_to_char(c, forward),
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
            self.jump_mode = None;
            return Ok(true);
        }

        if self.search_mode {
            self.handle_search_action(action);
            return Ok(true);
        }

        if self.show_help {
            if matches!(action, Action::Help | Action::Back | Action::Quit) {
                self.show_help = false;
            }
            return Ok(true);
        }

        if let Some(confirm) = &self.confirm {
            match confirm.apply(action) {
                ConfirmEvent::Accepted => {
                    let index = *confirm.target();
                    self.confirm = None;
                    self.remove_combined_module(index);
                }
                ConfirmEvent::Rejected => {
                    self.confirm = None;
                    self.status = " Cancelled".to_string();
                }
                ConfirmEvent::Pending => {}
            }
            return Ok(true);
        }

        match action {
            Action::Quit => return Ok(false),
            Action::Help => self.show_help = true,
            Action::Refresh => self.refresh_with_status(),
            Action::PrevTab => {
                if self.current_tab() == self.combine_tab() {
                    self.toggle_combine_focus();
                } else {
                    self.tabs.previous();
                }
            }
            Action::NextTab => {
                if self.current_tab() == self.combine_tab() {
                    self.toggle_combine_focus();
                } else {
                    self.tabs.next();
                }
            }
            Action::Select => match self.current_tab() {
                0 | 1 => {
                    self.set_default();
                    self.refresh_with_status();
                }
                3 => self.toggle_combine_selection(),
                _ => {}
            },
            Action::VolumeUp => self.change_volume(1),
            Action::VolumeDown => self.change_volume(-1),
            Action::Mute => match self.toggle_mute() {
                Ok(()) => self.refresh_with_status(),
                Err(e) => self.status = format!(" Error: {e}"),
            },
            Action::Search => self.start_search(SearchDirection::Forward),
            Action::SearchNext => self.next_match(),
            Action::SearchPrev => self.prev_match(),
            Action::Yank => self.yank_selected(),
            Action::JumpTo => {
                self.jump_mode = Some(true);
                self.status = " Jump to: ".to_string();
            }
            Action::JumpBack => {
                self.jump_mode = Some(false);
                self.status = " Jump back to: ".to_string();
            }
            Action::Char('R') if self.backend == AudioBackend::PulseAudio => {
                self.restart_pipewire();
            }
            action if self.current_tab() == 3 => self.handle_combine_action(action),
            action => self.handle_navigation(action),
        }
        Ok(true)
    }

    fn render(&mut self, frame: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Tabs
                Constraint::Min(5),    // Content
                Constraint::Length(3), // Status box
                Constraint::Length(1), // Key hints
            ])
            .split(frame.area());

        // Tabs
        self.tabs.render(frame, chunks[0], &self.theme);

        match self.current_tab() {
            0 => self.sinks.render(frame, chunks[1], "", &self.theme, true),
            1 => self.sources.render(frame, chunks[1], "", &self.theme, true),
            2 => self.apps.render(frame, chunks[1], "", &self.theme, true),
            3 => self.render_combine_tab(frame, chunks[1]),
            _ => {}
        }

        // Status box
        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        // Busy indicator as its own styled span so the status text keeps its
        // level-derived styling (an error stays red while restarting)
        let mut line = status_line(&self.status, &self.theme);
        if self.restart_worker.busy() {
            line.spans.insert(
                0,
                ratatui::text::Span::styled(" [RESTARTING]", self.theme.highlight()),
            );
        }
        let status = Paragraph::new(line).block(status_block);
        frame.render_widget(status, chunks[2]);

        Footer::render(frame, chunks[3], self.footer_hints(), &self.theme);

        if let Some(confirm) = &self.confirm {
            confirm.render(frame, &self.theme);
        }

        if self.show_help {
            let mut bindings = if self.current_tab() == 3 {
                vec![
                    ("j/k", "Navigate"),
                    ("h/l", "Switch panel/tab"),
                    ("Tab", "Switch panel"),
                    ("g/G", "Top/Bottom"),
                    ("C-u/C-d", "Half page"),
                    ("/", "Search"),
                    ("n/N", "Next/Prev match"),
                    ("f/F", "Jump to char"),
                    ("y", "Yank (copy)"),
                    ("Enter", "Toggle selection"),
                    ("c", "Create combined"),
                    ("d", "Delete combined"),
                    ("r", "Refresh"),
                    ("Tab/S-Tab", "Next/Prev tab"),
                    ("C-l", "Redraw"),
                ]
            } else {
                vec![
                    ("j/k", "Navigate"),
                    ("h/l", "Switch tab"),
                    ("Tab", "Next tab"),
                    ("g/G", "Top/Bottom"),
                    ("C-u/C-d", "Half page"),
                    ("/", "Search"),
                    ("n/N", "Next/Prev match"),
                    ("y", "Yank (copy)"),
                    ("f/F", "Jump to char"),
                    ("+/-", "Volume"),
                    ("m", "Mute"),
                    ("Enter", "Set default sink/source"),
                    ("r", "Refresh"),
                    ("Tab/S-Tab", "Next/Prev tab"),
                    ("C-l", "Redraw"),
                ]
            };
            if self.backend == AudioBackend::PulseAudio {
                bindings.push(("R", "Restart PipeWire"));
            }
            bindings.push(("q", "Quit"));
            HelpPopup::render(frame, &bindings, &self.theme);
        }

        if self.search_mode {
            SearchPopup::render(
                frame,
                self.search_popup_title(),
                self.focused_search_query(),
                self.focused_match_info(),
                &self.theme,
            );
        }
    }
}

fn main() -> AppResult<()> {
    if !tuigreat::debug::handle_common_flags(
        "voltui",
        env!("CARGO_PKG_VERSION"),
        "Audio volume control (PipeWire/PulseAudio or ALSA)\n\nUSAGE:\n    voltui\n\nBackends are detected at runtime: pactl, else amixer.\n\nOPTIONS:\n    -h, --help       Print this help message\n    -V, --version    Print the version\n    --debug          Log what the run is doing to /tmp/voltui-debug.log\n    --debug=FILE     Log to FILE instead",
    ) {
        return Ok(());
    }

    let Some(backend) = audio::detect_audio_backend() else {
        eprintln!("No audio backend found (install pactl or amixer)");
        std::process::exit(1);
    };
    let app = PwTui::new(backend)?;
    tuigreat::app::run(app)
}
