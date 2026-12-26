<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/logo/kit/lockup-horizontal-reversed.svg">
    <img alt="Sendling" src="design/logo/kit/lockup-horizontal-color.svg" width="360">
  </picture>
</p>

<p align="center">
  <b>Quick Share compatible file sharing for Windows, Linux and macOS.</b><br>
  Send files, folders and links to and from Android phones nearby — no cable, no cloud, no account.
</p>

<p align="center">
  <a href="https://github.com/SergioRibera/sendling/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/SergioRibera/sendling/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue">
  <img alt="Status: alpha" src="https://img.shields.io/badge/status-alpha-F2552C">
</p>

---

Sendling speaks the same protocol as Quick Share (formerly Nearby Share),
so an Android phone sees your computer in its share sheet and your computer
can send to the phone, with the same 4-digit PIN on both screens. It is
written in Rust and checked against real devices.

> **Status: alpha.** The protocol works end to end against Android and
> Quick Share for Windows, from the desktop app and from a development
> CLI, on the same network or over Bluetooth with none. Expect rough
> edges.

<table>
  <tr>
    <td><img alt="Home, with Recent and Share Wi-Fi" src="docs/screenshots/home.png"></td>
    <td><img alt="Home, dark theme" src="docs/screenshots/home-dark.png"></td>
  </tr>
  <tr>
    <td><img alt="Choosing a device, one reachable over Bluetooth only" src="docs/screenshots/send-choose-device.png"></td>
    <td><img alt="Sending" src="docs/screenshots/send-progress.png"></td>
  </tr>
  <tr>
    <td><img alt="Incoming request with its PIN" src="docs/screenshots/receive-request.png"></td>
    <td><img alt="A received Wi-Fi network, ready to join" src="docs/screenshots/receive-wifi-done.png"></td>
  </tr>
  <tr>
    <td><img alt="On a wired connection: no Wi-Fi to share" src="docs/screenshots/home-wired.png"></td>
    <td><img alt="Settings" src="docs/screenshots/settings.png"></td>
  </tr>
  <tr>
    <td><img alt="A narrow window: the sidebar folds into icons" src="docs/screenshots/home-narrow.png"></td>
    <td><img alt="An incoming request in a narrow window" src="docs/screenshots/receive-request-narrow.png"></td>
  </tr>
</table>

## What works

Verified against Android 16 (Google Play services 26.45) on a phone and a
tablet:

