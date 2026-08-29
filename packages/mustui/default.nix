{ pkgs
, lib
}:
let
  manifest = (lib.importTOML ./Cargo.toml).package;
in
pkgs.rustPlatform.buildRustPackage rec {
  pname = manifest.name;
  inherit (manifest) version;

  nativeBuildInputs = with pkgs; [
    pkg-config
    makeWrapper
  ];

  buildInputs = with pkgs; [
    alsa-lib
    dbus
  ];

  cargoBuildFlags = [ "--package" pname ];

  src = lib.sourceByRegex ../.. [
    "^Cargo.toml$"
    "^Cargo.lock$"
    "^packages.*$"
  ];

  cargoLock.lockFile = ../../Cargo.lock;
}
