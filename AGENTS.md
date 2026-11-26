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
  `UNABLE`, as Quick Share does without an account. Contacts mode needs the
  Google account + certificate flow (future, uses istmo login).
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

## Rejected (do not re-propose)

- Basing the implementation on rquickshare or NearDrop.

## Gates

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test --workspace --locked`.
