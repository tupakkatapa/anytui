# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.2] - 2026-08-29

### Added

- nettui: hardware-key (YubiKey/`pam_u2f`) sudo support — when the sudo PAM
  stack includes `pam_u2f`, privileged actions prompt "Touch your security
  key" (with a `[TOUCH KEY]` badge) instead of the password popup; the popup
  remains the fallback when the key isn't touched.

- Shared `TextInput` widget: cursor movement (arrows/Home/End/Delete), clipboard
  paste (Ctrl+V / Ctrl+Shift+V), and masked mode — used by nettui password
  prompts, mustui's path prompt, and kaltui's expression field.
- Tab key switches tabs in every tabbed app (new `NextTab` action; voltui's
  Combine-tab panel switch now actually works).
- Background worker for slow operations: Wi-Fi connect (nettui), Bluetooth
  connect (blutui), and PipeWire restart (voltui) no longer freeze the UI; a
  busy indicator shows while they run.
- Empty lists render an explanatory placeholder instead of a blank box.
- blutui: pairing timeout (30 s), Esc cancels an in-progress pairing, and
  pairing success/failure is reported truthfully.
- `nix flake check` now builds all packages and runs their test suites.

### Changed

- Esc in text inputs now cancels/clears instead of quitting (kaltui: Esc clears
  the expression; quit from the calculator tab is Ctrl+C).
- blutui: adapter power toggle moved from `m` to `P` (`m` was too easy to hit
  out of mute/pause muscle memory).
- mustui: `r` now rescans the library; play-random moved to `x`; jump-to-playing
  moved to `'`; shuffle/auto-play badges are now `[SHF:…]`/`[AUTO]`.
- kaltui: `^` and `0` type literally into the expression and `g`/`$` no longer
  hijack list navigation (previously `^`/`g` inserted `0` and `$` was
  swallowed); `=` evaluates, `x`/`:` still alias `*`/`/`, and pasted text goes
  through the same character filter as typing.

### Fixed

- Pasting into text/password inputs typed a literal `v` instead of pasting.
- List selection jumped to a different item when a background refresh reordered
  the list; active search highlighting and `n`/`N` died on refresh.
- nettui parsed colorized `iwctl` output without stripping ANSI escapes,
  producing garbled SSIDs, wrong security flags, and 0% signal.
- Backend failures were reported as success (nettui connect, interface toggle,
  wpa_cli steps, blutui connect/power/remove, voltui pactl/systemctl calls) and
  transient failures silently blanked listings; errors now surface in the
  status bar and the previous listing is kept.
- Backend errors could exit the whole app (nettui/voltui/blutui refresh, mustui
  playback of a corrupt file); apps now recover and report instead.
- A panic no longer leaves the terminal wedged in raw mode on the alternate
  screen.
- blutui leaked `bluetoothctl` child processes (scan/pair) on exit, power-off,
  and scan restart.
- nettui spawned `sudo -n true` on every rendered frame, flooding the auth log;
  the probe is now cached.
- mustui reported a wrong MPRIS title after browsing away from the playing
  album.
- caltui ignored the physical PgUp/PgDn keys.