| | Android → computer | Computer → Android |
|---|---|---|
| Files (tested up to 600 MB / 1.2 GB) | ✅ | ✅ |
| Several files at once | ✅ | ✅ |
| Folders (layout kept) | not tested yet | ✅ |
| Texts and links | ✅ | ✅ |
| Cancel from either side, partial files removed | ✅ | ✅ |
| Declines for "not enough space" | ✅ (loopback test) | ✅ |
| Same PIN on both screens | ✅ | ✅ |
| Wi-Fi networks (name and password) | ✅ | ✅ |
| No shared network (Bluetooth, then the phone's hotspot) | ✅ | ✅ |

- **Discovery** over the local network (mDNS) and over **Bluetooth LE**:
  Sendling announces itself the way Quick Share does, hears
  devices nearby, notices when a phone opens its share sheet, and wakes
  nearby Android receivers before sending.
- **Encryption** as in Quick Share: UKEY2 key agreement, AES-256-CBC +
  HMAC-SHA256 for every frame.
- Typical speed on 5 GHz Wi-Fi: 50–65 MiB/s to a tablet, 20–35 MiB/s from it.
- **No shared network needed**: when the phone is not on the computer's
  network, Sendling connects over **Bluetooth Classic** (RFCOMM, no
  pairing) and, for anything over 1 MB, moves the transfer to the
  **phone's Wi-Fi hotspot**: it joins it only for the transfer, then goes
  back to the network it was on. Joining takes about 3–4 s; small shares
  stay on Bluetooth.

Quick Share for Windows can send to Sendling (tested; the other way is
not tested yet). Sendling sees it over mDNS and recognises its Bluetooth
announcement.

The desktop app lives in the tray (it keeps receiving with the window
closed, and a request shows up as a notification with its PIN and
Accept / Decline), can open at login straight to the tray, shares the
Wi-Fi network the computer is on (Linux, Windows and macOS; reading it
is tested on Linux) and joins a received one in one click. It only ever keeps the name
of a received network: the password is shown once, to copy or connect.

On Linux, **other programs can use it** through
[App Actions](https://github.com/app-actions/app-actions), a draft protocol
over D-Bus: a launcher, a script or an assistant can list the devices
nearby, send files or a text to one, choose who can find this computer and
get what arrived last. They go through the App Actions broker, which asks
you before anything is sent; without a broker installed nothing changes.
The deb, the rpm and the NixOS module register it, the AppImage does not.

Not yet: hosting a hotspot on the computer (today the
phone hosts it), Wi-Fi Direct.

**Crash reports are off unless you turn them on** (Settings → Privacy).
When on, Sendling keeps the last minutes of what it did in memory and
writes them to disk only if it crashes; the next start offers to open a
prefilled GitHub issue and the folder with the report. Nothing is sent on
its own, and the report holds no file names, device names or addresses.

**Only "Everyone" visibility, by design.** Quick Share's "Contacts" and
"Your devices" modes exchange device certificates through a private Google
service that only Google's own apps may use. Sendling does not sign in to
Google, so phones see it the way they see any device set to "Everyone":
set the phone to "Everyone" (or open its share sheet) to share with it.

## Platforms

| | Linux | Windows | macOS |
|---|---|---|---|
| Transfers (Wi-Fi LAN) | ✅ tested | builds, untested | builds, untested |
| Transfers with no shared network (Bluetooth Classic + hotspot) | ✅ tested (BlueZ, NetworkManager) | builds (WinRT, Native Wifi), untested | not yet |
| Desktop app tray | ✅ tested | builds, untested | builds, untested |
| Open at login | builds, untested | builds, untested | builds, untested |
| Notifications | ✅ tested | builds, untested | builds, needs the app bundle |
| BLE discovery | ✅ tested (BlueZ) | builds (WinRT), untested | builds (CoreBluetooth), untested |
| Waking phones over BLE | ✅ tested | builds, untested | not possible¹ |

¹ macOS does not let apps advertise Bluetooth service data.

## Download

Every release on the [releases page](https://github.com/SergioRibera/sendling/releases/latest) has:

- **Linux** (x86_64, aarch64): AppImage, `.deb`, `.rpm` or `.tar.gz`.
- **macOS** (Apple silicon): `.dmg` or the zipped `.app`.
- **Windows** (x86_64): `-setup.exe` installer, `.msi`, or `-portable.exe` / `.zip` to run without installing.
- **Nix**: `nix run github:SergioRibera/sendling#sendling` (binary cache `cache.sergioribera.rs/main`).

Check a download against `SHA256SUMS` (`sha256sum -c SHA256SUMS --ignore-missing`); `SHA256SUMS.asc` is its GPG signature when the release is signed.

## Try it

Run the desktop app from source:

```sh
nix run .#sendling
# or: cargo run --release
```

or build the development CLI:

```sh
# with Nix (crates come from the binary cache when CI built them)
nix build .#sendling-cli
./result/bin/sendling-cli --help

# or with cargo (Linux needs pkg-config and libdbus for BlueZ)
cargo build --release -p sendling-cli
```

Receive from any phone on the same network (the phone must be visible to
"Everyone" or have its share sheet open):

```sh
sendling-cli --name "My laptop" receive --out ~/Downloads
```

Send files, folders or links to a phone in receive mode:

```sh
sendling-cli discover
sendling-cli send --to "Pixel" photo.jpg holidays/
sendling-cli send --to "Pixel" --text https://example.com
```

`sendling-cli ble-scan` lists Quick Share devices and share sheets nearby
over Bluetooth, with each device's Bluetooth address when it announces
one. With no shared network, go over Bluetooth Classic:

```sh
sendling-cli send --bluetooth AA:BB:CC:DD:EE:FF big-video.mp4
sendling-cli receive --bluetooth --out ~/Downloads   # add --no-lan to force it
```

Add `RUST_LOG=sendling=debug` to see every protocol step.

**Firewall:** allow mDNS (UDP 5353) and the receive port. Use
`receive --port 42000` to pin it.

## How it works

```
  phone                                            computer
    │  mDNS _FC9F5ED42C8A._tcp / BLE 0xFEF3 advert  │   discovery
    │◄──────────────────────────────────────────────┤
    │  TCP: ConnectionRequest → UKEY2 handshake      │   Nearby Connections
    ├──────────────────────────────────────────────►│
    │  paired key → Introduction → Response (PIN)    │   Sharing
    │◄─────────────────────────────────────────────►│
    │  encrypted payloads: files, texts              │
    ├──────────────────────────────────────────────►│
```

With no shared network the connection starts over Bluetooth Classic
(RFCOMM) instead of TCP; once the share is accepted the phone offers its
Wi-Fi hotspot (`BANDWIDTH_UPGRADE_NEGOTIATION`), the computer joins it,
and the connection moves to a TCP socket there, keeping its keys and
sequence numbers.

The wire schemas live in `crates/sendling-proto/proto/`. Decisions and
their reasons live in [`AGENTS.md`](AGENTS.md).

## Development

```sh
nix develop                     # toolchain, just, crate2nix, dbus, avahi, adb
just lint                       # fmt + clippy
just test
nix develop .#targets -c cargo clippy --target x86_64-pc-windows-msvc
nix build .#sendling-cli-windows   # Windows exe, cross-built from Linux
just cargo-nix                  # after changing Cargo.lock
cargo test -p sendling snapshots -- --ignored   # every screen to target/snapshots/
```

Builds are split per crate and cached on `cache.sergioribera.rs` (attic);
the flake config adds the substituter.

## Disclaimer

Sendling is an independent project, not affiliated with or endorsed by
Google. Quick Share and Android are trademarks of Google LLC. Sendling
implements the protocol for interoperability and ships none of Google's
code, fonts or artwork.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
