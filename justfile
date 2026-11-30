set shell := ["bash", "-cu"]

# Host build. Also runs build.rs, which regenerates the istmo glue.
build:
    cargo build --release

test:
    cargo test --workspace --all-targets

fmt:
    cargo fmt --all

lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Regenerate nix/Cargo.nix (one derivation per crate) after Cargo.lock changes.
cargo-nix:
    crate2nix generate -f Cargo.toml -o nix/Cargo.nix -h nix/crate-hashes.json

# Nix builds, crates served from attic when CI already built them.
nix-cli:
    nix build .#sendling-cli

# Windows exe, cross-built from Linux (x86_64-linux hosts only).
nix-windows:
    nix build .#sendling-cli-windows

# The host's release bundles (nix/targets.nix), as the release workflow builds them.
bundles:
    nix build -L .#bundles -o result-bundles

# Windows installer, MSI and zip of the app, cross-built from Linux (x86_64-linux hosts only).
bundles-windows:
    nix build -L .#windows-bundles -o result-windows-bundles

# Tag a release (release.toml); dry run unless `--execute`: `just release "" --execute`, `just release minor --execute`.
release level="" *flags="":
    cargo release {{level}} --workspace {{flags}}

# Release notes since the last tag, as the release workflow writes them.
changelog:
    git cliff --unreleased --strip header

# Receive from any Quick Share device on the LAN.
receive out="." port="42000":
    RUST_LOG=sendling=debug,warn cargo run --release -p sendling-cli -- receive --out {{out}} --port {{port}}

# List Quick Share devices on the LAN.
discover:
    cargo run --release -p sendling-cli -- discover
