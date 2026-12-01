# sendling-wifi

The computer's own Wi-Fi, for [Sendling](https://github.com/SergioRibera/sendling):

- the network it is on, with its password, to share it (`current`,
  `current_ssid`);
- joining a network someone shared (`connect`), or joining one only for
  as long as a transfer needs it (`join_temporarily`, used for a phone's
  hotspot);
- change notifications where the system has them (`watch`).

| Platform | Backend |
|---|---|
| Linux | NetworkManager over D-Bus |
| Windows | the Native Wifi API (`wlanapi.dll`) |
| macOS | `networksetup`, `ipconfig` and the keychain |

Reading a password may ask the user (polkit, the keychain). Licensed
under MIT or Apache-2.0, at your option.
