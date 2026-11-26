# sendling-proto

Quick Share wire schemas compiled with [prost]: Nearby Connections offline
frames, Sharing frames, BLE frames, UKEY2 and SecureMessage.

The `.proto` sources ship in the crate and are compiled with [protox], so
building needs no `protoc` and no C++ toolchain (Windows cross builds and
macOS included).

```rust
use sendling_proto::{Message, connections::OfflineFrame};

let frame = OfflineFrame::default();
let bytes = frame.encode_to_vec();
assert_eq!(OfflineFrame::decode(bytes.as_slice()).unwrap(), frame);
```

Entry points:

| Module | Package |
|---|---|
| `connections` | `location.nearby.connections` |
| `sharing` | `nearby.sharing.service.proto` |
| `sharing_enums` | `location.nearby.proto.sharing` |
| `securegcm` | UKEY2 messages |
| `securemessage` | SecureMessage envelopes |

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.

[prost]: https://crates.io/crates/prost
[protox]: https://crates.io/crates/protox
