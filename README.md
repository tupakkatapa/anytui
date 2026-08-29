# anytui

Sick and tired of visually non-coherent GUI tools and managers which pull god-knows-what packages as their deps, not a fan of complicated CLI tools either. Luckily **anything can be TUI.**

So here is some minimal TUI managers and tools for graphical desktop environments. Built with [Ratatui](https://ratatui.rs/) and a shared library for consistent look and feel. LMK if you feel like something is missing or not working.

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
nix run github:tupakkatapa/anytui#mustui -- ~/Music

# Common keybindings across most tools
# j/k     - Navigate up/down
# g/G     - Jump to top/bottom
# Tab     - Switch tab
# /       - Search
# n/N     - Next/previous match
# f/F     - Jump to item by first character
# y       - Yank (copy) selected item
# Ctrl+u/d - Half page up/down
# q       - Quit
# Esc     - Back / close popup
# ?       - Help
# (kaltui types keys into the expression — Esc clears, Ctrl+C quits; caltui has no search)
```

## Contributing

```bash
nix develop           # Enter dev shell (or use direnv)
cargo build           # Build all packages
cargo test            # Run tests
pre-commit run -a     # Run formatters (nixpkgs-fmt, deadnix, statix, rustfmt), pedantic clippy, and tests
```

Pre-commit hooks are installed automatically when entering the dev shell (git-hooks.nix).

### Versioning

- The workspace version in `Cargo.toml` is the overall release version and
  drives the `CHANGELOG.md` headings.
- Each TUI carries its own version (shown in its title bar), bumped only when
  that TUI changes.
- `scripts/check-versions.sh` runs as a pre-commit hook and fails the commit
  when a crate (or the workspace) changed since the last release tag without a
  version bump. Tag releases (`git tag v0.1.2`) to arm it.
