//! Full shares between two in-process devices over loopback TCP.

use std::future::pending;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sendling_connections::{
    EndpointId, LocalEndpoint, Mediums, PendingConnection, accept, connect,
};
use sendling_share::{
    Advertisement, Decline, DeviceType, IncomingShare, Progress, SendOutcome, Share, ShareError,
    WifiNetwork, WifiSecurity, receive, send,
};
use tokio::net::{TcpListener, TcpStream};

#[expect(
    clippy::unwrap_used,
    reason = "test helper: a panic is the failure report"
)]
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sendling-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A connected pair: the receiver runs `on_receive` on the incoming share,
/// the sender gets the pending connection.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: a panic is the failure report"
)]
async fn pair<F, Fut, T>(on_receive: F) -> (PendingConnection, tokio::task::JoinHandle<T>)
where
    F: FnOnce(IncomingShare) -> Fut + Send + 'static,
    Fut: Future<Output = T> + Send,
    T: Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let receiver = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let share = receive(accept(socket).await.unwrap()).await.unwrap();
        on_receive(share).await
    });
    let local = LocalEndpoint {
        id: EndpointId::random(),
        name: "laptop".into(),
        info: Advertisement::visible("Laptop", DeviceType::Laptop)
            .unwrap()
            .to_endpoint_info(),
        mediums: Mediums::WIFI_LAN,
    };
    let pending = connect(TcpStream::connect(address).await.unwrap(), &local)
        .await
        .unwrap();
    (pending, receiver)
}

