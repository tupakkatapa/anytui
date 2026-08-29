//! Music library scanning and data types.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

#[derive(Clone)]
pub struct Artist {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct Album {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct Song {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DirType {
    /// Directory contains audio files directly (it's an album)
    Album,
    /// Directory contains album directories (artist or flat library)
    ArtistOrLibrary,
    /// Directory contains artist directories which contain albums
    Library,
    /// No audio files found
    Empty,
}

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac"];

/// Count of directory listings performed since process start.
///
/// Every listing is one round trip on a network filesystem (SFTP/NFS/SMB),
/// where the scan is latency-bound rather than CPU-bound. Tests assert this
/// stays proportional to the number of artists, not to the size of the tree.
pub static DIR_READS: AtomicUsize = AtomicUsize::new(0);

/// A single directory entry, with symlinks resolved to whether they point at
/// a directory.
struct Entry {
    path: PathBuf,
    is_dir: bool,
    is_symlink: bool,
}

/// List a directory once.
///
/// The entry type reported by `readdir` is used directly, so ordinary entries
/// cost no extra syscall; only symlinks fall back to a `stat`. The previous
/// `path.is_dir()`/`path.is_file()` calls each cost a separate round trip per
/// entry, which dominated the scan on network filesystems.
fn list_dir(dir: &Path) -> Vec<Entry> {
    DIR_READS.fetch_add(1, Ordering::Relaxed);
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let (is_dir, is_symlink) = match entry.file_type() {
                // A symlink's target type is not in the directory listing;
                // resolve it (one stat) so symlinked albums still work.
                Ok(ft) if ft.is_symlink() => (path.is_dir(), true),
                Ok(ft) => (ft.is_dir(), false),
                Err(_) => (path.is_dir(), false),
            };
            Entry {
                path,
                is_dir,
                is_symlink,
            }
        })
        .collect()
}

/// Whether a path has a recognised audio extension.
fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

/// Expand tilde in paths to home directory.
#[must_use]
pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if path == "~"
        && let Ok(home) = env::var("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(path)
}

/// How many directories to read at once.
///
/// Scanning a network mount is latency-bound: the time goes on waiting for
/// round trips, not on CPU or bandwidth. Issuing many at a time is therefore
/// the whole difference between a scan that takes a minute and one that takes
/// a few seconds.
const SCAN_CONCURRENCY: usize = 32;

/// Apply `f` to every path, several at a time, preserving order.
fn map_concurrently<T, F>(paths: &[PathBuf], f: F) -> Vec<T>
where
    T: Send,
    F: Fn(&Path) -> T + Sync,
{
    // Not worth a thread for a handful of entries.
    if paths.len() < 2 {
        return paths.iter().map(|p| f(p)).collect();
    }

    let chunk = paths.len().div_ceil(SCAN_CONCURRENCY).max(1);
    let f = &f;

    thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|chunk| scope.spawn(move || chunk.iter().map(|p| f(p)).collect::<Vec<T>>()))
            .collect();

        handles
            .into_iter()
            .flat_map(|handle| {
                // A panicking chunk must not take the scan down, but losing
                // directories silently would look like an empty library.
                handle.join().unwrap_or_else(|_| {
                    tuigreat::debug!("scan: a directory batch panicked and was skipped");
                    Vec::new()
                })
            })
            .collect()
    })
}

/// What a subdirectory of the music root turned out to be.
enum SubKind {
    /// Holds audio files directly.
    Album,
    /// Holds at least one album directory.
    Artist,
    /// Holds no audio at any level we look at.
    Neither,
}

/// Classify one subdirectory, listing it exactly once.
///
/// Finding a single album is enough to call the directory an artist, so the
/// remaining albums are never listed here -- they are loaded on demand when
/// the artist is selected.
fn classify_subdir(dir: &Path) -> SubKind {
    let entries = list_dir(dir);

    if entries.iter().any(|e| !e.is_dir && is_audio_file(&e.path)) {
        return SubKind::Album;
    }
    for entry in entries.iter().filter(|e| e.is_dir) {
        if has_direct_audio_files(&entry.path) {
            return SubKind::Artist;
        }
    }
    // Nothing one level down, but a multi-disc album keeps its tracks in
    // "Disc 1" and friends, so the audio sits one level further. Only reached
    // when the cheap check found nothing, so ordinary libraries never pay for
    // it.
    for entry in entries.iter().filter(|e| e.is_dir) {
        if holds_audio_below(&entry.path) {
            return SubKind::Artist;
        }
    }
    SubKind::Neither
}

/// Whether any subdirectory of `dir` holds audio directly.
fn holds_audio_below(dir: &Path) -> bool {
    list_dir(dir)
        .into_iter()
        .any(|entry| entry.is_dir && has_direct_audio_files(&entry.path))
}

