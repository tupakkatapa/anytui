mod mpris;
mod playback;

use std::collections::HashMap;
use std::env;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mpris::{MprisCommand, MprisHandle, MprisState, spawn_mpris_server};
use mustui::library::{
    Album, Artist, Song, expand_tilde, scan_albums_in_artist, scan_music_dir, scan_songs,
};
use playback::{PlaybackOptions, ShuffleLevel};

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use rodio::{Decoder, OutputStream, Sink, Source};
use tuigreat::{
    Action, App, AppResult, StatusLevel, Theme, Worker,
    widgets::{
        Footer, HelpPopup, InputEvent, SearchDirection, SearchPopup, SelectableList, Tabs,
        TextInput,
    },
    yank,
};

/// How long a scan may read nothing at all before it is given up on.
///
/// A deadline would abandon a legitimately slow scan of a large library;
/// what marks a mount as hung is that it stops answering entirely.
const SCAN_STALL_TIMEOUT: Duration = Duration::from_secs(15);

/// Ticks a selection must sit still before an unseen directory is read.
/// The event loop ticks every 100 ms, so this is 1 s.
const SETTLE_TICKS: u32 = 10;

/// UI input mode - mutually exclusive states
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum UiMode {
    #[default]
    Normal,
    Help,
    PathInput,
    Search,
    Jump {
        forward: bool,
    },
}

/// Why a library scan was started, which decides how its result is applied.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScanKind {
    /// Opening a directory: replaces the library, and falls back to the path
    /// prompt when nothing was found.
    Open,
    /// Refreshing the directory already loaded: keeps selections, and keeps
    /// the previous listing when nothing was found.
    Rescan,
}

/// A list entry that names a directory, so neighbours can be read ahead.
trait HasPath {
    fn path(&self) -> &PathBuf;
}

impl HasPath for Artist {
    fn path(&self) -> &PathBuf {
        &self.path
    }
}

impl HasPath for Album {
    fn path(&self) -> &PathBuf {
        &self.path
    }
}

/// Listings read ahead of the cursor.
struct Prefetch {
    albums: Vec<(PathBuf, Vec<Album>)>,
    songs: Vec<(PathBuf, Vec<Song>)>,
}

/// The result of a completed library scan.
struct Scan {
    generation: u64,
    kind: ScanKind,
    root: PathBuf,
    artists: Vec<Artist>,
    albums: Vec<Album>,
    has_artists: bool,
    /// Set when the path could not be used at all.
    problem: Option<String>,
}

struct MusicTui {
    theme: Theme,
    tabs: Tabs,
    artists: SelectableList<Artist>,
    albums: SelectableList<Album>,
    songs: SelectableList<Song>,
    ui_mode: UiMode,
    focus: usize,      // 0 = artists, 1 = albums, 2 = songs
    has_artists: bool, // Whether we have artist-level hierarchy
    // Playback state
    sink: Option<Sink>,
    _stream: Option<rodio::OutputStream>,
    stream_handle: Option<rodio::OutputStreamHandle>,
    playing_artist: Option<String>,
    playing_album: Option<String>,
    /// Display name and path of the track playback was last started for
    /// (set even when playback fails so next/prev can skip past it)
    playing_track: Option<(String, PathBuf)>,
    /// Volume stored as 0-100 percent to avoid float-to-int casts
    volume_pct: u8,
    /// Muted: the level is kept so unmuting restores it.
    muted: bool,
    /// Tracks queued to play before the library order resumes. A list rather
    /// than a plain vector so it can be browsed and edited on its own tab.
    queue: SelectableList<Song>,
    /// Listings already read from disk this session, keyed by directory.
    ///
    /// Browsing re-reads a directory on every selection change, which on a
    /// network mount costs a round trip per album. These live only as long as
    /// the process; `r` drops them to pick up changes on disk.
    albums_cache: HashMap<PathBuf, Vec<Album>>,
    songs_cache: HashMap<PathBuf, Vec<Song>>,
    /// Ticks left before an unseen directory is read; 0 means nothing pending.
    pending_albums: u32,
    pending_songs: u32,
    /// Reads the entries either side of the cursor, so stepping through a
    /// list does not wait.
    prefetch_worker: Worker<Prefetch>,
    /// When the running scan began, and the listing count it started from.
    /// Used to show progress; both are free to read.
    scan_started: Option<Instant>,
    scan_reads_at_start: usize,
    /// When the scan last read anything, and what the count was, so a mount
    /// that has stopped answering can be told from one that is merely slow.
    scan_progress_at: Option<Instant>,
    scan_reads_seen: usize,
    /// Results of earlier scans are ignored once one has been given up on.
    scan_generation: u64,
    start_time: Option<Instant>,
    pause_duration: Duration,
    song_duration: Option<Duration>,
    status: String,
    // Playback options
    playback: PlaybackOptions,
    // Music library root for "All" shuffle
    music_root: Option<PathBuf>,
    // Directory input popup
    path_input: TextInput,
    // Library scans run off the UI thread: on a network mount they take
    // seconds, and blocking here would leave the terminal blank and deaf to
    // input for the whole scan.
    scan_worker: Worker<Scan>,
    // MPRIS
    mpris: MprisHandle,
}

impl MusicTui {
    fn new(arg: Option<&str>) -> AppResult<Self> {
        // Initialize audio output first
        let (stream, handle) = OutputStream::try_default()?;

        let mut path_input = TextInput::new(false);

        // Without a directory, ask for one -- the prompt is already the
        // fallback when a given path holds no music.
        let (ui_mode, status, scan_dir) = match arg {
            Some(arg) => {
                // Prefill the prompt so a wrong path can be edited rather
                // than retyped.
                path_input.set_value(arg);
                let dir = expand_tilde(arg);
                // The scan runs in the background; the UI comes up straight
                // away showing progress.
                let status = format!(" Scanning {}...", dir.display());
                (UiMode::Normal, status, Some(dir))
            }
            None => (
                UiMode::PathInput,
                " Enter music directory path".to_string(),
                None,
            ),
        };

        let mut app = Self {
            theme: Theme::default(),
            tabs: Tabs::new(vec![
                "Library".to_string(),
                "Now Playing".to_string(),
                "Queue".to_string(),
            ])
            .with_app_title(concat!("Music Player v", env!("CARGO_PKG_VERSION"))),
            artists: SelectableList::new(vec![], |a: &Artist| a.name.clone()),
            albums: SelectableList::new(vec![], |a: &Album| a.name.clone()),
            songs: SelectableList::new(vec![], |s| s.name.clone()),
            ui_mode,
            focus: 0,
            has_artists: false,
            sink: None,
            _stream: Some(stream),
            stream_handle: Some(handle),
            playing_artist: None,
            playing_album: None,
            playing_track: None,
            volume_pct: 50,
            muted: false,
            queue: SelectableList::new(vec![], |s: &Song| s.name.clone())
                .with_empty_text("Queue is empty — e adds the selection")
                .with_key_fn(|s| s.path.display().to_string()),
            albums_cache: HashMap::new(),
            songs_cache: HashMap::new(),
            pending_albums: 0,
            pending_songs: 0,
            prefetch_worker: Worker::new(),
            scan_started: None,
            scan_reads_at_start: 0,
            scan_progress_at: None,
            scan_reads_seen: 0,
            scan_generation: 0,
            start_time: None,
            pause_duration: Duration::ZERO,
            song_duration: None,
            status,
            playback: PlaybackOptions::default(),
            music_root: None,
            path_input,
            scan_worker: Worker::new(),
            mpris: spawn_mpris_server(),
        };

        if let Some(dir) = scan_dir {
            app.start_scan(dir, ScanKind::Open);
        }

        Ok(app)
    }

