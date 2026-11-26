# One derivation per crate of the workspace.
#
# `Cargo.nix` (crate2nix, regenerated with `just cargo-nix` whenever
# Cargo.lock changes) lists every crate of the lock file; nixpkgs'
# `buildRustCrate` compiles each one in its own derivation, so the attic
# cache holds every crate separately and a change rebuilds only that crate
# and the ones depending on it.
#
# The compiler comes from rust-overlay at the channel `rust-toolchain.toml`
# pins, without its extra targets: those are part of the toolchain's store
# path and with it of every crate's.
{
  pkgs,
  lib,
  src,
}:
let
  channel = (lib.importTOML ../rust-toolchain.toml).toolchain.channel;
  toolchain = pkgs.rust-bin.stable.${channel}.minimal;

  buildRustCrateForPkgs =
    p:
    p.buildRustCrate.override {
      rustc = toolchain;
      cargo = toolchain;
    };

  crateOverrides = pkgs.defaultCrateOverrides // {
    # The root crate's source is the whole repository; build it from the
    # filtered tree so docs or CI do not
    # rebuild it. The other members already point at their own directory.
    sendling = _: { inherit src; };
  };

  cargoNix = import ./Cargo.nix {
    inherit pkgs buildRustCrateForPkgs;
    defaultCrateOverrides = crateOverrides;
  };
in
{
  inherit
    channel
    toolchain
    cargoNix
    crateOverrides
    buildRustCrateForPkgs
    ;
  cli = cargoNix.workspaceMembers.sendling-cli.build;
  app = cargoNix.workspaceMembers.sendling.build;
}
