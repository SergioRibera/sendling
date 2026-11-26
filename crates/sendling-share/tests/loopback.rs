//! A full share between two in-process devices over loopback TCP.

use sendling_connections::{EndpointId, LocalEndpoint, accept, connect};
use sendling_share::{Advertisement, DeviceType, FileToSend, SendOutcome, receive, send};
use tokio::net::{TcpListener, TcpStream};

#[expect(
    clippy::unwrap_used,
    reason = "test helper: a panic is the failure report"
)]
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sendling-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn files_reach_the_receiver() {
    let source_dir = scratch("src");
    let target_dir = scratch("dst");
    let content: Vec<u8> = (0..700_000_u32).map(|i| (i % 253) as u8).collect();
    let path = source_dir.join("photo.jpg");
    std::fs::write(&path, &content).unwrap();
    // An existing file with the same name must not be overwritten.
    std::fs::write(target_dir.join("photo.jpg"), b"keep me").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let receiver_dir = target_dir.clone();
    let receiver = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let share = receive(accept(socket).await.unwrap()).await.unwrap();
        let offer = share.offer().clone();
        let pin = share.pin().to_owned();
        (offer, pin, share.accept(&receiver_dir).await.unwrap())
    });

    let local = LocalEndpoint {
        id: EndpointId::random(),
        name: "laptop".into(),
        info: Advertisement::visible("Laptop", DeviceType::Laptop)
            .unwrap()
            .to_endpoint_info(),
    };
    let pending = connect(TcpStream::connect(address).await.unwrap(), &local)
        .await
        .unwrap();
    let mut sender_pin = String::new();
    let files = [FileToSend::from_path(&path).await.unwrap()];
    let outcome = send(pending, &files, |pin| sender_pin = pin.to_owned())
        .await
        .unwrap();
    let (offer, receiver_pin, delivered) = receiver.await.unwrap();

    assert!(matches!(outcome, SendOutcome::Delivered));
    assert_eq!(sender_pin, receiver_pin);
    assert_eq!(offer.sender_name.as_deref(), Some("Laptop"));
    assert_eq!(offer.sender_device, DeviceType::Laptop);
    assert_eq!(offer.files[0].mime_type, "image/jpeg");
    assert_eq!(delivered.files, [target_dir.join("photo (1).jpg")]);
    assert_eq!(std::fs::read(&delivered.files[0]).unwrap(), content);
    assert_eq!(
        std::fs::read(target_dir.join("photo.jpg")).unwrap(),
        b"keep me"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_reaches_the_sender() {
    let source_dir = scratch("decline");
    let path = source_dir.join("notes.txt");
    std::fs::write(&path, b"hi").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let receiver = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        receive(accept(socket).await.unwrap())
            .await
            .unwrap()
            .reject()
            .await
            .unwrap();
    });

    let local = LocalEndpoint {
        id: EndpointId::random(),
        name: String::new(),
        info: Vec::new(),
    };
    let pending = connect(TcpStream::connect(address).await.unwrap(), &local)
        .await
        .unwrap();
    let files = [FileToSend::from_path(&path).await.unwrap()];
    let outcome = send(pending, &files, |_| {}).await.unwrap();
    receiver.await.unwrap();
    assert!(matches!(outcome, SendOutcome::Declined(_)));
}
