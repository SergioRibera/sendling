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
- **Received names are sanitised to one component and never overwrite**
  (`name (n).ext`); `parent_folder` is ignored for now.

## Rejected (do not re-propose)

- Basing the implementation on rquickshare or NearDrop.

## Gates

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test --workspace --locked`.