/// Classify `dir` and collect its children in a single pass over the tree.
///
/// Cost is one listing for `dir` plus two per subdirectory, independent of how
/// many albums or tracks the library holds. That bound is what keeps a library
/// on a network mount openable.
fn scan(dir: &Path) -> (DirType, Vec<Artist>, Vec<Album>) {
    let entries = list_dir(dir);

    // Audio sitting directly here means this directory is itself an album.
    if entries.iter().any(|e| !e.is_dir && is_audio_file(&e.path)) {
        let album = Album {
            name: dir_name(dir),
            path: dir.to_path_buf(),
        };
        return (DirType::Album, vec![], vec![album]);
    }

    let subdirs: Vec<PathBuf> = entries
        .into_iter()
        .filter(|e| e.is_dir)
        .map(|e| e.path)
        .collect();
    let kinds = map_concurrently(&subdirs, classify_subdir);

    let mut artists = Vec::new();
    let mut albums = Vec::new();

    for (path, kind) in subdirs.into_iter().zip(kinds) {
        let name = dir_name(&path);
        match kind {
            SubKind::Album => albums.push(Album { name, path }),
            SubKind::Artist => artists.push(Artist { name, path }),
            SubKind::Neither => {}
        }
    }

    // An artist level anywhere makes this a library; loose albums beside the
    // artists are reached by browsing into them.
    if artists.is_empty() {
        if albums.is_empty() {
            (DirType::Empty, vec![], vec![])
        } else {
            albums.sort_by(|a, b| a.name.cmp(&b.name));
            (DirType::ArtistOrLibrary, vec![], albums)
        }
    } else {
        artists.sort_by(|a, b| a.name.cmp(&b.name));
        // Albums are loaded when an artist is selected.
        (DirType::Library, artists, vec![])
    }
}

/// The directory's own name, for display.
fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string()
}

/// Detect what type of directory this is based on where audio files are.
#[must_use]
pub fn detect_dir_type(dir: &Path) -> DirType {
    scan(dir).0
}

/// Check if directory has audio files directly (not in subdirs).
#[must_use]
pub fn has_direct_audio_files(dir: &Path) -> bool {
    list_dir(dir)
        .iter()
        .any(|entry| !entry.is_dir && is_audio_file(&entry.path))
}

/// Scan directory and return (artists, albums, `has_artists`).
#[must_use]
pub fn scan_music_dir(dir: &Path) -> (Vec<Artist>, Vec<Album>, bool) {
    let (dir_type, artists, albums) = scan(dir);
    (artists, albums, dir_type == DirType::Library)
}

/// Scan albums within an artist directory.
#[must_use]
pub fn scan_albums_in_artist(artist_path: &Path) -> Vec<Album> {
    let mut albums = Vec::new();

    let subdirs: Vec<PathBuf> = list_dir(artist_path)
        .into_iter()
        .filter(|e| e.is_dir)
        .map(|e| e.path)
        .collect();
    // An album is a directory with tracks in it, or one whose discs have them.
    let holds_audio = map_concurrently(&subdirs, |dir| {
        has_direct_audio_files(dir) || holds_audio_below(dir)
    });

    for (path, holds_audio) in subdirs.into_iter().zip(holds_audio) {
        if holds_audio {
            albums.push(Album {
                name: dir_name(&path),
                path,
            });
        }
    }

    albums.sort_by(|a, b| a.name.cmp(&b.name));
    albums
}

/// Scan songs in an album directory.
#[must_use]
pub fn scan_songs(album: &Album) -> Vec<Song> {
    let mut songs = Vec::new();
    let mut visited = HashSet::new();
    scan_songs_recursive(&album.path, &mut songs, &mut visited);
    songs.sort_by(|a, b| a.name.cmp(&b.name));
    songs
}

/// Recursively scan for songs in a directory.
pub fn scan_songs_recursive<S: BuildHasher>(
    dir: &Path,
    songs: &mut Vec<Song>,
    visited: &mut HashSet<PathBuf, S>,
) {
    for entry in list_dir(dir) {
        if entry.is_dir {
            // Only a symlink can close a directory loop, so only symlinks are
            // worth what canonicalising costs -- one more round trip each.
            if entry.is_symlink {
                let Ok(canonical) = fs::canonicalize(&entry.path) else {
                    continue;
                };
                if !visited.insert(canonical) {
                    continue;
                }
            }
            scan_songs_recursive(&entry.path, songs, visited);
        } else if is_audio_file(&entry.path) {
            let name = entry
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown")
                .to_string();
            songs.push(Song {
                name,
                path: entry.path,
            });
        }
    }
}
