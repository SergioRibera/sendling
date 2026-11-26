# sendling-share

Quick Share sessions on top of
[`sendling-connections`](https://crates.io/crates/sendling-connections):
the part an Android share sheet talks to.

- `Advertisement`: the endpoint info a device advertises and sends in its
  connection request (name, device type, visibility).
- `pin::four_digit_pin`: the code both screens show, from the connection's
  authentication token.
- `receive` → `IncomingShare`: answer a connection, read what the sender
  offers (`Offer`: files, texts, total size), check `space` in the target
  directory, then `accept` into it, `reject`, or `decline` with a reason
  such as not enough space.
- `send` with a `Share` (`FileToSend::from_path`, folders keep their
  layout, plus texts and links): offer it to a receiver and stream it,
  with `Progress` updates and a `SendOutcome`.

```rust
use sendling_share::{Advertisement, DeviceType};

let me = Advertisement::visible("My laptop", DeviceType::Laptop).expect("name fits");
let endpoint_info = me.to_endpoint_info();
```

Received paths are sanitised component by component and never overwrite
an existing file (`name (1).ext`). Cancelling from either side removes the
partial files.

Only "everyone" visibility is implemented: contacts mode needs a Google
account.

Part of [Sendling](https://github.com/SergioRibera/sendling). Licensed
under MIT or Apache-2.0, at your option.
