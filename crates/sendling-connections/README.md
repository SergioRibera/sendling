# sendling-connections

Nearby Connections, the transport Quick Share runs on, over Wi-Fi LAN.

- `ServiceId`, `EndpointId`, `WifiLanServiceInfo`: how an endpoint names
  itself on the network (mDNS instance name and TXT record).
- `mdns` (default feature): advertise an endpoint and discover others.
- `connect` / `accept`: the connection handshake on a socket
  (`ConnectionRequest`, UKEY2, `ConnectionResponse`), ending in a
  `PendingConnection` whose authentication token the upper layer shows
  before accepting or rejecting.
- `Connection`: the encrypted channel, with byte and file payloads,
  keep-alives and disconnection handled.
- `Transport`: the medium is a trait object, so other media can plug in;
  `LanListener` accepts TCP on IPv4 and IPv6 with one port.

mDNS records carry IPv4 addresses only, on interfaces that reach the LAN:
Android gives up on an IPv6 link-local address that does not answer yet.

Needs a tokio runtime: each connection runs a reader and a writer task.

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
