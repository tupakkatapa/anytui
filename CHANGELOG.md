# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.2] - 2026-08-29

### Added

- **Key hints.** A line at the bottom of every tool showing the keys that do
  something where the cursor is. `?` still lists everything.
- **Confirmations** before anything that cannot be undone: unpairing a device,
  deleting a combined sink, forgetting a network. `d` sits next to `Ctrl+d`.
- **`-h`/`--help`, `-V`/`--version`, `--debug`** in every tool. `--debug`
  writes to `/tmp/<tool>-debug.log`; unknown options now print usage instead of
  starting the interface.
- **Colour adapts.** 16 colours on the Linux console and vt-series, none under
  `NO_COLOR` or `TERM=dumb`. Everything else keeps the palette it had.
- Shift+Tab moves to the previous tab (it used to be an alias for Tab), and
  `Ctrl+L` repaints.
- nettui: hardware-key (YubiKey/`pam_u2f`) sudo — privileged actions prompt
  "Touch your security key" instead of the password popup, which stays as the
  fallback. `d` forgets a network's stored credentials, so a wrong saved
  password can be fixed without leaving the tool.
- mustui: a play queue on its own tab (`e` adds, `Enter` plays, `d` removes),
  `[`/`]` seek, and the directory argument is optional -- it falls back to
  `$MUSTUI_PATH`, `$XDG_MUSIC_DIR`, then `~/Music`.
- kaltui: unit conversion (`10 km to mi`, also inside brackets) across length,
  mass, time, data and temperature, and linear equations (`2x + 3 = 7`).
  Mismatched units and non-linear equations are errors, not wrong answers.
- voltui: per-app volume tab. The Combine tab appears only with two or more
  sinks, since combining fewer is not a thing.
- Shared `TextInput`: cursor movement, clipboard paste, masked mode.
- Empty lists explain themselves instead of showing a blank box.
- `nix flake check` builds all packages and runs their tests.

### Changed

- **Breaking, keybindings.** One meaning per key across the suite: mustui `m`
  mutes (Space pauses) and `s` stops; blutui `r` refreshes and `s` scans;
  blutui's power toggle moved from `m` to `P`.
- **Breaking, kaltui.** `x` is the unknown, not multiplication; `y` types (it
  is in "yd"), so yanking is `Ctrl+Y`; `=` types rather than evaluating, which
  Enter does. History folded into the calculator screen: `Up`/`Down` highlight
  a past calculation, `Enter` recalls it.
- Esc in a text input cancels or clears rather than quitting.
- mustui: `r` rescans, `x` plays random, `'` jumps to the playing track. Panes
  now show the focused list beside what it opens into.
- The help popup splits into columns rather than silently dropping bindings it
  cannot fit, and is sized to its contents.

### Fixed

- **mustui froze for minutes on a network mount.** Classifying a directory
  walked the tree twice with a `stat` per entry: 153 directory listings for 30
  artists where 61 suffice. Scans now run off the UI thread, concurrently
  (32 at a time), and report progress. Browsing reads a directory only after
  the selection settles for 1 s, remembers it for the session, and reads ahead
  either side of the cursor. Shuffle used to read the *entire* library on every
  track change; it now reads at most two directories.
- **mustui played from a network mount 8 KiB at a time** -- a round trip every
  fraction of a second, which is where the stutter came from. Now 1 MiB.
- mustui: multi-disc albums, whose tracks sit in `Disc 1` rather than the album
  directory, made their artist invisible.
- voltui, blutui and nettui polled their backends from the render thread --
  `pactl` every second, `bluetoothctl` every one to two, `networkctl` every
  three -- stalling input each time. Now on a worker, keeping the previous
  listing when a poll fails.
- C libraries writing to stderr (ALSA's "underrun occurred") smeared text
  across the interface. Stderr now goes to the debug log or `/dev/null` while
  the alternate screen is up, and is restored before a panic prints.
- nettui acted on the first wireless interface rather than the selected one,
  and parsed colourised `iwctl` output without stripping ANSI escapes --
  garbled SSIDs, wrong security flags, 0% signal.
- Backend failures were reported as success (nettui connect and interface
  toggle, blutui connect/power/remove, voltui pactl and systemctl) and
  transient failures blanked the listing. Errors now surface and the previous
  listing is kept.
- Backend errors could exit the whole app; a panic no longer leaves the
  terminal in raw mode on the alternate screen.
- List selection jumped when a background refresh reordered the list, and
  active search highlighting died with it.
- Pasting into a text or password input typed a literal `v`.
- blutui leaked `bluetoothctl` children on exit, power-off and scan restart;
  pairing now times out after 30 s, Esc cancels it, and success or failure is
  reported truthfully.
- nettui spawned `sudo -n true` on every rendered frame, flooding the auth log.
- mustui reported a wrong MPRIS title after browsing away from the playing
  album, and caltui ignored PgUp/PgDn.
