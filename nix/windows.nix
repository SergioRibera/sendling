# Cross build for `x86_64-pc-windows-msvc` from Linux, one derivation per
# crate (nix/cross-crates.nix): the desktop app and the CLI.
#
# The MSVC target is linked with LLVM (lld-link) against the Windows SDK
# and CRT that `xwin` downloads from Microsoft, so no Windows runner is
# involved. rust-skia only publishes prebuilt Skia for the MSVC ABI, which
# rules mingw out. Same setup as notinplus and sismo.
{
  pkgs,
  lib,
  perCrate,
  version,
}:
let
  target = "x86_64-pc-windows-msvc";
  llvm = pkgs.llvmPackages;

  # Windows SDK + Visual C++ CRT headers and import libraries. Pinned so the
  # output hash stays put; bump both together after re-running
  # `xwin --accept-license list` and refreshing `outputHash`.
  xwinSdk = pkgs.stdenvNoCC.mkDerivation {
    pname = "xwin-sdk";
    version = "10.0.26100-14.44.17.14";
    dontUnpack = true;
    nativeBuildInputs = [
      pkgs.xwin
      pkgs.cacert
    ];
    SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
    buildCommand = ''
      export HOME=$TMPDIR
      xwin --accept-license --arch x86_64 --cache-dir $TMPDIR/xwin \
        --manifest-version 17 --sdk-version 10.0.26100 --crt-version 14.44.17.14 \
        splat --output $TMPDIR/splat
      # xwin links from its cache into the output; keep both on one filesystem.
      cp -r $TMPDIR/splat $out
    '';
    outputHashMode = "recursive";
    outputHashAlgo = "sha256";
    outputHash = "sha256-UFQjsFVBwcF/9e9tVFoG0Z1JySxyTnFqoaRwr/tUWzA=";
  };

  # `freya-skia-bindings` downloads its prebuilt archive; the sandbox has
  # none, so it is pinned here. Same tag, hash and key scheme as
  # nix/prebuilt.nix (bump them together); freya-winit enables gl and
  # vulkan on Windows. `-static`: built against the static CRT, matching
  # `+crt-static` below, so the exe needs no VC++ redistributable.
  skiaTag = "0.105.0-beta.5";
  skiaKey = "6a7e5d76555788b351d5-${target}-ganesh-gl-jpegd-jpege-svg-textlayout-vulkan-webpd-webpe-static";
  skia = pkgs.runCommand "skia-binaries-${skiaTag}-${target}" { } ''
    mkdir -p $out
    ln -s ${
      pkgs.fetchurl {
        url = "https://github.com/marc2332/rust-skia/releases/download/${skiaTag}/skia-binaries-${skiaKey}.tar.gz";
        hash = "sha256-Zo4D+b8QoIxvHia0GJiWKBNK6SY6K1m8rtmTDudQWgU=";
      }
    } $out/skia-binaries-${skiaKey}.tar.gz
  '';

  # clang-cl with the MSVC include tree, for build scripts that compile C
  # for the target.
  clangCl = pkgs.writeShellScriptBin "clang-cl" ''
    exec ${llvm.clang-unwrapped}/bin/clang-cl --target=${target} \
      /imsvc ${xwinSdk}/crt/include \
      /imsvc ${xwinSdk}/sdk/include/ucrt \
      /imsvc ${xwinSdk}/sdk/include/um \
      /imsvc ${xwinSdk}/sdk/include/shared \
      "$@"
  '';

  libDirs = [
    "${xwinSdk}/crt/lib/x86_64"
    "${xwinSdk}/sdk/lib/um/x86_64"
    "${xwinSdk}/sdk/lib/ucrt/x86_64"
  ];

  # One crate graph per desktop root whose build scripts and proc-macros
  # it reuses: the CLI's leaves the app (and its istmo crates) out of the
  # CLI build's evaluation.
  cargoNixFor =
    desktopCrate:
    import ./cross-crates.nix {
      inherit pkgs lib desktopCrate;
      platform = lib.systems.elaborate lib.systems.examples.x86_64-windows;
      targetEnv = "msvc";
      # Static CRT: the exe needs no VC++ redistributable.
      targetFeatures = "crt-static,fxsr,sse,sse2";
      toolchain = pkgs.rust-bin.stable.${perCrate.channel}.minimal.override { targets = [ target ]; };
      rustcFlags = [
        "-Clinker=${llvm.lld}/bin/lld-link"
        "-Ctarget-feature=+crt-static"
      ]
      ++ map (d: "-Lnative=${d}") libDirs;
      env = {
        "CC_${target}" = "${clangCl}/bin/clang-cl";
        "CXX_${target}" = "${clangCl}/bin/clang-cl";
        "AR_${target}" = "${llvm.llvm}/bin/llvm-lib";
        # istmo-build compiles the exe's icon resource with embed-resource,
        # which runs this.
        "RC_${target}" = "${llvm.llvm}/bin/llvm-rc";
      };
      crateOverrides = perCrate.crateOverrides // {
        # Its build script points the linker at the import libraries in its
        # own source dir, which is gone once the crate is built.
        windows_x86_64_msvc = _: {
          postInstall = ''
            mkdir -p $lib/lib/import
            cp lib/*.lib $lib/lib/import/
            for file in $lib/lib/link $lib/env; do
              if [ -f "$file" ]; then
                sed -i "s|$PWD/lib|$lib/lib/import|g" "$file"
              fi
            done
          '';
        };
        freya-skia-bindings = _: {
          SKIA_BINARIES_URL = "file://${skia}/skia-binaries-{key}.tar.gz";
        };
        # Only the exe ships: the cdylib and staticlib are the mobile entry
        # points. The Linux libraries the desktop override links are not the
        # target's.
        sendling =
          attrs:
          perCrate.crateOverrides.sendling attrs
          // {
            type = [ "rlib" ];
            # The prebuilt skia-bindings.lib (MSVC, chained unwind info)
            # keeps `.pdata` entries pointing into COMDATs lld discards, and
            # lld-link (21 to 23) refuses them ("relocation against symbol
            # in discarded section: $LN…"). MinGW mode lets them be, as
            # link.exe does; the exe still exports nothing and imports
            # only system DLLs.
            extraRustcOpts = [ "-Clink-arg=/lldmingw" ];
            buildInputs = [ ];
            nativeBuildInputs = [ ];
          };
        # buildRustCrate names the binary after `[[bin]] name` without the
        # `.exe` the MSVC target adds, and fails; build it under the
        # crate-style name and rename below.
        sendling-cli = attrs: {
          crateBin = map (bin: bin // { name = lib.replaceStrings [ "-" ] [ "_" ] bin.name; }) (
            attrs.crateBin or [ ]
          );
        };
      };
      buildRustCrateForBuild = perCrate.buildRustCrateForPkgs;
    };

  cli = (cargoNixFor perCrate.cli).workspaceMembers.sendling-cli.build;
  app = (cargoNixFor perCrate.app).workspaceMembers.sendling.build;
in
{
  inherit xwinSdk;
  cli = pkgs.runCommand "sendling-cli-windows-${version}" { } ''
    install -Dm755 ${cli}/bin/sendling_cli.exe $out/bin/sendling-cli.exe
  '';
  # The exe alone (static CRT, Skia linked in): nix-bundle-app packages
  # it, and it is the portable download as is.
  app = pkgs.runCommand "sendling-windows-${version}" { meta.mainProgram = "sendling"; } ''
    install -Dm755 ${app}/bin/sendling.exe $out/bin/sendling.exe
  '';
}
