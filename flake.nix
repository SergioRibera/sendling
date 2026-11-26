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
  };

  outputs =
    {
      nixpkgs,
      flake-utils,
      rust-overlay,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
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

        # The toolchain `rust-toolchain.toml` pins, for cargo in the shell
        # and the CI gates.
        toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      in
      {
        packages = {
          default = sendling.cli;
          sendling-cli = sendling.cli;
          sendling = sendling.app;
        }
        // windows;

        checks = {
          inherit (sendling) cli app;
        };

        devShells.default = pkgs.mkShell {
          packages = [
            toolchain
            pkgs.just
            # bluer (BlueZ over D-Bus) links libdbus.
            pkgs.pkg-config
            pkgs.dbus
            pkgs.crate2nix
            # Inspect what Sendling and other devices advertise.
            pkgs.avahi
            pkgs.android-tools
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
          ];
        };

        formatter = pkgs.nixfmt;
      }
    );
}
