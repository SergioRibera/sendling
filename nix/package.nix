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
      # The actions the app answers with on Linux (src/actions.rs).
      ../linux/rs.sergioribera.sendling.json
      # `[app.icon]` in istmo.toml: build.rs embeds the window icon; the
      # tray and the window use it too.
      ../design/logo/kit/export/app-icon.png
      # Embedded by the UI: the sidebar logo, the tray icon and the UI font.
      ../design/logo/kit/app-icon.svg
      ../design/logo/kit/symbol-color.svg
      ../design/logo/kit/symbol-reversed.svg
      ../design/logo/fonts/Figtree.ttf
    ];
  };

  prebuilt = pkgs.callPackage ./prebuilt.nix { inherit (pkgs.stdenv.hostPlatform) system; };

  # winit, glutin and ash load these at run time; Skia links some of them.
  dlopenLibs = with pkgs; [
    libGL
    vulkan-loader
    wayland
    libxkbcommon
    libx11
    libxcursor
    libxrandr
    libxi
  ];

  buildInputs =
    lib.optionals pkgs.stdenv.hostPlatform.isLinux (
      with pkgs;
      [
        fontconfig
        freetype
        # bluer (BlueZ over D-Bus).
        dbus
      ]
      ++ dlopenLibs
    )
    ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.libiconv ];

  perCrate = import ./per-crate.nix {
    inherit
      pkgs
      lib
      src
      buildInputs
      ;
    inherit (prebuilt) skia;
  };

  # buildRustCrate leaves the library outputs next to the binary; ship the
  # binary alone.
  binary =
    name: crate:
    pkgs.runCommand "${name}-${version}" { meta.mainProgram = name; } ''
      install -Dm755 ${crate}/bin/${name} $out/bin/${name}
    '';

  app = binary "sendling" perCrate.app;

  # `nix run`: the GPU and windowing libraries on the library path. The
  # native bundles take the unwrapped binary and the host's driver stack.
  wrapped =
    if pkgs.stdenv.hostPlatform.isLinux then
      pkgs.runCommand "sendling-${version}"
        {
          nativeBuildInputs = [ pkgs.makeWrapper ];
          meta.mainProgram = "sendling";
          passthru.unwrapped = app;
        }
        ''
          # Sendling starts with the session through the path it runs from:
          # istmo-autostart finds the wrapper of a copy beside it, named as
          # `wrapProgram` does, and not of a binary in another package.
          install -Dm755 ${app}/bin/sendling $out/bin/.sendling-wrapped
          makeWrapper $out/bin/.sendling-wrapped $out/bin/sendling \
            --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath dlopenLibs}
        ''
    else
      app;
in
{
  inherit
    version
    perCrate
    app
    wrapped
    ;
  cli = binary "sendling-cli" perCrate.cli;
}
