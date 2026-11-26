# sendling-ble

Quick Share over Bluetooth LE: discovery and wake-up, never data.

- `FastInit` (`0xFE2C`): what a device about to share broadcasts so
  receivers nearby wake up (Android shows "a device nearby is sharing")
  and start advertising.
- `NearbyAdvertisement` (`0xFEF3`): how a Quick Share device announces its
  endpoint over BLE, in the regular form (with the device name, needs
  extended advertising) or the fast form. The connection then goes over
  Wi-Fi LAN with the same endpoint id.
- `BleScanner` hears both; `BleAdvertiser` broadcasts either.

| | Scan | Advertise |
|---|---|---|
| Linux (BlueZ) | yes | yes |
| Windows (WinRT) | yes | yes |
| macOS (CoreBluetooth) | yes | no: apps cannot advertise service data (`BleError::Unsupported`) |

Needs a tokio runtime; scanners and advertisers stop when dropped.

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
