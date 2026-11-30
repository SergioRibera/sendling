# Sendling — decision log

Quick Share compatible file sharing in Rust for Windows, Linux and macOS.
The root package is the istmo app (desktop only, UI later in Freya); the
protocol lives in `crates/`, development tools in `tools/`.

## Layout

| Crate | Role |
|---|---|
| `sendling-proto` | prost types for the Quick Share wire schemas (`proto/`) |
| `sendling-ukey2` | UKEY2 (P-256) handshake + D2D SecureMessage channel |
| `sendling-connections` | Nearby Connections over Wi-Fi LAN: mDNS, connection handshake, encrypted channel, payloads, keep-alive |
| `sendling-share` | Quick Share session: advertisement, PIN, paired-key step, introduction, send/receive |
| `tools/sendling-cli` | `receive` / `discover` / `send` against real devices |

## Decisions

- **Interoperability is checked against real devices** (Android phones and
  tablets); `google/nearby` (Apache-2.0) is read for semantics.
- **protox, not protoc**: no C++ toolchain on Windows cross or macOS builds.
- **Editions files rendered as proto2**: prost has no editions; with
  explicit presence and closed enums the wire format is identical.
- **tokio in the libraries**: networking needs a runtime; connections spawn
  a reader and a writer task on the ambient runtime.
- **Transports are trait objects** (`Transport`): the medium is chosen at
  runtime; one `Connection` type for Wi-Fi LAN now, Bluetooth/BLE later.
- **Only "everyone" visibility**: paired-key step sends random data and
  `UNABLE`, as Quick Share does without an account. Contacts and "your
  devices" are out of scope (see Rejected).
- **Bandwidth upgrade offers are ignored**: Nearby stays on the current
  medium when nobody answers.
- **Received paths are sanitised component by component and never
  overwrite** (`name (n).ext`); the sender's `parent_folder` is recreated
  inside the output directory.
