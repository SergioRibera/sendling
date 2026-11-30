# Release matrix — single source of truth for what gets built where.
#
# `nix run .#matrix` serialises this into the JSON the release workflow
# fans out over, so adding a platform/format here is the only change
# needed to ship it.
#
# kind = "nix"    → built and bundled natively on `runner` by Nix.
# kind = "cross"  → cross-built and bundled on `runner` (x86_64-linux) by Nix.
#
# Every native system needs a prebuilt Skia pinned in nix/prebuilt.nix,
# Windows its own in nix/windows.nix.
{
  desktop = {
    x86_64-linux = {
      kind = "nix";
      runner = "ubuntu-latest";
      formats = [
        "appimage"
        "deb"
        "rpm"
        "tar.gz"
      ];
    };
    aarch64-linux = {
      kind = "nix";
      runner = "ubuntu-24.04-arm";
      formats = [
        "appimage"
        "deb"
        "rpm"
        "tar.gz"
      ];
    };
    # The zipped `.app` and the `.dmg` only: they are what gets signed and
    # notarized; a loose binary in a tarball cannot carry a stapled ticket.
    aarch64-darwin = {
      kind = "nix";
      runner = "macos-latest";
      formats = [
        "app"
        "dmg"
      ];
    };
    # MSVC target linked with LLVM against the xwin SDK (nix/windows.nix);
    # no Windows runner involved. The release adds the bare exe as the
    # portable download.
    x86_64-windows = {
      kind = "cross";
      runner = "ubuntu-latest";
      formats = [
        "nsis"
        "msi"
        "zip"
      ];
    };
  };
}
