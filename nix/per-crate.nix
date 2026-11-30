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
  # Directory with the pinned Skia archive (nix/prebuilt.nix).
  skia,
  # Native libraries the app links (Skia: freetype, fontconfig, EGL, GL).
  buildInputs,
}:
let
  channel = (lib.importTOML ../rust-toolchain.toml).toolchain.channel;
  toolchain = pkgs.rust-bin.stable.${channel}.minimal;

  # Crates with `links` get their exports fixed (nix/dep-env-fix.nix); the
  # others keep the store paths they have.
  buildRustCrateForPkgs =
    p:
    p.buildRustCrate.override {
      rustc = toolchain;
      cargo = toolchain;
      stdenv = p.stdenv // {
        mkDerivation =
          args:
          p.stdenv.mkDerivation (
            args
            // lib.optionalAttrs ((args.crateLinks or "") != "") {
              postInstall = (args.postInstall or "") + import ./dep-env-fix.nix;
            }
          );
      };
    };

  crateOverrides = pkgs.defaultCrateOverrides // {
    # The root crate's source is the whole repository; build it from the
    # filtered tree so docs or CI do not
    # rebuild it. The other members already point at their own directory.
    sendling = _: {
      inherit src buildInputs;
      nativeBuildInputs = [ pkgs.pkg-config ];
    };
    # `image` (window and tray icons) pulls AVIF encoding in; both build
    # scripts read `CARGO_ENCODED_RUSTFLAGS`, which buildRustCrate does
    # not set, and assemble their x86 kernels with nasm.
    av-scenechange = _: {
      CARGO_ENCODED_RUSTFLAGS = "";
      nativeBuildInputs = [ pkgs.nasm ];
    };
    rav1e = _: {
      CARGO_ENCODED_RUSTFLAGS = "";
      nativeBuildInputs = [ pkgs.nasm ];
    };
    freya-skia-bindings = _: {
      SKIA_BINARIES_URL = "file://${skia}/skia-binaries-{key}.tar.gz";
      nativeBuildInputs = [ pkgs.pkg-config ];
      buildInputs = with pkgs; [
        fontconfig
        freetype
      ];
    };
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
