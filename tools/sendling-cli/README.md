# sendling-cli

Command-line Quick Share for Linux, Windows and macOS: receive from and
send to Android devices on the same network.

```sh
sendling-cli --name "My laptop" receive --out ~/Downloads
sendling-cli discover
sendling-cli send --to Pixel photo.jpg album/
sendling-cli send --to Pixel --text https://example.com
sendling-cli send --addr 192.168.1.20:41233 a.pdf
sendling-cli ble-scan
```

The phone must be visible to "Everyone" or have its share sheet open.
Ctrl-C during a transfer cancels it; while idle it quits.
`RUST_LOG=sendling=debug` shows every protocol step.

**Firewall:** allow mDNS (UDP 5353) and the receive port; pin the port
with `receive --port 42000`.

On Linux, building needs `pkg-config` and libdbus (BlueZ).

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
