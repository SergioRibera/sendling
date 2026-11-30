#!/bin/sh
# cargo-release pre-release hook: nix/Cargo.nix pins every workspace
# crate's version, so it follows the bump into the `chore(release)` commit
# (CI fails a release whose Cargo.nix still names the previous one).
set -eu

root="${WORKSPACE_ROOT:-.}"
if [ "${DRY_RUN:-false}" = true ]; then
  echo "would regenerate $root/nix/Cargo.nix"
  exit 0
fi
cd "$root"
nix develop -c crate2nix generate -f Cargo.toml -o nix/Cargo.nix -h nix/crate-hashes.json