    /// Scan `root` on a background thread; the result lands in [`Self::tick`].
    fn start_scan(&mut self, root: PathBuf, kind: ScanKind) {
        // A deferred read of the old tree would land on top of the scan and
        // overwrite its status with a listing the user is no longer looking at.
        self.pending_albums = 0;
        self.pending_songs = 0;
        tuigreat::debug!("scan start {kind:?} {}", root.display());
        self.scan_generation += 1;
        let generation = self.scan_generation;
        self.scan_started = Some(Instant::now());
        self.scan_reads_at_start = mustui::library::DIR_READS.load(Ordering::Relaxed);
        self.scan_progress_at = Some(Instant::now());
        self.scan_reads_seen = self.scan_reads_at_start;
        self.status = format!(" Scanning {}...", root.display());
        self.scan_worker.spawn(move || {
            // `exists`/`is_dir` are stat calls. On a stalled network mount
            // they block indefinitely, so they cannot run on the UI thread.
            let problem = if root.exists() {
                if root.is_dir() {
                    None
                } else {
                    Some(format!("not a directory: {}", root.display()))
                }
            } else {
                Some(format!("path does not exist: {}", root.display()))
            };
            if let Some(problem) = problem {
                tuigreat::debug!("scan refused {}: {problem}", root.display());
                return Scan {
                    generation,
                    kind,
                    root,
                    artists: Vec::new(),
                    albums: Vec::new(),
                    has_artists: false,
                    problem: Some(problem),
                };
            }
            tuigreat::debug!("path validated, reading {}", root.display());

            let listings_before = mustui::library::DIR_READS.load(Ordering::Relaxed);
            let started = Instant::now();
            let (artists, albums, has_artists) = scan_music_dir(&root);
            tuigreat::debug!(
                "scan done {} in {:?}: {} artists, {} albums, has_artists={has_artists}, {} listings",
                root.display(),
                started.elapsed(),
                artists.len(),
                albums.len(),
                mustui::library::DIR_READS.load(Ordering::Relaxed) - listings_before,
            );
            Scan {
                generation,
                kind,
                root,
                artists,
                albums,
                has_artists,
                problem: None,
            }
        });
    }

    /// Progress of the running scan: directories read and seconds elapsed.
    ///
    /// Both come from counters the scan already maintains, so showing this
    /// costs nothing beyond an atomic load per frame.
    fn scan_progress(&self) -> Option<String> {
        let started = self.scan_started?;
        let dirs = mustui::library::DIR_READS
            .load(Ordering::Relaxed)
            .saturating_sub(self.scan_reads_at_start);
        let secs = started.elapsed().as_secs();

        // A scan that has read nothing for this long is not slow, it is stuck
        // -- almost always an unresponsive network mount.
        if dirs == 0 && secs >= 5 {
            return Some(format!(" ({secs}s, no response from the filesystem)"));
        }
        Some(format!(" ({dirs} dirs, {secs}s)"))
    }

    /// Give up on a scan that has stopped reading anything.
    ///
    /// The worker thread stays parked in the kernel until the mount answers --
    /// a blocked thread cannot be cancelled -- but the interface stops waiting
    /// for it and a new path can be tried.
    fn abandon_stalled_scan(&mut self) {
        let Some(since) = self.scan_progress_at else {
            return;
        };
        if !self.scan_worker.busy() {
            return;
        }

        let reads = mustui::library::DIR_READS.load(Ordering::Relaxed);
        if reads != self.scan_reads_seen {
            self.scan_reads_seen = reads;
            self.scan_progress_at = Some(Instant::now());
            return;
        }

        if since.elapsed() < SCAN_STALL_TIMEOUT {
            return;
        }

        tuigreat::debug!(
            "scan {} gave up: filesystem stopped answering",
            self.scan_generation
        );
        self.scan_generation += 1;
        self.scan_started = None;
        self.scan_progress_at = None;
        self.status = " Failed: the filesystem stopped answering".to_string();
        self.ui_mode = UiMode::PathInput;
    }

    /// Apply a finished scan.
    fn apply_scan(&mut self, scan: Scan) {
        if scan.generation != self.scan_generation {
            // A scan that was given up on; its answer is no longer wanted.
            tuigreat::debug!("discarding result of abandoned scan {}", scan.generation);
            return;
        }
        self.scan_started = None;
        tuigreat::debug!(
            "apply_scan {:?} {}: {} artists, {} albums",
            scan.kind,
            scan.root.display(),
            scan.artists.len(),
            scan.albums.len()
        );
        // A rescan is the user asking for fresh data, and an open changes the
        // root, so neither may reuse listings read from the old tree.
        self.albums_cache.clear();
        self.songs_cache.clear();

        if let Some(problem) = &scan.problem {
            self.status = format!(" Failed: {problem}");
            if scan.kind == ScanKind::Open {
                self.path_input.set_value(&scan.root.display().to_string());
                self.ui_mode = UiMode::PathInput;
            }
            return;
        }

        if scan.artists.is_empty() && scan.albums.is_empty() {
            self.status = format!(" Failed: no music found in {}", scan.root.display());
            if scan.kind == ScanKind::Open {
                // Keep whatever library was already loaded and let the user
                // correct the path.
                self.path_input.set_value(&scan.root.display().to_string());
                self.ui_mode = UiMode::PathInput;
            }
            return;
        }

        // set_items re-selects by name, so selections survive a rescan
        self.artists.set_items(scan.artists);
        self.albums.set_items(scan.albums);
        self.has_artists = scan.has_artists;

        match scan.kind {
            ScanKind::Open => {
                self.music_root = Some(scan.root);
                self.ui_mode = UiMode::Normal;
                self.path_input.clear();
                self.focus = self.min_focus();
            }
            ScanKind::Rescan => self.focus = self.focus.max(self.min_focus()),
        }

        self.pending_albums = 0;
        self.pending_songs = 0;
        if self.has_artists {
            self.load_albums_for_selected_artist_now();
        }
        self.load_songs_for_selected_album_now();

        if scan.kind == ScanKind::Rescan {
            if let Some(root) = &self.music_root {
                self.status = format!(" Rescanned {}", root.display());
            }
        } else if self.has_artists {
            self.status = format!(" {} artists", self.artists.items().len());
        } else {
            self.status = format!(" {} albums", self.albums.items().len());
        }
    }

    /// Load a music directory. On failure the error is surfaced in the
    /// status bar and the path prompt stays open.
    fn load_directory(&mut self, path: &str) {
        tuigreat::debug!("load_directory({path:?})");
        if self.scan_worker.busy() && self.scan_started.is_some() {
            // Say so: silently ignoring Enter looks like the key did nothing.
            tuigreat::debug!("  refused: a scan is already in flight");
            self.status = " Scan already in progress...".to_string();
            return;
        }

        // Whether the path is usable is decided by the worker: checking here
        // would block the interface on a stalled mount.
        let expanded = expand_tilde(path);

        // Close the prompt so the scan's progress is visible; it reopens if
        // the directory turns out to be unusable.
        self.ui_mode = UiMode::Normal;
        self.start_scan(expanded, ScanKind::Open);
    }

    /// Rescan the current music root from disk, keeping selections.
    fn rescan_library(&mut self) {
        if self.scan_worker.busy() {
            return;
        }

        let Some(root) = self.music_root.clone() else {
            self.status = " No music directory loaded".to_string();
            return;
        };

        self.start_scan(root, ScanKind::Rescan);
    }

    /// Whether the selected artist's albums are already in hand.
    fn albums_cached_for_selection(&self) -> bool {
        self.artists
            .selected()
            .is_none_or(|a| self.albums_cache.contains_key(&a.path))
    }

    /// Whether the selected album's songs are already in hand.
    fn songs_cached_for_selection(&self) -> bool {
        self.albums
            .selected()
            .is_none_or(|a| self.songs_cache.contains_key(&a.path))
    }

    /// Show the selected artist's albums, waiting for the selection to settle
    /// before reading an unseen directory.
    ///
    /// Scrolling past an artist should not cost a round trip; only stopping
    /// on one should.
    fn load_albums_for_selected_artist(&mut self) {
        if self.albums_cached_for_selection() {
            self.load_albums_for_selected_artist_now();
        } else {
            self.pending_albums = SETTLE_TICKS;
        }
    }

