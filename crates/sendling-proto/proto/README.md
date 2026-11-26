# Wire schemas

The protobuf schemas Quick Share devices exchange: Nearby Connections
offline frames, the Sharing frames, the BLE frames and UKEY2 /
SecureMessage. The paths mirror the upstream package layout.

`edition = "2024"` files are written as proto2: with explicit presence and
closed enums both encode identically, and prost has no editions support.