- **mDNS publishes IPv4 only, on interfaces that reach the LAN**: Android
  pings the address it holds before dialing and gives up on an IPv6
  link-local that does not answer yet (seen in logcat as "unreachable via
  WIFI_LAN"); loopback, container, VM and VPN interfaces are never
  published. The listener still accepts IPv6.
- **Nix builds one derivation per crate** (crate2nix, `nix/Cargo.nix`),
  Windows cross-built from Linux with LLVM against the xwin MSVC SDK;
  CI pushes every crate to attic `main:main` on `cache.sergioribera.rs`.
  Regenerate `nix/Cargo.nix` (`just cargo-nix`) whenever `Cargo.lock`
  changes; CI fails otherwise.
- **BLE is for discovery and wake-up only**: Fast Init (`0xFE2C`) and the
  endpoint advertisement (`0xFEF3`, regular form with the name over
  extended advertising, fast form when that is missing) carry the same
  endpoint id as mDNS; the connection always goes over Wi-Fi LAN.
  Verified: Android logs our regular advertisement, and we hear the
  tablet's.
  macOS cannot advertise service data (Apple restriction), only scan.
- **No release workflow yet**: the template's bundling was removed with
  the app shell; it comes back with the Freya UI.
- **Desktop UI is Freya 0.6 over one global radio station**: the protocol
  engine (`src/service`) runs on tokio and only speaks `Command`/`Event`;
  `Controller` is the single place that changes state (UI, tray and engine
  events all go through it). State lives outside the window, so closing
  the window to the tray destroys only the view: Wayland cannot hide a
  window, and reopening rebuilds it from the station.
- **Tray is istmo-tray** (StatusNotifierItem over D-Bus on Linux, the
  notification area, the menu bar): a click opens the window, and the
  visibility radios follow the setting because the controller wakes the
  tray on every visibility change, wherever it came from.
- **"Open at login" shows the OS's state**: the switch registers through
  istmo-autostart and then shows what the OS answers (an entry the user
  turned off in the system settings stays off), and the app reads the
  OS status at start. A login start (the OS says so, else the
  `--autostart` marker from `istmo.toml`) opens to the tray.
- **istmo comes from the local checkout** (`[patch.crates-io]` →
  `../istmo/istmo`) until istmo-tray and istmo-autostart are released:
  `nix build` and CI cannot reach it meanwhile.
- **istmo plugins in use**: data-store (settings and memory), file-picker
  (files), opener (links and `file:` folders), tray, autostart (open at
  login), dnd (drops on Wayland,
  where winit delivers none; the window is registered with istmo-window;
  X11, Windows and macOS keep Freya's drop events), and the built-ins
  single instance + documents (a second launch hands its files to the
  first and quits), theme preference and network state (sampled on a
  desktop thread; a link change re-advertises). The file picker has no
  folder mode, so folders go through rfd directly (same version and
  features). Notifications and window control have no istmo backend
  yet: an incoming request raises the window instead of notifying.
- **`endpoint_name` is read as bytes**: Quick Share for Windows puts its
  endpoint info there, which is not UTF-8, and a `string` field made
  prost reject the whole `ConnectionRequest`. The name shown comes from
  the endpoint info anyway.
- **The BLE v2 advertisement header is recognised, not followed**: a
  device that serves its advertisement over GATT (Quick Share for
  Windows) only puts a header in `0xFEF3` (version, slots, service id
  bloom filter, advertisement hash, PSM). Sendling checks the bloom
  filter for Quick Share and does not read the GATT characteristic:
  transfers need the shared network, where mDNS already names it.
- **Wi-Fi passwords are never stored**: a received network shows its
  password on the result card only; Recent keeps the name, and the
  password stays out of `Debug` output.
- **The computer's own Wi-Fi is read and joined in `src/wifi`**, one
  backend per OS: NetworkManager over D-Bus on Linux (`GetSecrets` for
  the password, `AddAndActivateConnection` with the password inside its
  settings, never on a command line; `PropertiesChanged` on the active
  connections refreshes the current network instead of a timer), the
  Native Wifi API on Windows (`netsh` output is translated; the key is
  read from the saved profile and refused when Windows keeps it
  encrypted), and
  `networksetup` / `ipconfig` / the keychain on macOS (the keychain asks
  the user; macOS 14.4+ hides the network name without Location access,
  so sharing reports "not on Wi-Fi" there). Not an istmo plugin yet.
- **"Share Wi-Fi" follows the active Wi-Fi connection, not the default
  route**: a computer on Ethernet can also be on Wi-Fi. The home screen
  says why the button is off (wired, mobile data, no Wi-Fi); the sidebar
  names the link and the Wi-Fi network.
- **One endpoint id per process**: every advertisement, BLE announcement
  and outgoing connection uses it, and discovery skips it. A fresh id per
  re-advertisement made Android list the computer twice (the old id
  stays in its mDNS/BLE caches) and the app listed itself.
- **Settings vs memory**: settings are what the user sets in Settings
  (`settings` namespace, one key each). Memory is what the app remembers
  on its own: Recent, window size, the folder the file dialog last
  opened, the devices sent to (`memory` namespace, `src/memory.rs`). Each
  memory record is encoded on its own and reads as `Default` when it no
  longer decodes; fields only ever go at the end.
- **Default device name is the OS "pretty" name** (macOS `ComputerName`,
  systemd `PRETTY_HOSTNAME`, else the host name): istmo's device info has
  no device name.
- **Nix pins Skia's prebuilt archive** (`nix/prebuilt.nix`,
  `SKIA_BINARIES_URL=file://…`): the sandbox has no network. Bump it with
  `freya-skia-bindings` in Cargo.lock. `packages.sendling` is wrapped with
  the GPU/windowing libraries; bundles take the unwrapped binary.

## Rejected (do not re-propose)

- Basing the implementation on rquickshare or NearDrop.
- Contacts / "your devices" visibility, by any sign-in route (istmo
  Google sign-in, a webview login), behind a feature flag or not: the
  certificates go through a private Google service that third-party apps
  are not allowed to use.

## Gates

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test --workspace --locked`.
