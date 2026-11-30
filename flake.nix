{
  description = "sendling: Quick Share compatible file sharing for Windows, Linux and macOS";

  # Personal attic cache: crates already built by CI (or another machine)
  # are downloaded instead of rebuilt, one store path per crate.
  nixConfig = {
    extra-substituters = [ "https://cache.sergioribera.rs/main" ];
    extra-trusted-public-keys = [ "main:vFI3N1JP9edRFwBwdk9ebUKTIPWK9R1ECbkdA7Q593M=" ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    nix-bundle-app = {
      url = "github:SergioRibera/nix-bundle-app";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      nixpkgs,
      flake-utils,
      rust-overlay,
      nix-bundle-app,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          config.allowUnfree = true;
          overlays = [
            (import rust-overlay)
            nix-bundle-app.overlays.default
          ];
        };
        lib = pkgs.lib;

        sendling = import ./nix/package.nix { inherit pkgs lib; };

        # Windows is cross-built from Linux (nix/windows.nix).
        windows = lib.optionalAttrs (system == "x86_64-linux") (
          let
            built = import ./nix/windows.nix {
              inherit pkgs lib;
              inherit (sendling) perCrate version;
            };
          in
          {
            sendling-cli-windows = built.cli;
            windows-sdk = built.xwinSdk;
          }
        );

        # The app identity lives in istmo.toml, like on Android and iOS; the
        # icon is the logo kit's app icon (design/logo).
        manifest = (fromTOML (builtins.readFile ./istmo.toml)).app;
        info = {
          name = "sendling";
          displayName = manifest.name;
          inherit (sendling) version;
          icon = ./. + "/${manifest.icon.desktop}";
          license = "MIT OR Apache-2.0";
          maintainer = "Sergio Ribera <contact@sergioribera.rs>";
          description = "Quick Share compatible file sharing for Windows, Linux and macOS";
          # One line for package managers (RPM `Summary`, deb short description).
          summary = "Send files to and from Android phones nearby, Quick Share compatible";
          homepage = "https://github.com/SergioRibera/sendling";
          bundleId = manifest.id;
          downloadUrl = "https://github.com/SergioRibera/sendling/releases/download/v${sendling.version}";
          desktopEntries = [
            {
              name = manifest.name;
              # Named after the bundle id: Wayland matches the window's app id
              # against it.
              fileName = manifest.id;
              exec = "/opt/sendling/bin/sendling %F";
              categories = [
                "Network"
                "FileTransfer"
              ];
            }
          ];
        };

        # Bundle formats per host; `tar.gz` → `tar_gz` keeps attr names
        # CLI-friendly (`.#bundle-tar_gz`).
        formats =
          if pkgs.stdenv.hostPlatform.isDarwin then
            [
              "app"
              "dmg"
              "tar.gz"
            ]
          else
            [
              "appimage"
              "deb"
              "rpm"
              "tar.gz"
            ];
        attrOf = format: lib.replaceStrings [ "." ] [ "_" ] format;
        built = lib.genAttrs formats (
          format:
          pkgs.nixBundleApp.bundle {
            drv = sendling.app;
            inherit format info;
          }
        );
        bundles =
          lib.mapAttrs' (format: value: lib.nameValuePair "bundle-${attrOf format}" value) built
          // {
            bundles = pkgs.linkFarm "sendling-${sendling.version}-${system}-bundles" (
              lib.mapAttrsToList (name: path: { inherit name path; }) built
            );
          };

        # The toolchain `rust-toolchain.toml` pins, for cargo in the shell
        # and the CI gates.
        toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      in
      {
        packages = {
          default = sendling.cli;
          sendling-cli = sendling.cli;
          sendling = sendling.wrapped;
        }
        // bundles
        // windows;

        checks = {
          inherit (sendling) cli app;
        };

        devShells.default = pkgs.mkShell {
          packages = [
            pkgs.claude-code
            toolchain
            pkgs.just
            # bluer (BlueZ over D-Bus) links libdbus.
            pkgs.pkg-config
            pkgs.dbus
            pkgs.crate2nix
            # Inspect what Sendling and other devices advertise.
            pkgs.avahi
            pkgs.android-tools
            # Freya (Skia) links fontconfig, freetype, EGL and GL.
            pkgs.fontconfig
            pkgs.freetype
            pkgs.libGL
            pkgs.wayland
          ];
          # Loaded at run time by winit and Skia.
          LD_LIBRARY_PATH = lib.makeLibraryPath [
            pkgs.libxkbcommon
            pkgs.wayland
            pkgs.libGL
            pkgs.vulkan-loader
            pkgs.fontconfig
            pkgs.libx11
            pkgs.libxcursor
            pkgs.libxi
            pkgs.libxrandr
          ];
        };

        # `cargo clippy --target …` for the other desktop OSes from Linux: the
        # code of every platform backend type-checks without their SDKs.
        devShells.targets = pkgs.mkShell {
          packages = [
            (pkgs.rust-bin.stable.${(lib.importTOML ./rust-toolchain.toml).toolchain.channel}.default.override {
              extensions = [ "clippy" ];
              targets = [
                "x86_64-pc-windows-msvc"
                "aarch64-apple-darwin"
              ];
            })
            # `llvm-rc`: istmo-build compiles the Windows icon resource
            # through embed-resource, which runs it for the MSVC target.
            pkgs.llvmPackages.llvm
          ];
        };

        formatter = pkgs.nixfmt;
      }
    );
}
