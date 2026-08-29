#!/usr/bin/env bash
# Versioning guard: every crate whose sources changed since the last release
# tag must carry a bumped version, and the overall (workspace) version must
# be bumped when anything changed. Skips silently until a first tag exists.
set -euo pipefail

say() { printf '%s\n' "$*" >&2; }

tag=$(git describe --tags --abbrev=0 2>/dev/null) || {
  say "check-versions: no release tag yet, skipping"
  exit 0
}

crate_version() {
  # $1 = Cargo.toml content source ("git show ref:path" output or file path)
  grep -m1 '^version = "' <<<"$1" | cut -d'"' -f2
}

fail=0

for dir in packages/*/; do
  crate=$(basename "$dir")
  git diff --quiet "$tag" -- "$dir" && continue

  old_toml=$(git show "$tag:${dir}Cargo.toml" 2>/dev/null || true)
  old=$(crate_version "$old_toml" || true)
  new=$(crate_version "$(cat "${dir}Cargo.toml")" || true)

  # Old manifest may predate per-crate versions (version.workspace = true)
  if [[ -n "$old" && -n "$new" && "$old" == "$new" ]]; then
    say "check-versions: $crate changed since $tag but is still $new — bump packages/$crate/Cargo.toml"
    fail=1
  fi
done

if ! git diff --quiet "$tag" -- packages/; then
  old=$(crate_version "$(git show "$tag:Cargo.toml")" || true)
  new=$(crate_version "$(cat Cargo.toml)" || true)
  if [[ -n "$old" && -n "$new" && "$old" == "$new" ]]; then
    say "check-versions: packages changed since $tag but overall version is still $new — bump Cargo.toml [workspace.package]"
    fail=1
  fi
fi

exit "$fail"