    /// Show the selected album's songs, on the same terms.
    fn load_songs_for_selected_album(&mut self) {
        if self.songs_cached_for_selection() {
            self.load_songs_for_selected_album_now();
        } else {
            self.pending_songs = SETTLE_TICKS;
        }
    }

    /// Read the entries either side of the cursor in the background.
    ///
    /// Bounded to the immediate neighbours: stepping is the common move, and
    /// a cached listing renders with no settle delay at all. Unlike indexing
    /// the whole library, this never reads more than a few directories, and
    /// only ones the cursor is about to reach.
    fn start_prefetch(&mut self) {
        if self.prefetch_worker.busy() {
            return;
        }

        let artists = Self::neighbours(&self.artists, &self.albums_cache);
        let albums = Self::neighbours(&self.albums, &self.songs_cache);
        if artists.is_empty() && albums.is_empty() {
            return;
        }

        tuigreat::debug!(
            "prefetch {} artist dirs, {} album dirs",
            artists.len(),
            albums.len()
        );
        self.prefetch_worker.spawn(move || Prefetch {
            albums: artists
                .into_iter()
                .map(|path| {
                    let listing = scan_albums_in_artist(&path);
                    (path, listing)
                })
                .collect(),
            songs: albums
                .into_iter()
                .map(|path| {
                    let album = Album {
                        name: String::new(),
                        path: path.clone(),
                    };
                    (path, scan_songs(&album))
                })
                .collect(),
        });
    }

    /// Paths either side of the selection that are not cached yet.
    fn neighbours<T, V>(list: &SelectableList<T>, cache: &HashMap<PathBuf, V>) -> Vec<PathBuf>
    where
        T: HasPath,
    {
        let Some(index) = list.selected_index() else {
            return Vec::new();
        };
        let items = list.items();

        [index.checked_sub(1), index.checked_add(1)]
            .into_iter()
            .flatten()
            .filter_map(|i| items.get(i))
            .map(HasPath::path)
            .filter(|path| !cache.contains_key(*path))
            .cloned()
            .collect()
    }

    /// Read whatever the settle delay is still holding back.
    ///
    /// Playback and queueing act on the current selection, so they cannot
    /// wait: pressing Enter within the delay would otherwise act on the
    /// previously selected album.
    fn flush_pending_loads(&mut self) {
        if self.pending_albums > 0 {
            self.pending_albums = 0;
            self.load_albums_for_selected_artist_now();
            self.pending_songs = 0;
            self.load_songs_for_selected_album_now();
        } else if self.pending_songs > 0 {
            self.pending_songs = 0;
            self.load_songs_for_selected_album_now();
        }
    }

    /// Count down the settle delay, reading once it expires.
    fn advance_pending_loads(&mut self) {
        if self.pending_albums > 0 {
            self.pending_albums -= 1;
            if self.pending_albums == 0 {
                self.load_albums_for_selected_artist_now();
                self.pending_songs = 0;
                self.load_songs_for_selected_album_now();
                self.start_prefetch();
            }
        } else if self.pending_songs > 0 {
            self.pending_songs -= 1;
            if self.pending_songs == 0 {
                self.load_songs_for_selected_album_now();
                self.start_prefetch();
            }
        }
    }

    fn load_albums_for_selected_artist_now(&mut self) {
        let Some((path, name)) = self
            .artists
            .selected()
            .map(|a| (a.path.clone(), a.name.clone()))
        else {
            self.albums.set_items(vec![]);
            return;
        };

        let albums = if let Some(cached) = self.albums_cache.get(&path) {
            cached.clone()
        } else {
            let scanned = scan_albums_in_artist(&path);
            self.albums_cache.insert(path, scanned.clone());
            scanned
        };

        let count = albums.len();
        self.albums.set_items(albums);
        self.status = format!(" {count} albums by {name}");
    }

    fn load_songs_for_selected_album_now(&mut self) {
        let Some(album) = self.albums.selected().cloned() else {
            self.songs.set_items(vec![]);
            return;
        };

        let songs = if let Some(cached) = self.songs_cache.get(&album.path) {
            cached.clone()
        } else {
            let scanned = scan_songs(&album);
            self.songs_cache.insert(album.path.clone(), scanned.clone());
            scanned
        };

        let count = songs.len();
        self.songs.set_items(songs);
        self.status = format!(" {count} songs in {}", album.name);
    }

    /// A random index below `max`.
    ///
    /// Reading the clock for each pick gave correlated results when several
    /// were taken in quick succession -- shuffle takes three -- and modulo of
    /// a timestamp favours low indices. One xorshift chain, seeded once.
    fn simple_random(max: usize) -> usize {
        use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

        static STATE: AtomicU64 = AtomicU64::new(0);

        if max == 0 {
            return 0;
        }

        let mut x = STATE.load(AtomicOrdering::Relaxed);
        if x == 0 {
            // Seed from the clock once; zero would leave xorshift stuck.
            x = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0x2545_f491_4f6c_dd1d, |d| {
                    // Truncating the timestamp is fine; it is only a seed.
                    u64::try_from(d.as_nanos() & u128::from(u64::MAX))
                        .unwrap_or(0x2545_f491_4f6c_dd1d)
                })
                | 1;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        STATE.store(x, AtomicOrdering::Relaxed);

        let max = u64::try_from(max).unwrap_or(u64::MAX);
        usize::try_from(x % max).unwrap_or(0)
    }

    /// Play the currently selected album from the first (or random) song
    fn play_album(&mut self) {
        self.flush_pending_loads();
        self.load_songs_for_selected_album();
        if self.songs.items().is_empty() {
            return;
        }

        // Pick first song or random if shuffle enabled
        let idx = if self.playback.shuffle {
            Self::simple_random(self.songs.items().len())
        } else {
            0
        };

        self.songs.select(idx);
        self.play_selected();
    }

    /// Play the first album of the currently selected artist
    fn play_artist(&mut self) {
        self.flush_pending_loads();
        self.load_albums_for_selected_artist();
        if self.albums.items().is_empty() {
            return;
        }

        // Select first album
        self.albums.first();
        self.play_album();
    }

    /// Play the currently selected song. Returns true if playback started.
    fn play_selected(&mut self) -> bool {
        self.flush_pending_loads();
        if let Some(song) = self.songs.selected().cloned() {
            self.playing_artist = self.artists.selected().map(|a| a.name.clone());
            self.playing_album = self.albums.selected().map(|a| a.name.clone());
            self.play_song(&song)
        } else {
            false
        }
    }

    /// Open and decode an audio file, mapping any error to a display string.
    fn decode_song(path: &std::path::Path) -> Result<Decoder<BufReader<File>>, String> {
        /// Read this much of a track at a time.
        ///
        /// The default 8 KiB means a round trip every fraction of a second on
        /// a network mount, which is where the stutter comes from; a megabyte
        /// covers tens of seconds of audio per read.
        const READ_BUFFER: usize = 1 << 20;

        let file = File::open(path).map_err(|e| e.to_string())?;
        Decoder::new(BufReader::with_capacity(READ_BUFFER, file)).map_err(|e| e.to_string())
    }

