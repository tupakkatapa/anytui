# anytui

> Designed, reviewed and maintained by me. Most of the code was written by AI.

Sick and tired of visually non-coherent GUI tools and managers which pull god-knows-what packages as their deps, not a fan of complicated CLI tools either. Luckily **anything can be TUI.**

So here is some minimal, stateless TUI managers and tools for graphical desktop environments. Built with [Ratatui](https://ratatui.rs/) and a shared library for consistent look and feel. LMK if you feel like something is missing or not working.

## Packages

- **voltui** - Audio volume control via `pactl` (PipeWire/PulseAudio) or `amixer` (ALSA)
- **nettui** - Network manager via `iwctl` (iwd), `wpa_cli`, or `nmcli` (NetworkManager)
- **blutui** - Bluetooth manager via `bluetoothctl` (requires BlueZ/`bluetooth` service)
- **mustui** - Music player with MPRIS support (requires D-Bus)
- **caltui** - Calendar viewer
- **kaltui** - Calculator

Some packages require system services. Both `nettui` and `voltui` detect available backends at runtime -- no compile-time configuration needed. All tools share common vim-style keybindings.

## Getting Started

Add this repository as a Nix flake input and apply the overlay to make packages available:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    anytui.url = "github:tupakkatapa/anytui";
    anytui.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, nixpkgs, anytui, ... }: {
    nixosConfigurations.yourhostname = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        ({ pkgs, ... }: {
          nixpkgs.overlays = [ anytui.overlays.default ];
          environment.systemPackages = with pkgs; [
            voltui
            nettui
            blutui
            mustui
            caltui
            kaltui
          ];
        })
      ];
    };
  };
}
```

Alternatively, reference packages directly without an overlay:

```nix
environment.systemPackages = with anytui.packages.x86_64-linux; [
  voltui
  nettui
];
```

## Usage

```bash
# Try without installing
nix run github:tupakkatapa/anytui#voltui
nix run github:tupakkatapa/anytui#mustui -- ~/Music   # or just #mustui

# Common keybindings across most tools
# j/k     - Navigate up/down
# g/G     - Jump to top/bottom
# Tab     - Next tab (Shift+Tab for previous)
# /       - Search
# n/N     - Next/previous match
# f/F     - Jump to item by first character
# y       - Yank (copy) selected item
# d       - Delete/remove/forget the selection (asks first)
# m       - Mute
# r       - Refresh
# Ctrl+u/d - Half page up/down
# Ctrl+l  - Redraw the screen
# q       - Quit
# Esc     - Back / close popup
# ?       - Help
# (kaltui types keys into the expression — Esc clears, Ctrl+C quits; caltui has no search)
#
# The bottom line of each tool shows the keys that matter where you are.
# Colours step down to the terminal's own 16 on the Linux console and the
# vt-series; NO_COLOR (or TERM=dumb) drops colour entirely.
```

## Contributing

```bash
nix develop           # Enter dev shell (or use direnv)
cargo build           # Build all packages
cargo test            # Run tests
pre-commit run -a     # Run formatters (nixpkgs-fmt, deadnix, statix, rustfmt), pedantic clippy, and tests
```

Pre-commit hooks are installed automatically when entering the dev shell (git-hooks.nix).

The workspace version in `Cargo.toml` is the overall release version and drives the `CHANGELOG.md` headings, while each TUI carries its own version (shown in its title bar) bumped only when that TUI changes. A pre-commit hook fails the commit when anything changed since the last release tag without a version bump -- tag releases (`git tag v0.1.2`) to arm it.
