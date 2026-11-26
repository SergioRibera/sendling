# Cross build for `x86_64-pc-windows-msvc` from Linux, one derivation per
# crate (nix/cross-crates.nix).
#
# The MSVC target is linked with LLVM (lld-link) against the Windows SDK
# and CRT that `xwin` downloads from Microsoft, so no Windows runner is
# involved. Same setup as notinplus and sismo.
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

  cargoNix = import ./cross-crates.nix {
    inherit pkgs lib;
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
    desktopCrate = perCrate.cli;
  };

  cli = cargoNix.workspaceMembers.sendling-cli.build;
in
{
  inherit xwinSdk;
  cli = pkgs.runCommand "sendling-cli-windows-${version}" { } ''
    install -Dm755 ${cli}/bin/sendling_cli.exe $out/bin/sendling-cli.exe
  '';
}