    /// Start playing a song. Failures (missing/corrupt file, audio backend)
    /// are surfaced in the status bar and never abort the app.
    /// Returns true if playback started.
    fn play_song(&mut self, song: &Song) -> bool {
        // Remember the track even on failure so next/prev can skip past it
        self.playing_track = Some((song.name.clone(), song.path.clone()));

        let Some(handle) = self.stream_handle.clone() else {
            return false;
        };

        // Stop and drop current sink to free resources
        if let Some(old_sink) = self.sink.take() {
            old_sink.stop();
            drop(old_sink);
        }

        let source = match Self::decode_song(&song.path) {
            Ok(source) => source,
            Err(e) => {
                self.status = format!(" Failed to play: {e}");
                self.song_duration = None;
                self.start_time = None;
                self.update_mpris_state();
                return false;
            }
        };

        let sink = match Sink::try_new(&handle) {
            Ok(sink) => sink,
            Err(e) => {
                self.status = format!(" Failed to play: {e}");
                self.song_duration = None;
                self.start_time = None;
                self.update_mpris_state();
                return false;
            }
        };

        self.song_duration = source.total_duration();
        sink.append(source);
        sink.set_volume(self.volume_f32());
        sink.play();

        self.sink = Some(sink);
        self.playback.paused = false;
        self.start_time = Some(Instant::now());
        self.pause_duration = Duration::ZERO;
        self.status = format!(" Playing: {}", song.name);
        self.update_mpris_state();
        true
    }

    fn toggle_pause(&mut self) {
        if let Some(ref sink) = self.sink {
            if self.playback.paused {
                // Resuming - restart the timer from now
                sink.play();
                self.playback.paused = false;
                self.start_time = Some(Instant::now());
                self.status = " Playing".to_string();
            } else {
                // Pausing - accumulate elapsed time before pausing
                if let Some(start) = self.start_time {
                    self.pause_duration += start.elapsed();
                }
                sink.pause();
                self.playback.paused = true;
                self.status = " Paused".to_string();
            }
        }
        self.update_mpris_state();
    }

