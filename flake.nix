{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    flake-parts.url = "github:hercules-ci/flake-parts";
    git-hooks.url = "github:cachix/git-hooks.nix";
    git-hooks.inputs.nixpkgs.follows = "nixpkgs";
    treefmt-nix.url = "github:numtide/treefmt-nix";
    treefmt-nix.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, ... } @inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      systems = inputs.nixpkgs.lib.systems.flakeExposed;
      imports = [
        inputs.git-hooks.flakeModule
        inputs.treefmt-nix.flakeModule
        inputs.flake-parts.flakeModules.easyOverlay
      ];

      perSystem =
        { pkgs
        , system
        , config
        , ...
        }:
        let
          packages = {
            mustui = pkgs.callPackage ./packages/mustui/default.nix { };
            blutui = pkgs.callPackage ./packages/blutui/default.nix { };
            nettui = pkgs.callPackage ./packages/nettui/default.nix { };
            voltui = pkgs.callPackage ./packages/voltui/default.nix { };
            kaltui = pkgs.callPackage ./packages/kaltui/default.nix { };
            caltui = pkgs.callPackage ./packages/caltui/default.nix { };
            tuigreat = pkgs.callPackage ./packages/tuigreat/default.nix { };
          };
        in
        {
          _module.args.pkgs = import inputs.nixpkgs {
            inherit system;
            overlays = [
              self.overlays.default
            ];
            config = { };
          };
          overlayAttrs = packages;

          # Nix code formatter -> 'nix fmt'
          treefmt.config = {
            projectRootFile = "flake.nix";
            flakeFormatter = true;
            flakeCheck = true;
            programs = {
              nixpkgs-fmt.enable = true;
              deadnix.enable = true;
              statix.enable = true;
              rustfmt.enable = true;
            };
          };

          # Package builds run the cargo test suite (doCheck), so exposing them
          # as checks makes 'nix flake check' gate on tests; the cargo-based
          # pre-commit hooks can't run in the check sandbox (no registry access).
          checks = packages;

          # Pre-commit hooks
          pre-commit.check.enable = false;
          pre-commit.settings.hooks = {
            treefmt = {
              enable = true;
              package = config.treefmt.build.wrapper;
            };
            pedantic-clippy = {
              enable = true;
              entry = "cargo clippy -- -D clippy::pedantic -D clippy::cognitive_complexity";
              files = "\\.rs$";
              pass_filenames = false;
            };
            cargo-test = {
              enable = true;
              entry = "cargo test --all-features";
              files = "\\.rs$";
              pass_filenames = false;
            };
            version-check = {
              enable = true;
              entry = "./scripts/check-versions.sh";
              files = "\\.(rs|toml)$";
              pass_filenames = false;
            };
          };

          # Development shell -> 'nix develop' or 'direnv allow'
          devShells.default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              clippy
              rustc
              rustfmt
              cargo-tarpaulin
              pre-commit
              pkg-config
              alsa-lib
              dbus
            ];
            shellHook = config.pre-commit.installationScript;
          };

          # Packages -> 'nix build' or 'nix run'
          inherit packages;
        };
    };
}
