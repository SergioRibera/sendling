//! Frames captured from Quick Share for Windows (device name replaced).

use sendling_proto::{Message, connections::OfflineFrame};

/// `ConnectionRequest` whose `endpoint_name` holds the endpoint info, which
/// is not UTF-8.
const CONNECTION_REQUEST: &str = "0801128a0108011285010a043144324f122106d40d529be30a4e97b0a8093dd220b9e50f4445534b544f502d4558414d504c4520cda5bbdb0228052802322106d40d529be30a4e97b0a8093dd220b9e50f4445534b544f502d4558414d504c453a0d080130ffffffffffffffffff0140882748b0ea0162170a045332363710011a00220b563320656e64706f696e74";

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex literal"))
        .collect()
}

#[test]
fn connection_request_with_binary_endpoint_name_decodes() {
    let frame = OfflineFrame::decode(unhex(CONNECTION_REQUEST).as_slice()).expect("decodes");
    let request = frame
        .v1
        .and_then(|v1| v1.connection_request)
        .expect("a connection request");
    assert_eq!(request.endpoint_id.as_deref(), Some("1D2O"));
    assert_eq!(request.endpoint_name, request.endpoint_info);
}
