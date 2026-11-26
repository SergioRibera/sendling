# Desktop builds for the host system, one derivation per crate
# (nix/per-crate.nix).
{
  pkgs,
  lib,
}:
let
  manifest = lib.importTOML ../Cargo.toml;
  inherit (manifest.workspace.package) version;

  # Only what the root crate reads: a change elsewhere does not rebuild it.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../build.rs
      ../istmo.toml
      ../src
      # `[app.icon]` in istmo.toml: build.rs embeds the window icon.
      ../design/logo/kit/export/app-icon.png
    ];
  };

  perCrate = import ./per-crate.nix { inherit pkgs lib src; };

  # buildRustCrate leaves the library outputs next to the binary; ship the
  # binary alone.
  binary =
    name: crate:
    pkgs.runCommand "${name}-${version}" { meta.mainProgram = name; } ''
      install -Dm755 ${crate}/bin/${name} $out/bin/${name}
    '';
in
{
  inherit version perCrate;
  cli = binary "sendling-cli" perCrate.cli;
  app = binary "sendling" perCrate.app;
}
