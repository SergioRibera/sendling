//! Both ends of a connection over a loopback TCP socket.

use std::future::Future;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use sendling_connections::{
    ConnectionEvent, DisconnectReason, EndpointId, LocalEndpoint, Mediums, Membership, PayloadId,
    UpgradeError, UpgradeOffer, Upgrader, accept, connect,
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
        mediums: Mediums::WIFI_LAN,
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
        mediums: Mediums::WIFI_LAN,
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

/// Already on the offered network: nothing to join.
struct SameNetwork;

impl Upgrader for SameNetwork {
    fn join<'a>(
        &'a self,
        _offer: &'a UpgradeOffer,
    ) -> Pin<Box<dyn Future<Output = Result<Membership, UpgradeError>> + Send + 'a>> {
        Box::pin(async { Ok(Box::new(()) as Membership) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_moves_to_wifi_lan_and_keeps_its_encryption() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let local = LocalEndpoint {
        id: EndpointId::from(*b"HOST"),
        name: "host".into(),
        info: Vec::new(),
        mediums: Mediums::WIFI_LAN,
    };

    let joiner = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut connection = accept(socket)
            .await
            .unwrap()
            .upgrade_with(EndpointId::from(*b"JOIN"), Arc::new(SameNetwork))
            .accept()
            .await
            .unwrap();
        let mut received = Vec::new();
        while received.len() < 2 {
            match connection.next_event().await.unwrap() {
                ConnectionEvent::Bytes { data, .. } => received.push(data),
                other => panic!("unexpected {other:?}"),
            }
        }
        // Answer on the new channel too.
        connection
            .handle()
            .send_bytes(b"pong".to_vec())
            .await
            .unwrap();
        received
    });

    // The first channel goes through a proxy, cut once the connection moved:
    // what follows can only travel on the new socket.
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_address = proxy.local_addr().unwrap();
    let relay = tokio::spawn(async move {
        let (mut inbound, _) = proxy.accept().await.unwrap();
        let mut outbound = TcpStream::connect(address).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
    });
    let mut host = connect(TcpStream::connect(proxy_address).await.unwrap(), &local)
        .await
        .unwrap()
        .accept()
        .await
        .unwrap();
    let handle = host.handle();
    handle.send_bytes(b"before".to_vec()).await.unwrap();
    let upgrade = TcpListener::bind("127.0.0.1:0").await.unwrap();
    handle
        .offer_wifi_lan(upgrade, Ipv4Addr::LOCALHOST)
        .await
        .unwrap();
    // Let both sides drain the old channel, then cut it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    relay.abort();
    handle.send_bytes(b"after".to_vec()).await.unwrap();

    let received = joiner.await.unwrap();
    assert_eq!(received, [b"before".to_vec(), b"after".to_vec()]);
    match host.next_event().await.unwrap() {
        ConnectionEvent::Bytes { data, .. } => assert_eq!(data, b"pong"),
        other => panic!("unexpected {other:?}"),
    }
}
