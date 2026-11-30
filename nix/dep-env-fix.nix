# `postInstall` snippet: what a crate exports to its dependents
# (`DEP_<links>_<key>`), as cargo would. `buildRustCrate` adds a copy of
# every variable with the version in its name, which istmo-build reads as a
# second plugin ("two `#[istmo::message]` types are named …"), and paths
# into the build directory, gone once the crate is built, now point at its
# source in the store. Used by the desktop (nix/per-crate.nix) and the
# cross (nix/cross-crates.nix) builds.
''
  if [ -f "$lib/env" ]; then
    ver=$(echo "$version" | tr '.+-' '___' | tr '[:lower:]' '[:upper:]')
    sed -i "/^export DEP_[A-Z0-9_]*_''${ver}_/d" "$lib/env"
    if [ -d "$src" ]; then
      sed -i "s|$NIX_BUILD_TOP/$sourceRoot|$src|g" "$lib/env"
    fi
  fi
''
