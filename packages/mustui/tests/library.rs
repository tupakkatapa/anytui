//! Library scanning tests.
//!
//! The scan is latency-bound on network filesystems (SFTP/NFS/SMB), where
//! every directory listing is a round trip. These tests pin down both the
//! classification behaviour and the number of listings it costs.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock};

use mustui::library::{DIR_READS, DirType, detect_dir_type, scan_music_dir};

/// `DIR_READS` is process-global, so tests that measure it must not run
/// concurrently with tests that also scan.
fn serialize() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A temporary directory removed on drop.
struct TempTree(PathBuf);

impl TempTree {
    fn new(tag: &str) -> Self {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("mustui-test-{tag}-{}-{unique}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp tree");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Create `dir` and put an empty file named `file` in it.
    fn add(&self, dir: &str, file: &str) {
        let dir = self.0.join(dir);
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(dir.join(file), b"").expect("write file");
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Build an artist/album/track hierarchy.
fn artist_library(tag: &str, artists: usize, albums: usize, tracks: usize) -> TempTree {
    let tree = TempTree::new(tag);
    for a in 0..artists {
        for b in 0..albums {
            for t in 0..tracks {
                tree.add(
                    &format!("Artist{a:03}/Album{b}"),
                    &format!("{t:02} track.mp3"),
                );
            }
        }
    }
    tree
}

#[test]
fn scanning_an_artist_library_costs_listings_proportional_to_artists() {
    let _guard = serialize();
    let artists = 30;
    let tree = artist_library("cost", artists, 3, 2);

    let before = DIR_READS.load(Ordering::Relaxed);
    let (found, _, has_artists) = scan_music_dir(tree.path());
    let listings = DIR_READS.load(Ordering::Relaxed) - before;

    assert!(has_artists, "expected an artist hierarchy");
    assert_eq!(found.len(), artists);

    // One listing for the root, then per artist: list the artist, then list
    // its first album to confirm the album holds audio. Anything materially
    // above that means the tree is being walked more than once, or album
    // contents are being enumerated to classify a directory -- both of which
    // turn a remote library into a multi-minute freeze.
    let budget = 2 * artists + 2;
    assert!(
        listings <= budget,
        "scan performed {listings} directory listings for {artists} artists, budget {budget}"
    );
}

#[test]
fn directory_with_audio_files_is_an_album() {
    let _guard = serialize();
    let tree = TempTree::new("album");
    tree.add(".", "01 track.flac");

    assert_eq!(detect_dir_type(tree.path()), DirType::Album);

    let (artists, albums, has_artists) = scan_music_dir(tree.path());
    assert!(artists.is_empty());
    assert_eq!(albums.len(), 1);
    assert!(!has_artists);
}

#[test]
fn directory_of_album_directories_has_no_artist_level() {
    let _guard = serialize();
    let tree = TempTree::new("flat");
    tree.add("Album A", "01 track.mp3");
    tree.add("Album B", "01 track.ogg");

    assert_eq!(detect_dir_type(tree.path()), DirType::ArtistOrLibrary);

    let (artists, albums, has_artists) = scan_music_dir(tree.path());
    assert!(artists.is_empty());
    assert_eq!(albums.len(), 2);
    assert!(!has_artists);
}

#[test]
fn directory_of_artist_directories_is_a_library() {
    let _guard = serialize();
    let tree = artist_library("library", 2, 2, 1);

    assert_eq!(detect_dir_type(tree.path()), DirType::Library);

    let (artists, albums, has_artists) = scan_music_dir(tree.path());
    assert_eq!(artists.len(), 2);
    assert!(albums.is_empty(), "albums load lazily per artist");
    assert!(has_artists);
    assert_eq!(artists[0].name, "Artist000");
}

#[test]
fn a_library_is_still_detected_when_a_plain_album_sits_alongside_artists() {
    let _guard = serialize();
    let tree = artist_library("mixed", 2, 1, 1);
    tree.add("Loose Album", "01 track.mp3");

    let (artists, _, has_artists) = scan_music_dir(tree.path());
    assert!(
        has_artists,
        "artist directories must win over a loose album"
    );
    assert_eq!(artists.len(), 2);
}

#[test]
fn directory_without_audio_is_empty() {
    let _guard = serialize();
    let tree = TempTree::new("empty");
    tree.add("Docs", "readme.txt");

    assert_eq!(detect_dir_type(tree.path()), DirType::Empty);

    let (artists, albums, _) = scan_music_dir(tree.path());
    assert!(artists.is_empty());
    assert!(albums.is_empty());
}

#[test]
fn a_missing_directory_scans_as_empty_instead_of_failing() {
    let _guard = serialize();
    let tree = TempTree::new("missing");
    let absent = tree.path().join("nope");

    let (artists, albums, _) = scan_music_dir(&absent);
    assert!(artists.is_empty());
    assert!(albums.is_empty());
}

#[cfg(unix)]
#[test]
fn symlinked_album_directories_are_followed() {
    let _guard = serialize();
    let real = TempTree::new("symlink-target");
    real.add("Album", "01 track.mp3");

    let tree = TempTree::new("symlink");
    std::os::unix::fs::symlink(real.path().join("Album"), tree.path().join("Linked Album"))
        .expect("create symlink");

    let (_, albums, _) = scan_music_dir(tree.path());
    assert_eq!(
        albums.len(),
        1,
        "a symlink pointing at an album directory must still be listed"
    );
}

#[test]
fn an_album_holding_disc_subdirectories_is_still_found() {
    let _guard = serialize();
    let tree = TempTree::new("discs");
    tree.add("Artist/Album/Disc 1", "01 track.mp3");
    tree.add("Artist/Album/Disc 2", "01 track.mp3");

    // The album itself holds no audio, only discs that do, so the artist
    // reads as an artist and the album as its album.
    let (artists, _, has_artists) = scan_music_dir(tree.path());
    assert!(has_artists);
    assert_eq!(artists.len(), 1);
}

#[test]
fn a_file_that_is_not_audio_does_not_make_a_directory_an_album() {
    let _guard = serialize();
    let tree = TempTree::new("covers");
    tree.add("Album A", "cover.jpg");
    tree.add("Album A", "notes.txt");

    let (artists, albums, _) = scan_music_dir(tree.path());
    assert!(artists.is_empty());
    assert!(albums.is_empty(), "artwork alone is not an album");
}

#[test]
fn extensions_are_matched_regardless_of_case() {
    let _guard = serialize();
    let tree = TempTree::new("case");
    tree.add(".", "01 TRACK.FLAC");

    let (_, albums, _) = scan_music_dir(tree.path());
    assert_eq!(albums.len(), 1);
}

#[test]
fn scanning_stays_within_budget_when_run_concurrently() {
    // Concurrency changes when the reads happen, not how many.
    let _guard = serialize();
    let artists = 40;
    let tree = artist_library("concurrent", artists, 4, 3);

    let before = DIR_READS.load(Ordering::Relaxed);
    let (found, _, _) = scan_music_dir(tree.path());
    let listings = DIR_READS.load(Ordering::Relaxed) - before;

    assert_eq!(found.len(), artists);
    assert!(
        listings <= 2 * artists + 2,
        "{listings} listings for {artists} artists"
    );
}

#[test]
fn album_listings_for_one_artist_are_complete() {
    let _guard = serialize();
    let tree = artist_library("albums", 1, 5, 2);
    let (artists, _, _) = scan_music_dir(tree.path());

    let albums = mustui::library::scan_albums_in_artist(&artists[0].path);
    assert_eq!(albums.len(), 5);
    // Ordering must be stable, since the concurrent probe returns out of order.
    let names: Vec<&str> = albums.iter().map(|a| a.name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "albums must come back sorted");
}
