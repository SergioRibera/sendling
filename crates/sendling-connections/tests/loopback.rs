//! Both ends of a connection over a loopback TCP socket.

use sendling_connections::{
    ConnectionEvent, DisconnectReason, EndpointId, LocalEndpoint, PayloadId, accept, connect,
};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test(flavor = "multi_thread")]
async fn handshake_bytes_file_and_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let local = LocalEndpoint {
        id: EndpointId::from(*b"DIAL"),
        name: "dialer".into(),
        info: vec![1, 2, 3],
    };

    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let pending = accept(socket).await.unwrap();
        let peer = pending.peer().unwrap().clone();
        let token = *pending.auth_token();
        (pending.accept().await.unwrap(), peer, token)
    });

    let pending = connect(TcpStream::connect(address).await.unwrap(), &local)
        .await
        .unwrap();
    let client_token = *pending.auth_token();
    let client = pending.accept().await.unwrap();
    let (mut server, peer, server_token) = server.await.unwrap();

    assert_eq!(client_token, server_token);
    assert_eq!(peer.id, local.id);
    assert_eq!(peer.info, local.info);

    let handle = client.handle();
    handle.send_bytes(b"introduction".to_vec()).await.unwrap();
    let Some(ConnectionEvent::Bytes { data, .. }) = server.next_event().await else {
        panic!("expected a BYTES payload");
    };
    assert_eq!(data, b"introduction");

    // Larger than one chunk, not a multiple of it.
    let file: Vec<u8> = (0..1_300_000_u32).map(|i| (i % 251) as u8).collect();
    let id = PayloadId(42);
    handle
        .send_file(id, "data.bin", file.len() as u64, file.as_slice(), |_| {})
        .await
        .unwrap();
    let mut received = Vec::new();
    loop {
        let Some(ConnectionEvent::FileChunk(chunk)) = server.next_event().await else {
            panic!("expected file chunks");
        };
        assert_eq!(chunk.id, id);
        assert_eq!(chunk.offset, i64::try_from(received.len()).unwrap());
        received.extend_from_slice(&chunk.data);
        if chunk.last {
            break;
        }
    }
    assert_eq!(received, file);

    handle.disconnect().await;
    assert!(matches!(
        server.next_event().await,
        Some(ConnectionEvent::Disconnected(DisconnectReason::Peer))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn rejection_reaches_the_dialer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let local = LocalEndpoint {
        id: EndpointId::random(),
        name: String::new(),
        info: Vec::new(),
    };

    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        accept(socket).await.unwrap().reject().await.unwrap();
    });
    let pending = connect(TcpStream::connect(address).await.unwrap(), &local)
        .await
        .unwrap();
    let result = pending.accept().await;
    server.await.unwrap();
    assert!(matches!(
        result,
        Err(sendling_connections::ConnectionError::PeerRejected)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_closed_without_a_request_is_not_a_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        accept(socket).await
    });
    drop(TcpStream::connect(address).await.unwrap());
    assert!(matches!(
        server.await.unwrap(),
        Err(sendling_connections::ConnectionError::ClosedWithoutRequest)
    ));
}
