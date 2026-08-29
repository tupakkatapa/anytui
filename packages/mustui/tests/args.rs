//! `--debug` must never eat the music directory.

use std::path::PathBuf;

use mustui::{DEFAULT_DEBUG_LOG, take_debug_flag};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn the_music_directory_survives_the_flag_in_either_position() {
    // Regression: with the flag first, the library path was taken as the log
    // file and the run exited with the help text.
    for argv in [
        args(&["mustui", "--debug", "/music"]),
        args(&["mustui", "/music", "--debug"]),
    ] {
        let (rest, log) = take_debug_flag(argv);
        assert_eq!(rest, args(&["mustui", "/music"]));
        assert_eq!(log, Some(PathBuf::from(DEFAULT_DEBUG_LOG)));
    }
}

#[test]
fn an_explicit_log_path_is_taken_from_the_flag_itself() {
    let (rest, log) = take_debug_flag(args(&["mustui", "--debug=/tmp/x.log", "/music"]));
    assert_eq!(rest, args(&["mustui", "/music"]));
    assert_eq!(log, Some(PathBuf::from("/tmp/x.log")));
}

#[test]
fn without_the_flag_nothing_is_removed() {
    let (rest, log) = take_debug_flag(args(&["mustui", "/music"]));
    assert_eq!(rest, args(&["mustui", "/music"]));
    assert_eq!(log, None);
}

#[test]
fn a_directory_that_looks_like_the_flag_is_left_alone() {
    // Only an exact match is the flag; a path merely starting with it is not.
    let (rest, log) = take_debug_flag(args(&["mustui", "/music/--debugging"]));
    assert_eq!(rest, args(&["mustui", "/music/--debugging"]));
    assert_eq!(log, None);
}
