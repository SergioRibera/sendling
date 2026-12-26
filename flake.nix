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
      self,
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

        targets = import ./nix/targets.nix;
        bundler = pkgs.nixBundleApp;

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
          macos = {
            minimumSystemVersion = "11.0";
            category = "public.app-category.utilities";
            # btleplug scans for nearby devices through CoreBluetooth, which
            # ends a bundled app that does not say why.
            infoPlist.NSBluetoothAlwaysUsageDescription = "Finds Quick Share devices nearby and wakes them up.";
          };
          # Pinned so every future MSI upgrades the previous install.
          windows.upgradeCode = "D3B76D5F-05CF-43BF-A973-8666F2B7D150";
          # mDNS discovery and the transfers themselves; the port is picked
          # at run time, so there are no firewall rules to add.
          permissions.network.local.reason = "Finds Quick Share devices on your network and exchanges files with them.";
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
              # Other programs find its actions through this (src/actions.rs).
              extra.Implements = [ "io.github.app_actions.Provider1" ];
            }
          ];
          # What it can do for other programs, and how D-Bus starts it for them.
          extraFiles = {
            "/usr/share/app-actions/${manifest.id}.json" = ./linux + "/${manifest.id}.json";
            "/usr/share/dbus-1/services/${manifest.id}.service" = ./linux + "/${manifest.id}.service";
          };
        };

        # `tar.gz` → `tar_gz` keeps attr names CLI-friendly (`.#bundle-tar_gz`).
        attrOf = format: lib.replaceStrings [ "." ] [ "_" ] format;

        # `bundle-<format>` per format plus `bundles`, all of them in one
        # linkFarm (<format>/<artifact>) for the release to stage.
        mkBundles =
          {
            drv,
            formats,
            target ? null,
            platform ? system,
          }:
          let
            built = lib.genAttrs formats (
              format:
              bundler.bundle {
                inherit
                  drv
                  format
                  info
                  target
                  ;
              }
            );
          in
          lib.mapAttrs' (format: value: lib.nameValuePair "bundle-${attrOf format}" value) built
          // {
            bundles = pkgs.linkFarm "sendling-${sendling.version}-${platform}-bundles" (
              lib.mapAttrsToList (name: path: { inherit name path; }) built
            );
          };

        # The bundles take the unwrapped binary: the host's GPU driver stack
        # must win over the store's.
        nativeTarget = targets.desktop.${system} or null;
        nativeBundles = lib.optionalAttrs (nativeTarget != null && nativeTarget.kind == "nix") (mkBundles {
          drv = sendling.app;
          inherit (nativeTarget) formats;
        });

        # Windows is cross-built from Linux (nix/windows.nix), then packaged
        # by nix-bundle-app like any other target.
        windows = lib.optionalAttrs (system == "x86_64-linux") (
          let
            built = import ./nix/windows.nix {
              inherit pkgs lib;
              inherit (sendling) perCrate version;
            };
          in
          {
            sendling-windows = built.app;
            sendling-cli-windows = built.cli;
            windows-sdk = built.xwinSdk;
          }
          // lib.mapAttrs' (name: value: lib.nameValuePair "windows-${name}" value) (mkBundles {
            drv = built.app;
            inherit (targets.desktop.x86_64-windows) formats;
            platform = "x86_64-windows";
            target = {
              arch = "x86_64";
              os = "windows";
            };
          })
        );

        # What the release workflow fans out over (`nix run .#matrix`).
        matrix =
          let
            entries = lib.mapAttrsToList (system: t: t // { inherit system; }) targets.desktop;
            pick = kind: map (t: { inherit (t) system runner; }) (builtins.filter (t: t.kind == kind) entries);
          in
          builtins.toJSON {
            nix = pick "nix";
            cross = pick "cross";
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
          sendling-unwrapped = sendling.app;
        }
        // nativeBundles
        // windows;

        checks = {
          inherit (sendling) cli app;
        };

        apps.matrix = {
          type = "app";
          program = toString (pkgs.writeShellScript "sendling-matrix" "echo '${matrix}'");
        };

        devShells.default = pkgs.mkShell {
          packages = [
            toolchain
            pkgs.just
            # bluer (BlueZ over D-Bus) links libdbus.
            pkgs.pkg-config
            pkgs.dbus
            pkgs.crate2nix
            # Releases: version bump and tag (release.toml), notes (cliff.toml).
            pkgs.cargo-release
            pkgs.git-cliff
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
    )
    // {
      # `programs.sendling.enable` in a NixOS configuration; see
      # nix/module.nix for the firewall options.
      nixosModules = rec {
        sendling = import ./nix/module.nix self;
        default = sendling;
      };

      # `pkgs.sendling`, for configurations that list their own packages.
      overlays.default = final: _prev: {
        sendling = self.packages.${final.stdenv.hostPlatform.system}.sendling;
      };
    };
}