#[tokio::test(flavor = "multi_thread")]
async fn files_folders_and_texts_reach_the_receiver() {
    let source_dir = scratch("src");
    let target_dir = scratch("dst");
    let content: Vec<u8> = (0..700_000_u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(source_dir.join("photo.jpg"), &content).unwrap();
    std::fs::create_dir_all(source_dir.join("album/day 1")).unwrap();
    std::fs::write(source_dir.join("album/a.txt"), b"a").unwrap();
    std::fs::write(source_dir.join("album/day 1/b.txt"), b"bb").unwrap();
    // An existing file with the same name must not be overwritten.
    std::fs::write(target_dir.join("photo.jpg"), b"keep me").unwrap();

    let mut share = Share::default();
    share.add_path(&source_dir.join("photo.jpg")).await.unwrap();
    share.add_path(&source_dir.join("album")).await.unwrap();
    share.texts.push("https://sergioribera.rs".into());

    let receiver_dir = target_dir.clone();
    let (connection, receiver) = pair(|share| async move {
        let offer = share.offer().clone();
        let pin = share.pin().to_owned();
        let last = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&last);
        let received = share
            .accept(
                &receiver_dir,
                move |p| *seen.lock().unwrap() = Some(p),
                pending(),
            )
            .await
            .unwrap();
        let last = *last.lock().unwrap();
        (offer, pin, received, last)
    })
    .await;

    let mut sender_pin = String::new();
    let mut sender_last = None;
    let outcome = send(
        connection,
        &share,
        |pin| sender_pin = pin.to_owned(),
        |p| sender_last = Some(p),
        pending(),
    )
    .await
    .unwrap();
    let (offer, receiver_pin, delivered, receiver_last) = receiver.await.unwrap();

    assert!(matches!(outcome, SendOutcome::Delivered));
    assert_eq!(sender_pin, receiver_pin);
    assert_eq!(offer.sender_name.as_deref(), Some("Laptop"));
    assert_eq!(offer.files.len(), 3);
    let total = 700_000 + 1 + 2 + 23;
    let done = Some(Progress {
        transferred: total,
        total,
    });
    assert_eq!(sender_last, done);
    assert_eq!(receiver_last, done);

    assert_eq!(
        std::fs::read(target_dir.join("photo (1).jpg")).unwrap(),
        content
    );
    assert_eq!(
        std::fs::read(target_dir.join("photo.jpg")).unwrap(),
        b"keep me"
    );
    assert_eq!(std::fs::read(target_dir.join("album/a.txt")).unwrap(), b"a");
    assert_eq!(
        std::fs::read(target_dir.join("album/day 1/b.txt")).unwrap(),
        b"bb"
    );
    assert_eq!(delivered.files.len(), 3);
    assert_eq!(delivered.texts, ["https://sergioribera.rs"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_reaches_the_sender() {
    let source_dir = scratch("decline");
    std::fs::write(source_dir.join("notes.txt"), b"hi").unwrap();
    let mut share = Share::default();
    share.add_path(&source_dir.join("notes.txt")).await.unwrap();

    let (connection, receiver) = pair(|share| async move {
        share.decline(Decline::NotEnoughSpace).await.unwrap();
    })
    .await;
    let outcome = send(connection, &share, |_| {}, |_| {}, pending())
        .await
        .unwrap();
    receiver.await.unwrap();
    assert!(matches!(
        outcome,
        SendOutcome::Declined(Decline::NotEnoughSpace)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn receiver_cancel_stops_the_sender_and_removes_partial_files() {
    let source_dir = scratch("cancel-src");
    let target_dir = scratch("cancel-dst");
    std::fs::write(source_dir.join("big.bin"), vec![7_u8; 8 * 1024 * 1024]).unwrap();
    let mut share = Share::default();
    share.add_path(&source_dir.join("big.bin")).await.unwrap();

    let receiver_dir = target_dir.clone();
    let (connection, receiver) = pair(|share| async move {
        let (first_chunk, cancel) = tokio::sync::oneshot::channel::<()>();
        let mut first_chunk = Some(first_chunk);
        share
            .accept(
                &receiver_dir,
                move |_| {
                    if let Some(tx) = first_chunk.take() {
                        let _ = tx.send(());
                    }
                },
                async {
                    let _ = cancel.await;
                },
            )
            .await
    })
    .await;
    let result = send(connection, &share, |_| {}, |_| {}, pending()).await;
    let receiver_result = receiver.await.unwrap();

    assert!(matches!(receiver_result, Err(ShareError::CanceledLocally)));
    assert!(
        matches!(result, Err(ShareError::Canceled | ShareError::Disconnected)),
        "sender: {result:?}"
    );
    assert!(std::fs::read_dir(&target_dir).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn sender_cancel_reaches_the_receiver() {
    let source_dir = scratch("sender-cancel");
    let target_dir = scratch("sender-cancel-dst");
    std::fs::write(source_dir.join("big.bin"), vec![1_u8; 8 * 1024 * 1024]).unwrap();
    let mut share = Share::default();
    share.add_path(&source_dir.join("big.bin")).await.unwrap();

    let receiver_dir = target_dir.clone();
    let (connection, receiver) =
        pair(|share| async move { share.accept(&receiver_dir, |_| {}, pending()).await }).await;
    let (started, cancel) = tokio::sync::oneshot::channel::<()>();
    let mut started = Some(started);
    let outcome = send(
        connection,
        &share,
        |_| {},
        move |_| {
            if let Some(tx) = started.take() {
                let _ = tx.send(());
            }
        },
        async {
            let _ = cancel.await;
        },
    )
    .await
    .unwrap();
    let receiver_result = receiver.await.unwrap();

    assert!(matches!(outcome, SendOutcome::Canceled));
    assert!(matches!(
        receiver_result,
        Err(ShareError::Canceled | ShareError::Disconnected)
    ));
    assert!(std::fs::read_dir(&target_dir).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_larger_than_the_disk_is_declined_for_space() {
    let source_dir = scratch("space-src");
    let target_dir = scratch("space-dst");
    // Sparse: claims more than the disk has free without using it.
    let free = fs4::available_space(&target_dir).unwrap();
    let path = source_dir.join("too-big.bin");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(free + (1 << 30))
        .unwrap();
    let mut share = Share::default();
    share.add_path(&path).await.unwrap();

    let receiver_dir = target_dir.clone();
    let (connection, receiver) = pair(|share| async move {
        let space = share.space(&receiver_dir).await.unwrap();
        let accepted = share.accept(&receiver_dir, |_| {}, pending()).await;
        (space, accepted)
    })
    .await;
    let outcome = send(connection, &share, |_| {}, |_| {}, pending())
        .await
        .unwrap();
    let (space, accepted) = receiver.await.unwrap();

    assert!(!space.fits());
    assert!(matches!(accepted, Err(ShareError::NotEnoughSpace { .. })));
    assert!(matches!(
        outcome,
        SendOutcome::Declined(Decline::NotEnoughSpace)
    ));
    assert!(std::fs::read_dir(&target_dir).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wifi_network_reaches_the_receiver_with_its_password() {
    let network = WifiNetwork {
        ssid: "Casa 5G".into(),
        security: WifiSecurity::Sae,
        password: "correct horse battery".into(),
        hidden: true,
    };
    let share = Share {
        wifi: vec![network.clone()],
        ..Share::default()
    };
    let target_dir = scratch("wifi");
    let (connection, receiver) = pair(|share| async move {
        let offer = share.offer().clone();
        let received = share.accept(&target_dir, |_| {}, pending()).await.unwrap();
        (offer, received)
    })
    .await;

    let outcome = send(connection, &share, |_| {}, |_| {}, pending())
        .await
        .unwrap();
    let (offer, delivered) = receiver.await.unwrap();

    assert!(matches!(outcome, SendOutcome::Delivered));
    assert_eq!(offer.wifi.len(), 1);
    assert_eq!(offer.wifi[0].ssid, "Casa 5G");
    assert_eq!(offer.wifi[0].security, WifiSecurity::Sae);
    assert_eq!(delivered.wifi, [network]);
}