    fn stop(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.stop();
        }
        self.sink = None;
        self.playing_artist = None;
        self.playing_album = None;
        self.playing_track = None;
        self.playback.paused = false;
        self.start_time = None;
        self.song_duration = None;
        self.status = " Stopped".to_string();
        self.update_mpris_state();
    }

    /// Path of the track playback was last started for
    fn playing_path(&self) -> Option<&PathBuf> {
        self.playing_track.as_ref().map(|(_, path)| path)
    }

    fn update_mpris_state(&self) {
        let title = self
            .playing_track
            .as_ref()
            .map(|(name, _)| name.clone())
            .unwrap_or_default();

        self.mpris.update_state(MprisState {
            title,
            artist: self.playing_artist.clone().unwrap_or_default(),
            album: self.playing_album.clone().unwrap_or_default(),
            playing: self.sink.is_some() && !self.playback.paused,
            volume: f64::from(self.volume_pct) / 100.0,
        });
    }

    /// Get shuffle level based on current focus (used when enabling shuffle)
    fn focus_to_shuffle_level(&self) -> ShuffleLevel {
        match self.focus {
            0 => ShuffleLevel::All,    // Artists focused = shuffle all
            1 => ShuffleLevel::Artist, // Albums focused = shuffle artist
            _ => ShuffleLevel::Album,  // Songs focused = shuffle album
        }
    }

    /// Play the next song. Returns true if playback started.
    ///
    /// Anything queued plays first; the library order resumes once the queue
    /// drains, so queueing never loses your place.
    fn next_song(&mut self) -> bool {
        self.flush_pending_loads();
        if let Some(song) = self.queue_take_next() {
            return self.play_song(&song);
        }
        if self.playback.shuffle {
            match self.playback.shuffle_level {
                ShuffleLevel::Album => self.next_song_shuffle_album(),
                ShuffleLevel::Artist => self.next_song_shuffle_artist(),
                ShuffleLevel::All => self.next_song_shuffle_all(),
            }
        } else {
            self.next_song_sequential()
        }
    }

    fn next_song_sequential(&mut self) -> bool {
        let len = self.songs.items().len();
        if len == 0 {
            self.playback.auto_play = false;
            self.status = " No songs available".to_string();
            return false;
        }
        // Find current song by path, not stale index
        let current_idx = self
            .playing_path()
            .and_then(|p| self.songs.items().iter().position(|s| &s.path == p));
        let next_idx = match current_idx {
            Some(idx) => (idx + 1) % len,
            None => 0,
        };
        self.songs.select(next_idx);
        self.play_selected()
    }

    fn next_song_shuffle_album(&mut self) -> bool {
        let len = self.songs.items().len();
        if len == 0 {
            self.playback.auto_play = false;
            self.status = " No songs available".to_string();
            return false;
        }
        // Find current song by path to avoid repeating
        let current_idx = self
            .playing_path()
            .and_then(|p| self.songs.items().iter().position(|s| &s.path == p));
        let next_idx = if len == 1 {
            0
        } else {
            let mut candidate = Self::simple_random(len);
            if Some(candidate) == current_idx {
                candidate = (candidate + 1) % len;
            }
            candidate
        };
        self.songs.select(next_idx);
        self.play_selected()
    }

    fn next_song_shuffle_artist(&mut self) -> bool {
        if self.artists.selected().is_none() {
            return self.next_song_shuffle_album(); // Fallback
        }

        // Reading every album of the artist, and every song in each, to pick
        // one track stalled the interface on each track change. The cached
        // loaders read at most two directories.
        self.load_albums_for_selected_artist_now();
        self.play_random_from_random_album()
    }

    /// Pick a random album from those in hand, then a random song from it.
    ///
    /// Uniform over albums rather than over songs, so a short album is as
    /// likely as a long one. That is the price of not walking the tree.
    fn play_random_from_random_album(&mut self) -> bool {
        let albums = self.albums.items().len();
        if albums == 0 {
            return false;
        }
        self.albums.select(Self::simple_random(albums));
        self.load_songs_for_selected_album_now();

        let songs = self.songs.items().len();
        if songs == 0 {
            self.playback.auto_play = false;
            self.status = " No songs available".to_string();
            return false;
        }

        let mut song = Self::simple_random(songs);
        // Avoid repeating the track that just finished.
        if songs > 1
            && self
                .songs
                .items()
                .get(song)
                .is_some_and(|s| Some(&s.path) == self.playing_path())
        {
            song = (song + 1) % songs;
        }
        self.songs.select(song);
        self.play_selected()
    }

    fn next_song_shuffle_all(&mut self) -> bool {
        if self.music_root.is_none() {
            return self.next_song_shuffle_album(); // Fallback
        }

        // Walk down the lists already in hand rather than the whole tree:
        // reading every directory in the library to pick one song froze the
        // interface for as long as the mount took to answer, on every track.
        if self.has_artists {
            let artists = self.artists.items().len();
            if artists == 0 {
                return false;
            }
            let mut artist = Self::simple_random(artists);
            // Prefer moving on from the artist currently playing.
            if artists > 1 && Some(artist) == self.artists.selected_index() {
                artist = (artist + 1) % artists;
            }
            self.artists.select(artist);
            self.load_albums_for_selected_artist_now();
        }

        self.play_random_from_random_album()
    }

    fn prev_song(&mut self) -> bool {
        self.flush_pending_loads();
        if self.playback.shuffle {
            // In shuffle mode, "previous" plays another random song from the same scope
            match self.playback.shuffle_level {
                ShuffleLevel::Album => self.prev_song_shuffle_album(),
                ShuffleLevel::Artist => self.next_song_shuffle_artist(),
                ShuffleLevel::All => self.next_song_shuffle_all(),
            }
        } else {
            self.prev_song_sequential()
        }
    }

    fn prev_song_sequential(&mut self) -> bool {
        let len = self.songs.items().len();
        if len == 0 {
            self.playback.auto_play = false;
            self.status = " No songs available".to_string();
            return false;
        }
        // Find current song by path, not stale index
        let current_idx = self
            .playing_path()
            .and_then(|p| self.songs.items().iter().position(|s| &s.path == p));
        let prev_idx = match current_idx {
            Some(idx) => {
                if idx == 0 {
                    len - 1
                } else {
                    idx - 1
                }
            }
            None => 0,
        };
        self.songs.select(prev_idx);
        self.play_selected()
    }

    fn prev_song_shuffle_album(&mut self) -> bool {
        let len = self.songs.items().len();
        if len == 0 {
            self.playback.auto_play = false;
            self.status = " No songs available".to_string();
            return false;
        }
        // Find current song by path to avoid repeating
        let current_idx = self
            .playing_path()
            .and_then(|p| self.songs.items().iter().position(|s| &s.path == p));
        let prev_idx = if len == 1 {
            0
        } else {
            let mut candidate = Self::simple_random(len);
            if Some(candidate) == current_idx {
                candidate = (candidate + 1) % len;
            }
            candidate
        };
        self.songs.select(prev_idx);
        self.play_selected()
    }

    /// Get volume as f32 (0.0-1.0) for audio sink
    fn volume_f32(&self) -> f32 {
        if self.muted {
            return 0.0;
        }
        f32::from(self.volume_pct) / 100.0
    }

    /// `m` mutes in every other tool in the suite, so it mutes here too;
    /// pausing is Space.
    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.volume_f32());
        }
        self.status = if self.muted {
            " Muted".to_string()
        } else {
            format!(" Volume: {}%", self.volume_percent())
        };
    }

    /// Position within the playing track.
    ///
    /// `pause_duration` accumulates the previous play segments; `start_time`
    /// marks when the current one began, and is reset on resume.
    fn elapsed(&self) -> Duration {
        if self.playback.paused {
            self.pause_duration
        } else if let Some(start) = self.start_time {
            self.pause_duration + start.elapsed()
        } else {
            Duration::ZERO
        }
    }

    /// Move within the playing track. Long tracks are unusable without it.
    fn seek(&mut self, forward: bool) {
        const STEP: Duration = Duration::from_secs(10);

        let Some(sink) = self.sink.as_ref() else {
            self.status = " Nothing playing".to_string();
            return;
        };

        let current = self.elapsed();
        let mut target = if forward {
            current.saturating_add(STEP)
        } else {
            current.saturating_sub(STEP)
        };
        // Seeking to the very end would just stop playback
        if let Some(total) = self.song_duration {
            target = target.min(total.saturating_sub(Duration::from_secs(1)));
        }

        match sink.try_seek(target) {
            Ok(()) => {
                // Re-base the progress clock on the new position
                self.pause_duration = target;
                self.start_time = Some(Instant::now());
                self.status = format!(" Seek: {}", Self::format_duration(target));
            }
            Err(e) => self.status = format!(" Seek not supported: {e}"),
        }
    }

    /// Append tracks to the queue.
    fn queue_extend(&mut self, songs: Vec<Song>) {
        let mut items = self.queue.items().to_vec();
        items.extend(songs);
        self.queue.set_items(items);
    }

    /// Take the next queued track, if any.
    fn queue_take_next(&mut self) -> Option<Song> {
        let mut items = self.queue.items().to_vec();
        if items.is_empty() {
            return None;
        }
        let next = items.remove(0);
        self.queue.set_items(items);
        Some(next)
    }

    /// Drop the highlighted track from the queue.
    fn queue_remove_selected(&mut self) {
        let Some(index) = self.queue.selected_index() else {
            return;
        };
        let mut items = self.queue.items().to_vec();
        if index >= items.len() {
            return;
        }
        let removed = items.remove(index);
        self.queue.set_items(items);
        self.status = format!(" Removed {} from queue", removed.name);
    }

    /// Queue the selected song, or every song of the selected album.
    fn enqueue_selected(&mut self) {
        self.flush_pending_loads();
        let added = if self.focus == 2 {
            match self.songs.selected().cloned() {
                Some(song) => {
                    let name = song.name.clone();
                    self.queue_extend(vec![song]);
                    Some(name)
                }
                None => None,
            }
        } else if let Some(album) = self.albums.selected() {
            let name = album.name.clone();
            let songs = scan_songs(album);
            if songs.is_empty() {
                None
            } else {
                self.queue_extend(songs);
                Some(name)
            }
        } else {
            None
        };

        self.status = match added {
            Some(name) => format!(" Queued {} ({} in queue)", name, self.queue.items().len()),
            None => " Nothing to queue".to_string(),
        };
    }

    /// Get volume as percentage (0-100)
    fn volume_percent(&self) -> u32 {
        u32::from(self.volume_pct)
    }

    fn volume_up(&mut self) {
        self.volume_pct = self.volume_pct.saturating_add(5).min(100);
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.volume_f32());
        }
        let pct = self.volume_percent();
        self.status = format!(" Volume: {pct}%");
    }

    fn volume_down(&mut self) {
        self.volume_pct = self.volume_pct.saturating_sub(5);
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.volume_f32());
        }
        let pct = self.volume_percent();
        self.status = format!(" Volume: {pct}%");
    }

    fn jump_to_playing(&mut self) {
        // Jump to artist
        if let Some(ref artist_name) = self.playing_artist
            && let Some(idx) = self
                .artists
                .items()
                .iter()
                .position(|a| &a.name == artist_name)
        {
            self.artists.select(idx);
            self.load_albums_for_selected_artist();
        }

        // Jump to album
        if let Some(ref album_name) = self.playing_album
            && let Some(idx) = self
                .albums
                .items()
                .iter()
                .position(|a| &a.name == album_name)
        {
            self.albums.select(idx);
            self.load_songs_for_selected_album();
        }

        // Jump to song by path (more reliable after shuffle changes context)
        if let Some(idx) = self
            .playing_path()
            .and_then(|p| self.songs.items().iter().position(|s| &s.path == p))
        {
            self.songs.select(idx);
        }

        self.status = " Jumped to playing".to_string();
    }

    fn current_tab(&self) -> usize {
        self.tabs.selected()
    }

    fn format_duration(d: Duration) -> String {
        let secs = d.as_secs();
        let mins = secs / 60;
        let secs = secs % 60;
        format!("{mins}:{secs:02}")
    }

    fn now_playing_info(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();

        if let Some(ref artist) = self.playing_artist {
            lines.push(Line::from(format!("Artist: {artist}")));
        }

        if let Some(ref album) = self.playing_album {
            lines.push(Line::from(format!("Album: {album}")));
        }

        if let Some((name, _)) = &self.playing_track {
            lines.push(Line::from(format!("Song: {name}")));
        } else {
            lines.push(Line::from("No song playing"));
        }

        let elapsed = self.elapsed();

        if elapsed > Duration::ZERO || self.song_duration.is_some() {
            let elapsed_str = Self::format_duration(elapsed);
            let time_str = if let Some(total) = self.song_duration {
                let total_str = Self::format_duration(total);
                format!("Time: {elapsed_str} / {total_str}")
            } else {
                format!("Time: {elapsed_str}")
            };
            lines.push(Line::from(time_str));
        }

        let state = if self.playback.paused {
            "Paused"
        } else if self.sink.is_some() {
            "Playing"
        } else {
            "Stopped"
        };
        lines.push(Line::from(format!("State: {state}")));
        let pct = self.volume_percent();
        if self.muted {
            lines.push(Line::from(format!("Volume: {pct}% (muted)")));
        } else {
            lines.push(Line::from(format!("Volume: {pct}%")));
        }

        // The queue has its own tab; a count is enough here.
        let queued = self.queue.items().len();
        if queued > 0 {
            lines.push(Line::from(String::new()));
            lines.push(Line::from(format!("Queued: {queued}")));
        }

        lines
    }

    /// Get the minimum focus level (0 if `has_artists`, 1 otherwise)
    fn min_focus(&self) -> usize {
        usize::from(!self.has_artists)
    }

    /// Start search on focused list
    fn start_search(&mut self, direction: SearchDirection) {
        match self.focus {
            0 => self.artists.start_search(direction),
            1 => self.albums.start_search(direction),
            _ => self.songs.start_search(direction),
        }
        self.ui_mode = UiMode::Search;
    }

    /// Push character to search on focused list
    fn search_push(&mut self, c: char) {
        match self.focus {
            0 => {
                self.artists.search_push(c);
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.search_push(c);
                self.load_songs_for_selected_album();
            }
            _ => self.songs.search_push(c),
        }
    }

    /// Pop character from search on focused list
    fn search_pop(&mut self) {
        match self.focus {
            0 => self.artists.search_pop(),
            1 => self.albums.search_pop(),
            _ => self.songs.search_pop(),
        }
    }

    /// Get search query from focused list
    fn focused_search_query(&self) -> &str {
        match self.focus {
            0 => self.artists.search_query(),
            1 => self.albums.search_query(),
            _ => self.songs.search_query(),
        }
    }

    /// Get match info from focused list
    fn focused_match_info(&self) -> Option<(usize, usize)> {
        match self.focus {
            0 => self.artists.match_info(),
            1 => self.albums.match_info(),
            _ => self.songs.match_info(),
        }
    }

    /// Clear search on focused list
    fn clear_search(&mut self) {
        match self.focus {
            0 => self.artists.clear_search(),
            1 => self.albums.clear_search(),
            _ => self.songs.clear_search(),
        }
        self.ui_mode = UiMode::Normal;
    }

    /// Next match on focused list
    fn next_match(&mut self) {
        match self.focus {
            0 => {
                self.artists.next_match();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.next_match();
                self.load_songs_for_selected_album();
            }
            _ => {
                self.songs.next_match();
            }
        }
    }

    /// Previous match on focused list
    fn prev_match(&mut self) {
        match self.focus {
            0 => {
                self.artists.prev_match();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.prev_match();
                self.load_songs_for_selected_album();
            }
            _ => {
                self.songs.prev_match();
            }
        }
    }

    /// Half page down on focused list
    fn half_page_down(&mut self) {
        match self.focus {
            0 => {
                self.artists.half_page_down();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.half_page_down();
                self.load_songs_for_selected_album();
            }
            _ => self.songs.half_page_down(),
        }
    }

    /// Half page up on focused list
    fn half_page_up(&mut self) {
        match self.focus {
            0 => {
                self.artists.half_page_up();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.half_page_up();
                self.load_songs_for_selected_album();
            }
            _ => self.songs.half_page_up(),
        }
    }

    /// Full page down on focused list
    fn full_page_down(&mut self) {
        match self.focus {
            0 => {
                self.artists.page_down();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.page_down();
                self.load_songs_for_selected_album();
            }
            _ => self.songs.page_down(),
        }
    }

    /// Full page up on focused list
    fn full_page_up(&mut self) {
        match self.focus {
            0 => {
                self.artists.page_up();
                self.load_albums_for_selected_artist();
                self.load_songs_for_selected_album();
            }
            1 => {
                self.albums.page_up();
                self.load_songs_for_selected_album();
            }
            _ => self.songs.page_up(),
        }
    }

    /// Yank selected item to clipboard
    fn yank_selected(&mut self) {
        let text = match self.focus {
            0 => self.artists.selected().map(|a| a.name.clone()),
            1 => self.albums.selected().map(|a| a.name.clone()),
            _ => self.songs.selected().map(|s| s.name.clone()),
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

    /// Render the library tab (artists/albums/songs)
    fn render_library_tab(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let content_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(area);

        let playing_artist_idx = self
            .playing_artist
            .as_ref()
            .and_then(|name| self.artists.items().iter().position(|a| &a.name == name));
        let playing_album_idx = self
            .playing_album
            .as_ref()
            .and_then(|name| self.albums.items().iter().position(|a| &a.name == name));

        // Show the focused level beside the one it opens into: artists with
        // their albums, then albums with their songs. Landing on a list means
        // seeing what it contains.
        if self.has_artists && self.focus == 0 {
            self.artists.render_with_marker(
                frame,
                content_chunks[0],
                " Artists ",
                &self.theme,
                self.focus == 0,
                playing_artist_idx,
            );
            self.albums.render_with_marker(
                frame,
                content_chunks[1],
                " Albums ",
                &self.theme,
                self.focus == 1,
                playing_album_idx,
            );
        } else {
            // Look up playing song by path for accurate marker
            let playing_song_idx = self
                .playing_path()
                .and_then(|path| self.songs.items().iter().position(|s| &s.path == path));
            self.albums.render_with_marker(
                frame,
                content_chunks[0],
                " Albums ",
                &self.theme,
                self.focus == 1,
                playing_album_idx,
            );
            self.songs.render_with_marker(
                frame,
                content_chunks[1],
                " Songs ",
                &self.theme,
                self.focus == 2,
                playing_song_idx,
            );
        }
    }

    /// Render the now playing tab
    fn render_now_playing_tab(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let info = self.now_playing_info();
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());
        let para = Paragraph::new(info).block(block);
        frame.render_widget(para, area);
    }

    /// Render the status bar with indicators
    fn render_status_bar(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let status_block = Block::default()
            .borders(Borders::ALL)
            .border_type(Theme::BORDER_TYPE)
            .border_style(self.theme.border());

        // volume_pct is 0-100, so vol_level is 0-10
        let vol_level = self.volume_pct / 10;
        let vol_bar = format!(
            "[{}{}]",
            "=".repeat(vol_level as usize),
            " ".repeat((10 - vol_level) as usize)
        );

        let shuffle_indicator = if self.playback.shuffle {
            format!("[SHF:{}]", self.playback.shuffle_level.short())
        } else {
            "[SHF:OFF]".to_string()
        };
        let shuffle_style = if self.playback.shuffle {
            self.theme.success()
        } else {
            self.theme.muted()
        };
        let auto_style = if self.playback.auto_play {
            self.theme.success()
        } else {
            self.theme.muted()
        };

        let status_style = StatusLevel::from_text(&self.status).style(&self.theme);
        let status_text = Line::from(vec![
            Span::raw(" "),
            Span::styled(shuffle_indicator, shuffle_style),
            Span::styled("[AUTO]", auto_style),
            Span::raw(vol_bar),
            Span::styled(self.status.clone(), status_style),
            Span::styled(self.scan_progress().unwrap_or_default(), self.theme.muted()),
        ]);
        let status = Paragraph::new(status_text).block(status_block);
        frame.render_widget(status, area);
    }

    /// Get title for search popup based on current focus
    fn search_popup_title(&self) -> &'static str {
        match self.focus {
            0 => " Search Artists ",
            1 => " Search Albums ",
            _ => " Search Songs ",
        }
    }

    /// Handle actions when in search mode
    fn handle_search_action(&mut self, action: Action) {
        match action {
            Action::Back => {
                if self.focused_search_query().is_empty() {
                    self.clear_search();
                } else {
                    self.search_pop();
                }
            }
            Action::Cancel | Action::Quit => self.clear_search(),
            Action::Select => {
                // Confirm search, exit search mode but keep matches
                self.ui_mode = UiMode::Normal;
                if let Some((cur, total)) = self.focused_match_info() {
                    self.status = format!(" Match {cur}/{total}");
                }
            }
            Action::Char(c) => self.search_push(c),
            _ => {}
        }
    }

    /// Handle actions when in path input mode. Returns false if should quit.
    fn handle_path_input_action(&mut self, action: Action) -> bool {
        // Ctrl+C quits the app even from the popup; Esc merely cancels
        if action == Action::Quit {
            return false;
        }
        match self.path_input.apply(action) {
            InputEvent::Submitted => {
                let path = self.path_input.value().to_string();
                self.load_directory(&path);
            }
            InputEvent::Cancelled => {
                // Nothing loaded yet: cancelling the prompt means quitting
                if self.albums.items().is_empty() {
                    return false;
                }
                self.ui_mode = UiMode::Normal;
            }
            InputEvent::Edited | InputEvent::Ignored => {}
        }
        true
    }

    /// Handle navigation actions (up/down/left/right/top/bottom)
    fn handle_navigation(&mut self, action: Action) {
        if self.current_tab() == 2 {
            match action {
                Action::Down => self.queue.next(),
                Action::Up => self.queue.previous(),
                Action::Top => self.queue.first(),
                Action::Bottom => self.queue.last(),
                Action::PageUp => self.queue.half_page_up(),
                Action::PageDown => self.queue.half_page_down(),
                Action::FullPageUp => self.queue.page_up(),
                Action::FullPageDown => self.queue.page_down(),
                _ => {}
            }
            return;
        }
        if self.current_tab() != 0 {
            return;
        }
        match action {
            Action::Down => match self.focus {
                0 => {
                    self.artists.next();
                    self.load_albums_for_selected_artist();
                    self.load_songs_for_selected_album();
                }
                1 => {
                    self.albums.next();
                    self.load_songs_for_selected_album();
                }
                2 => self.songs.next(),
                _ => {}
            },
            Action::Up => match self.focus {
                0 => {
                    self.artists.previous();
                    self.load_albums_for_selected_artist();
                    self.load_songs_for_selected_album();
                }
                1 => {
                    self.albums.previous();
                    self.load_songs_for_selected_album();
                }
                2 => self.songs.previous(),
                _ => {}
            },
            Action::Top => match self.focus {
                0 => {
                    self.artists.first();
                    self.load_albums_for_selected_artist();
                    self.load_songs_for_selected_album();
                }
                1 => {
                    self.albums.first();
                    self.load_songs_for_selected_album();
                }
                2 => self.songs.first(),
                _ => {}
            },
            Action::Bottom => match self.focus {
                0 => {
                    self.artists.last();
                    self.load_albums_for_selected_artist();
                    self.load_songs_for_selected_album();
                }
                1 => {
                    self.albums.last();
                    self.load_songs_for_selected_album();
                }
                2 => self.songs.last(),
                _ => {}
            },
            _ => {}
        }
    }

    /// Handle playback-related actions
    fn handle_playback_action(&mut self, action: Action) {
        match action {
            Action::Char(' ') => self.toggle_pause(),
            Action::Mute => self.toggle_mute(),
            Action::VolumeUp => self.volume_up(),
            Action::VolumeDown => self.volume_down(),
            Action::Char('s') => self.stop(),
            Action::Char('[') => self.seek(false),
            Action::Char(']') => self.seek(true),
            Action::Char('>') => {
                self.next_song();
            }
            Action::Char('<') => {
                self.prev_song();
            }
            Action::Char('a') => {
                self.playback.auto_play = !self.playback.auto_play;
                self.status = format!(
                    " Auto-play: {}",
                    if self.playback.auto_play { "ON" } else { "OFF" }
                );
            }
            Action::Char('S') => {
                self.playback.shuffle = !self.playback.shuffle;
                if self.playback.shuffle {
                    self.playback.shuffle_level = self.focus_to_shuffle_level();
                }
                self.status = format!(
                    " Shuffle: {}",
                    if self.playback.shuffle {
                        self.playback.shuffle_level.short()
                    } else {
                        "OFF"
                    }
                );
            }
            Action::Char('x') => {
                // Pick random from focused list and play
                match self.focus {
                    0 if !self.artists.items().is_empty() => {
                        let idx = Self::simple_random(self.artists.items().len());
                        self.artists.select(idx);
                        self.load_albums_for_selected_artist();
                        self.load_songs_for_selected_album();
                        self.play_selected();
                    }
                    1 if !self.albums.items().is_empty() => {
                        let idx = Self::simple_random(self.albums.items().len());
                        self.albums.select(idx);
                        self.load_songs_for_selected_album();
                        self.play_selected();
                    }
                    2 if !self.songs.items().is_empty() => {
                        let idx = Self::simple_random(self.songs.items().len());
                        self.songs.select(idx);
                        self.play_selected();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Advance auto-play to the next song, skipping unplayable tracks.
    /// Gives up after 5 consecutive failures.
    fn advance_auto_play(&mut self) {
        const MAX_SKIPS: u8 = 5;

        tuigreat::debug!(
            "track ended, advancing (shuffle {:?})",
            self.playback.shuffle_level
        );
        for _ in 0..MAX_SKIPS {
            if self.next_song() {
                return;
            }
            if !self.playback.auto_play {
                // No songs available; next_song already disabled auto-play
                return;
            }
        }
        self.status = " Auto-play stopped: 5 tracks failed to play".to_string();
    }

    /// Handle actions in normal mode. Returns false if the app should quit.
    fn handle_normal_action(&mut self, action: Action) -> bool {
        match action {
            Action::Quit => {
                self.stop();
                return false;
            }
            Action::Help => self.ui_mode = UiMode::Help,
            // Navigation
            Action::Down | Action::Up | Action::Top | Action::Bottom => {
                self.handle_navigation(action);
            }
            Action::Left => {
                if self.current_tab() == 0 && self.focus > self.min_focus() {
                    self.focus -= 1;
                } else {
                    self.tabs.previous();
                }
            }
            Action::Right => {
                if self.current_tab() == 0 && self.focus < 2 {
                    self.focus += 1;
                } else {
                    self.tabs.next();
                }
            }
            Action::NextTab => self.tabs.next(),
            Action::PrevTab => self.tabs.previous(),
            // Selection
            Action::Select if self.current_tab() == 0 => match self.focus {
                0 => self.play_artist(),
                1 => self.play_album(),
                2 => {
                    self.play_selected();
                }
                _ => {}
            },
            // Page navigation
            Action::PageUp => self.half_page_up(),
            Action::PageDown => self.half_page_down(),
            Action::FullPageUp => self.full_page_up(),
            Action::FullPageDown => self.full_page_down(),
            // Search
            Action::Search if self.current_tab() == 0 => {
                self.start_search(SearchDirection::Forward);
            }
            Action::SearchNext => self.next_match(),
            Action::SearchPrev => self.prev_match(),
            // Yank
            Action::Yank => self.yank_selected(),
            // Rescan library from disk
            Action::Refresh => self.rescan_library(),
            // Playback (delegate to helper)
            Action::Mute
            | Action::VolumeUp
            | Action::VolumeDown
            | Action::Char(' ' | '>' | '<' | 'a' | 'S' | 'x' | 's' | '[' | ']') => {
                self.handle_playback_action(action);
            }
            // Queue the selection
            Action::Char('e') if self.current_tab() == 0 => self.enqueue_selected(),
            // Queue tab: play or drop the highlighted track
            Action::Select if self.current_tab() == 2 => {
                if let Some(song) = self.queue.selected().cloned() {
                    let played = self.play_song(&song);
                    if played {
                        self.queue_remove_selected();
                        self.status = format!(" Playing: {}", song.name);
                    }
                }
            }
            Action::Delete if self.current_tab() == 2 => self.queue_remove_selected(),
            // Jump to char (vim-style f/F)
            Action::JumpTo if self.current_tab() == 0 => {
                self.ui_mode = UiMode::Jump { forward: true };
                self.status = " Jump to: ".to_string();
            }
            Action::JumpBack if self.current_tab() == 0 => {
                self.ui_mode = UiMode::Jump { forward: false };
                self.status = " Jump back to: ".to_string();
            }
            // Jump to playing
            Action::Char('\'') => self.jump_to_playing(),
            // Open directory picker, prefilled with the current music dir
            Action::Char('o') => {
                let current = self
                    .music_root
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.path_input.set_value(&current);
                self.ui_mode = UiMode::PathInput;
            }
            _ => {}
        }
        true
    }
}

impl App for MusicTui {
    fn title(&self) -> &'static str {
        "music-tui"
    }

    fn theme(&self) -> &Theme {
        &self.theme
    }

    fn input_mode(&self) -> bool {
        matches!(
            self.ui_mode,
            UiMode::PathInput | UiMode::Search | UiMode::Jump { .. }
        )
    }

    fn tick(&mut self) -> AppResult<()> {
        // Apply finished library scans first, so a scan started before a
        // popup opened still lands.
        for scan in self.scan_worker.poll() {
            self.apply_scan(scan);
        }

        self.abandon_stalled_scan();

        for batch in self.prefetch_worker.poll() {
            self.albums_cache.extend(batch.albums);
            self.songs_cache.extend(batch.songs);
        }
        self.advance_pending_loads();

        // Surface MPRIS thread failures in the status bar
        while let Ok(err) = self.mpris.err_rx.try_recv() {
            self.status = format!(" MPRIS unavailable: {err}");
        }

        // Handle MPRIS commands
        while let Ok(cmd) = self.mpris.cmd_rx.try_recv() {
            match cmd {
                MprisCommand::PlayPause => self.toggle_pause(),
                MprisCommand::Play => {
                    if self.playback.paused {
                        self.toggle_pause();
                    }
                }
                MprisCommand::Pause => {
                    if !self.playback.paused && self.playing_track.is_some() {
                        self.toggle_pause();
                    }
                }
                MprisCommand::Stop => self.stop(),
                MprisCommand::Next => {
                    self.next_song();
                }
                MprisCommand::Previous => {
                    self.prev_song();
                }
            }
        }

        // Advance when the track ends. A queued track plays even with
        // auto-play off: queueing is an explicit request for what comes next.
        if (self.playback.auto_play || !self.queue.items().is_empty())
            && self.playing_track.is_some()
            && !self.playback.paused
            && self.sink.as_ref().is_some_and(rodio::Sink::empty)
        {
            // Song finished, play next (skipping unplayable tracks)
            self.advance_auto_play();
        }
        Ok(())
    }

    fn handle_action(&mut self, action: Action) -> AppResult<bool> {
        // Jump mode - waiting for character
        if let UiMode::Jump { forward } = self.ui_mode {
            match action {
                Action::Char(c) => {
                    let found = match self.focus {
                        0 => self.artists.jump_to_char(c, forward),
                        1 => self.albums.jump_to_char(c, forward),
                        _ => self.songs.jump_to_char(c, forward),
                    };
                    if found {
                        // Load dependent data when artist/album changes
                        if self.focus == 0 {
                            self.load_albums_for_selected_artist();
                            self.load_songs_for_selected_album();
                        } else if self.focus == 1 {
                            self.load_songs_for_selected_album();
                        }
                        self.status = format!(" Jumped to '{c}'");
                    } else {
                        self.status = format!(" No match for '{c}'");
                    }
                }
                _ => {
                    self.status = " Jump cancelled".to_string();
                }
            }
            self.ui_mode = UiMode::Normal;
            return Ok(true);
        }

        // Search mode
        if self.ui_mode == UiMode::Search {
            self.handle_search_action(action);
            return Ok(true);
        }

        // Path input mode
        if self.ui_mode == UiMode::PathInput {
            return Ok(self.handle_path_input_action(action));
        }

        // Help mode
        if self.ui_mode == UiMode::Help {
            if matches!(
                action,
                Action::Help | Action::Back | Action::Cancel | Action::Quit
            ) {
                self.ui_mode = UiMode::Normal;
            }
            return Ok(true);
        }

        // Normal mode - dispatch to appropriate handlers
        Ok(self.handle_normal_action(action))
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
            0 => self.render_library_tab(frame, main_chunks[1]),
            1 => self.render_now_playing_tab(frame, main_chunks[1]),
            2 => self
                .queue
                .render(frame, main_chunks[1], " Queue ", &self.theme, true),
            _ => {}
        }

        // Status bar
        self.render_status_bar(frame, main_chunks[2]);

        let hints: &[(&str, &str)] = if self.current_tab() == 2 {
            &[
                ("Enter", "play now"),
                ("d", "remove"),
                ("Tab", "Library"),
                ("?", "help"),
            ]
        } else if self.current_tab() == 0 {
            &[
                ("Enter", "play"),
                ("e", "queue"),
                ("Space", "pause"),
                ("Tab", "Now Playing"),
                ("?", "help"),
            ]
        } else {
            &[
                ("Space", "pause"),
                ("[/]", "seek"),
                ("</>", "prev/next"),
                ("s", "stop"),
                ("Tab", "Library"),
                ("?", "help"),
            ]
        };
        Footer::render(frame, main_chunks[3], hints, &self.theme);

        // Popups based on UI mode
        match self.ui_mode {
            UiMode::Help => {
                let bindings = [
                    ("j/k", "Navigate"),
                    ("h/l", "Switch panel"),
                    ("Tab", "Next tab"),
                    ("g/G", "Top/Bottom"),
                    ("C-u/C-d", "Half page"),
                    ("C-b/C-f", "Full page"),
                    ("/", "Search"),
                    ("n/N", "Next/Prev match"),
                    ("y", "Yank (copy)"),
                    ("Enter", "Play"),
                    ("e", "Queue song/album"),
                    ("Queue tab", "Enter plays, d removes"),
                    ("Space", "Pause"),
                    ("m", "Mute"),
                    ("+/-", "Volume"),
                    ("[/]", "Seek -/+ 10s"),
                    ("</>", "Prev/Next song"),
                    ("f/F", "Jump to char"),
                    ("'", "Jump to playing"),
                    ("x", "Play random"),
                    ("r", "Rescan library"),
                    ("S", "Toggle shuffle"),
                    ("a", "Toggle auto-play"),
                    ("o", "Open directory"),
                    ("s", "Stop"),
                    ("Tab/S-Tab", "Next/Prev tab"),
                    ("C-l", "Redraw"),
                    ("q", "Quit"),
                    ("", ""),
                    ("[SHF:..]", "Shuffle scope: ART/ALB/SNG/OFF"),
                    ("[AUTO]", "Auto-play (bright=on, dim=off)"),
                ];
                HelpPopup::render(frame, &bindings, &self.theme);
            }
            UiMode::Search => SearchPopup::render(
                frame,
                self.search_popup_title(),
                self.focused_search_query(),
                self.focused_match_info(),
                &self.theme,
            ),
            UiMode::PathInput => self.path_input.render_popup(
                frame,
                " Music directory ",
                "[Enter] Confirm  [Ctrl+V] Paste  [Esc] Cancel",
                &self.theme,
            ),
            UiMode::Normal | UiMode::Jump { .. } => {}
        }
    }
}

/// Shown by `--help`; the shared handler prints the name and version.
const HELP: &str = "Music player with MPRIS support

USAGE:
    mustui [MUSIC_DIR]

ARGS:
    [MUSIC_DIR]    Path to music directory. Falls back to $MUSTUI_PATH,
                   $XDG_MUSIC_DIR, ~/Music, then asks for one.

OPTIONS:
    -h, --help       Print this help message
    -V, --version    Print the version
    --debug          Log what the run is doing to /tmp/mustui-debug.log
    --debug=FILE     Log to FILE instead";

/// Where to look when no directory was given.
///
/// `$MUSTUI_PATH` first, so a declaratively configured desktop can point it
/// anywhere, then the usual music directories. A default that does not exist
/// is skipped rather than reported as an error, leaving the path prompt.
fn default_music_dir() -> Option<String> {
    let candidates = env::var("MUSTUI_PATH")
        .into_iter()
        .chain(env::var("XDG_MUSIC_DIR"))
        .chain(env::var("HOME").map(|home| format!("{home}/Music")))
        .chain(env::var("HOME").map(|home| format!("{home}/music")));

    candidates
        .filter(|path| !path.is_empty())
        // These are all local paths, so the check cannot hang the way a
        // network mount can.
        .find(|path| Path::new(path).is_dir())
}

fn main() -> AppResult<()> {
    if !tuigreat::debug::handle_common_flags("mustui", env!("CARGO_PKG_VERSION"), HELP) {
        return Ok(());
    }
    tuigreat::debug!("mustui {} starting", env!("CARGO_PKG_VERSION"));

    // The flags are handled above; what remains is the optional directory.
    let (args, _) = mustui::take_debug_flag(env::args().collect());

    let dir = args.get(1).cloned().or_else(default_music_dir);

    let app = MusicTui::new(dir.as_deref())?;
    tuigreat::app::run(app)
}
