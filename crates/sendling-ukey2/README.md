# sendling-ukey2

The UKEY2 handshake (P-256) and the D2D SecureMessage channel
(AES-256-CBC + HMAC-SHA256) that Quick Share and Nearby Connections use to
encrypt every frame after the connection request.

One connection goes through:

1. `Initiator::start` → `ClientInit`, sent by the device that dials.
2. `Responder::handle_client_init` → `ServerInit`.
3. `Initiator::handle_server_init` → `ClientFinished` + `Handshake`.
4. `AwaitingClientFinished::handle_client_finished` → `Handshake`.
5. `Handshake::into_connection` → `D2dConnection`, which seals and opens
   every later frame (`D2dSealer` / `D2dOpener` when the two directions
   live on different tasks).

The handshake also yields the authentication token both sides turn into
the 4-digit PIN shown on screen.

Pure Rust (RustCrypto), no runtime, no I/O: bytes in, bytes out.

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
