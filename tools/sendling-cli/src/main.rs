//! `sendling-cli`: drive the protocol stack against real devices.
//!
//! ```text
//! sendling-cli receive --out ~/Downloads        # visible to everyone on the LAN
//! sendling-cli discover                         # list Quick Share devices
//! sendling-cli send --to Pixel photo.jpg album/ # files and folders
//! sendling-cli send --to Pixel --text https://sergioribera.rs
//! sendling-cli send --addr 192.168.1.20:41233 a.pdf
//! ```
//!
//! Ctrl-C during a transfer cancels it; while idle it quits.
//! `RUST_LOG=sendling=debug` shows every frame decision.

mod ble;
mod progress;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use sendling_ble::{BluetoothAddress, Rfcomm};
use sendling_connections::mdns::{Advertiser, Discovery, DiscoveryEvent, MdnsError};
use sendling_connections::{
    ConnectionError, EndpointId, LanListener, LocalEndpoint, Mediums, PendingConnection, ServiceId,
    ServiceInfoError, WifiLanServiceInfo, accept, connect,
};
use sendling_share::{
    Advertisement, AdvertisementError, Decline, DeviceType, SendOutcome, Share, ShareError,
    receive, send,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;

use crate::progress::ProgressLine;

#[derive(Debug, Parser)]
#[command(version, about = "Quick Share compatible transfers from the terminal")]
struct Cli {
    /// Name other devices see.
    #[arg(long, global = true, env = "SENDLING_NAME", default_value = "Sendling")]
    name: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Advertise to everyone on the LAN and receive shares.
    Receive {
        /// Where received files go.
        #[arg(long, default_value = ".")]
        out: PathBuf,
        /// Accept every share without asking.
        #[arg(long)]
        yes: bool,
        /// TCP port to listen on (0 = any). Fix it to open it in a firewall.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Wait this many seconds before answering a share (tests how long
        /// a sender keeps a pending share alive).
        #[arg(long, default_value_t = 0)]
        answer_delay: u64,
        /// Also accept over Bluetooth Classic (RFCOMM), announcing this
        /// adapter's address; large shares then ask for the sender's hotspot.
        #[arg(long)]
        bluetooth: bool,
        /// Do not publish on the LAN (mDNS): phones have to come over
        /// Bluetooth. For testing transfers without a shared network.
        #[arg(long, requires = "bluetooth")]
        no_lan: bool,
    },
    /// List Quick Share devices advertising on the LAN.
    Discover {
        #[arg(long, default_value_t = 10)]
        seconds: u64,
    },
    /// Listen over Bluetooth: Quick Share devices announcing themselves and
    /// devices nearby opening their share sheet.
    BleScan {
        #[arg(long, default_value_t = 30)]
        seconds: u64,
    },
    /// Send files, folders and texts to a device.
    Send {
        /// Do not broadcast Fast Initiation over Bluetooth while looking for
        /// the device (it wakes nearby Android receivers up).
        #[arg(long)]
        no_fast_init: bool,
        /// Name (case-insensitive substring) of the device to send to.
        #[arg(
            long,
            conflicts_with_all = ["addr", "bluetooth"],
            required_unless_present_any = ["addr", "bluetooth"]
        )]
        to: Option<String>,
        /// Address of the device, skipping discovery.
        #[arg(long, conflicts_with = "bluetooth")]
        addr: Option<SocketAddr>,
        /// Bluetooth address (`AA:BB:CC:DD:EE:FF`, from `ble-scan`): connect
        /// over RFCOMM and move to a faster medium if the device offers one.
        #[arg(long, value_parser = parse_mac)]
        bluetooth: Option<BluetoothAddress>,
        /// A text or link to send; repeatable.
        #[arg(long = "text")]
        texts: Vec<String>,
        /// Files and folders to send.
        #[arg(required_unless_present = "texts")]
        paths: Vec<PathBuf>,
    },
}

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error("cannot listen for connections")]
    Listen(#[source] std::io::Error),
    #[error("cannot connect to {0}")]
    Connect(SocketAddr, #[source] std::io::Error),
    #[error("invalid device name")]
    Name(#[from] AdvertisementError),
    #[error("invalid advertisement")]
    ServiceInfo(#[from] ServiceInfoError),
    #[error(transparent)]
    Mdns(#[from] MdnsError),
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error(transparent)]
    Share(#[from] ShareError),
    #[error("no device matching {0:?} found")]
    NotFound(String),
    #[error("cannot read the answer")]
    Stdin(#[source] std::io::Error),
    #[error(transparent)]
    Ble(#[from] sendling_ble::BleError),
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "sendling=info,warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let result = match cli.command {
        Command::Receive {
            out,
            yes,
            port,
            answer_delay,
            bluetooth,
            no_lan,
        } => {
            let options = ReceiveOptions {
                out,
                yes,
                answer_delay: Duration::from_secs(answer_delay),
                bluetooth,
                no_lan,
            };
            receive_loop(&cli.name, port, &options).await
        }
        Command::Discover { seconds } => discover(Duration::from_secs(seconds)).await,
        Command::BleScan { seconds } => ble::scan_for(Duration::from_secs(seconds)).await,
        Command::Send {
            no_fast_init,
            to,
            addr,
            bluetooth,
            texts,
            paths,
        } => {
            // Wakes nearby Android receivers while we look for them; a
            // machine without Bluetooth still sends.
            let _fast_init = if no_fast_init || to.is_none() {
                None
            } else {
                ble::announce_sharing().await
            };
            match bluetooth {
                Some(peer) => send_over_bluetooth(&cli.name, peer, texts, paths).await,
                None => send_share(&cli.name, to, addr, texts, paths).await,
            }
        }
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            let mut source = std::error::Error::source(&err);
            while let Some(cause) = source {
                eprintln!("  caused by: {cause}");
                source = cause.source();
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn local_endpoint(name: &str) -> Result<LocalEndpoint, CliError> {
    Ok(LocalEndpoint {
        id: EndpointId::random(),
        name: name.to_owned(),
        info: Advertisement::visible(name, DeviceType::Laptop)?.to_endpoint_info(),
        mediums: Mediums::WIFI_LAN,
    })
}

/// Resolves on Ctrl-C; the transfer it is passed to is canceled.
async fn ctrl_c() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[derive(Debug)]
struct ReceiveOptions {
    out: PathBuf,
    yes: bool,
    answer_delay: Duration,
    bluetooth: bool,
    no_lan: bool,
}

async fn receive_loop(name: &str, port: u16, options: &ReceiveOptions) -> Result<(), CliError> {
    // Installed before advertising, so a stop request is never missed.
    let mut shutdown = Shutdown::install();
    let listener = LanListener::bind(port).map_err(CliError::Listen)?;
    let port = listener.port();
    let local = local_endpoint(name)?;
    let rfcomm = if options.bluetooth {
        Some(Rfcomm::start().await?)
    } else {
        None
    };
    let info = WifiLanServiceInfo::new(ServiceId::NEARBY_SHARING, local.id, local.info.clone())?;
    let _advertiser = if options.no_lan {
        None
    } else {
        Some(Advertiser::start(ServiceId::NEARBY_SHARING, &info, port)?)
    };
    let _nearby = ble::watch_nearby().await;
    let _ble_endpoint =
        ble::announce_endpoint(local.id, &local.info, rfcomm.as_ref().map(Rfcomm::address)).await;
    println!(
        "Visible as {name:?} (endpoint {}), port {port}{}. Ctrl-C to stop.",
        local.id,
        if rfcomm.is_some() {
            ", and over Bluetooth"
        } else {
            ""
        }
    );

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let bluetooth = async {
            match &rfcomm {
                Some(rfcomm) => rfcomm.accept().await,
                None => std::future::pending().await,
            }
        };
        let (pending, peer, over_bluetooth) = tokio::select! {
            accepted = listener.accept() => {
                let (socket, peer) = accepted.map_err(CliError::Listen)?;
                tracing::info!(%peer, "incoming connection");
                (accept(socket).await, peer.to_string(), false)
            }
            Some((stream, peer)) = bluetooth => {
                let peer = peer.map(|b| format!("{b:02X}")).join(":");
                tracing::info!(%peer, "incoming Bluetooth connection");
                (accept(stream).await, peer, true)
            }
            () = shutdown.wait() => return Ok(()),
        };
        // One share at a time: the prompt reads stdin.
        let result = match pending {
            Ok(pending) => {
                let pending = if over_bluetooth {
                    pending.upgrade_with(local.id, Arc::new(sendling_wifi::JoinOffers))
                } else {
                    pending
                };
                handle_incoming(pending, over_bluetooth, options, &mut stdin).await
            }
            Err(err) => Err(err.into()),
        };
        match result {
            Ok(()) => {}
            Err(err @ CliError::Connection(ConnectionError::ClosedWithoutRequest)) => {
                tracing::debug!(%peer, "{err}");
            }
            Err(err) => eprintln!("share from {peer} failed: {err}"),
        }
    }
}

async fn handle_incoming(
    pending: PendingConnection,
    over_bluetooth: bool,
    options: &ReceiveOptions,
    stdin: &mut tokio::io::Lines<BufReader<tokio::io::Stdin>>,
) -> Result<(), CliError> {
    let mut share = receive(pending).await?;
    if over_bluetooth {
        share.prefer_hotspot();
    }
    let offer = share.offer();
    println!(
        "\n{} ({:?}) wants to send — PIN {}",
        offer.sender_name.as_deref().unwrap_or("unknown device"),
        offer.sender_device,
        share.pin()
    );
    for file in &offer.files {
        let folder = file
            .parent_folder
            .as_deref()
            .map(|f| format!("{f}/"))
            .unwrap_or_default();
        println!(
            "  file {folder}{} ({}, {})",
            file.name,
            progress::bytes(u64::try_from(file.size).unwrap_or_default()),
            file.mime_type
        );
    }
    for text in &offer.texts {
        println!("  text {:?}", text.title);
    }
    for network in &offer.wifi {
        println!("  Wi-Fi {:?} ({:?})", network.ssid, network.security);
    }
    if offer.unsupported > 0 {
        println!(
            "  + {} item(s) this build cannot receive",
            offer.unsupported
        );
    }
    if offer.is_unsupported() {
        share.decline(Decline::UnsupportedAttachmentType).await?;
        println!("Declined: nothing here can be received.");
        return Ok(());
    }
    let space = share.space(&options.out).await?;
    if !space.fits() {
        share.decline(Decline::NotEnoughSpace).await?;
        println!(
            "Declined: it needs {}, only {} free in {}.",
            progress::bytes(space.needed),
            progress::bytes(space.available),
            options.out.display()
        );
        return Ok(());
    }

    if !options.answer_delay.is_zero() {
        println!("Answering in {:?}…", options.answer_delay);
        tokio::time::sleep(options.answer_delay).await;
    }
    let accepted = options.yes || {
        println!("Accept? [y/N]");
        let answer = stdin.next_line().await.map_err(CliError::Stdin)?;
        matches!(answer.as_deref().map(str::trim), Some("y" | "Y" | "yes"))
    };
    if !accepted {
        share.reject().await?;
        println!("Declined.");
        return Ok(());
    }

    let mut line = ProgressLine::default();
    let received = share
        .accept(&options.out, |p| line.update(p), ctrl_c())
        .await;
    line.finish();
    let received = match received {
        Err(ShareError::CanceledLocally) => {
            println!("Canceled.");
            return Ok(());
        }
        Err(ShareError::Canceled) => {
            println!("Canceled by the sender.");
            return Ok(());
        }
        other => other?,
    };
    for path in received.files {
        println!("Saved {}", path.display());
    }
    for text in received.texts {
        println!("Text: {text}");
    }
    // Printed: the user asked for this network on their own terminal.
    for network in received.wifi {
        println!(
            "Wi-Fi {:?} ({:?}{}), password: {}",
            network.ssid,
            network.security,
            if network.hidden { ", hidden" } else { "" },
            network.password
        );
    }
    Ok(())
}

async fn discover(duration: Duration) -> Result<(), CliError> {
    let mut discovery = Discovery::start(ServiceId::NEARBY_SHARING)?;
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    // A record resolves again per interface and address family; print each
    // device once, as soon as an IPv4 address is known, the rest at the end.
    let mut devices: HashMap<String, (String, DeviceType, EndpointId, Vec<SocketAddr>, bool)> =
        HashMap::new();
    loop {
        tokio::select! {
            () = &mut deadline => break,
            event = discovery.next() => match event {
                Some(DiscoveryEvent::Found(found)) => {
                    let ad = Advertisement::parse(&found.info.endpoint_info).ok();
                    let entry = devices.entry(found.fullname.clone()).or_insert_with(|| {
                        (
                            ad.as_ref().and_then(|a| a.name.clone()).unwrap_or_else(|| "(hidden)".into()),
                            ad.as_ref().map_or(DeviceType::Unknown, |a| a.device_type),
                            found.info.endpoint_id,
                            Vec::new(),
                            false,
                        )
                    });
                    for address in found.addresses {
                        if !entry.3.contains(&address) {
                            entry.3.push(address);
                        }
                    }
                    if !entry.4 && entry.3.iter().any(SocketAddr::is_ipv4) {
                        entry.4 = true;
                        print_device(entry);
                    }
                }
                Some(DiscoveryEvent::Lost { fullname }) => tracing::debug!(%fullname, "lost"),
                None => break,
            },
        }
    }
    for entry in devices.values().filter(|entry| !entry.4) {
        print_device(entry);
    }
    Ok(())
}

fn print_device(
    (name, device, id, addresses, _): &(String, DeviceType, EndpointId, Vec<SocketAddr>, bool),
) {
    let v4: Vec<_> = addresses.iter().filter(|a| a.is_ipv4()).collect();
    let shown = if v4.is_empty() {
        addresses.iter().collect()
    } else {
        v4
    };
    println!("{name:<24} {:<10} {id} {shown:?}", format!("{device:?}"));
}

async fn find(target: &str) -> Result<Vec<SocketAddr>, CliError> {
    let mut discovery = Discovery::start(ServiceId::NEARBY_SHARING)?;
    let wanted = target.to_lowercase();
    let search = async {
        while let Some(event) = discovery.next().await {
            let DiscoveryEvent::Found(found) = event else {
                continue;
            };
            let name = Advertisement::parse(&found.info.endpoint_info)
                .ok()
                .and_then(|ad| ad.name)
                .unwrap_or_default();
            if name.to_lowercase().contains(&wanted) {
                return Some((name, found));
            }
        }
        None
    };
    let (name, found) = tokio::time::timeout(Duration::from_secs(15), search)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| CliError::NotFound(target.to_owned()))?;

    // Address records trickle in per interface; keep what arrives shortly
    // after the first resolution.
    let mut addresses = found.addresses;
    let more = async {
        while let Some(event) = discovery.next().await {
            if let DiscoveryEvent::Found(again) = event
                && again.fullname == found.fullname
            {
                for address in again.addresses {
                    if !addresses.contains(&address) {
                        addresses.push(address);
                    }
                }
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_millis(1500), more).await;
    println!("Found {name:?}");
    Ok(addresses)
}

async fn send_share(
    name: &str,
    to: Option<String>,
    addr: Option<SocketAddr>,
    texts: Vec<String>,
    paths: Vec<PathBuf>,
) -> Result<(), CliError> {
    let mut share = Share {
        texts,
        ..Share::default()
    };
    for path in &paths {
        share.add_path(path).await?;
    }
    let mut addresses = match (addr, to) {
        (Some(addr), _) => vec![addr],
        (None, Some(to)) => find(&to).await?,
        (None, None) => unreachable!("invariant: clap requires --to or --addr"),
    };
    // Prefer IPv4: it is what Quick Share itself dials.
    addresses.sort_by_key(SocketAddr::is_ipv6);

    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(socket) => {
                let pending = connect(socket, &local_endpoint(name)?).await?;
                return send_to(pending, &share).await;
            }
            Err(err) => last_error = Some(CliError::Connect(address, err)),
        }
    }
    Err(last_error.unwrap_or_else(|| CliError::NotFound("an address".into())))
}

async fn send_to(pending: PendingConnection, share: &Share) -> Result<(), CliError> {
    let mut line = ProgressLine::default();
    let outcome = send(
        pending,
        share,
        |pin| println!("PIN {pin} — accept on the other device"),
        |p| line.update(p),
        ctrl_c(),
    )
    .await;
    line.finish();
    let outcome = match outcome {
        Err(ShareError::Canceled) => {
            println!("Canceled by the receiver.");
            return Ok(());
        }
        other => other?,
    };
    match outcome {
        SendOutcome::Delivered => println!("Delivered."),
        SendOutcome::Declined(why) => println!("Declined ({why:?})."),
        SendOutcome::Canceled => println!("Canceled."),
    }
    Ok(())
}

/// Ctrl-C, or SIGTERM on Unix (and the console closing on Windows, which
/// tokio reports as Ctrl-C). Returning lets the advertiser drop and send the
/// mDNS goodbye, so peers forget us at once instead of listing a stale entry.
#[cfg(unix)]
struct Shutdown {
    terminate: Option<tokio::signal::unix::Signal>,
}

#[cfg(unix)]
impl Shutdown {
    fn install() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        let terminate = signal(SignalKind::terminate())
            .inspect_err(|err| tracing::warn!("cannot watch SIGTERM: {err}"))
            .ok();
        Self { terminate }
    }

    async fn wait(&mut self) {
        match &mut self.terminate {
            Some(terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            None => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
}

#[cfg(not(unix))]
struct Shutdown;

#[cfg(not(unix))]
impl Shutdown {
    const fn install() -> Self {
        Self
    }

    #[expect(
        clippy::needless_pass_by_ref_mut,
        reason = "same interface as the Unix one, which needs the signal stream mutably"
    )]
    async fn wait(&mut self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Connect over Bluetooth Classic (RFCOMM) and send; the receiver may move
/// the connection to a faster medium once it accepts.
async fn send_over_bluetooth(
    name: &str,
    peer: BluetoothAddress,
    texts: Vec<String>,
    paths: Vec<PathBuf>,
) -> Result<(), CliError> {
    let mut share = Share {
        texts,
        ..Share::default()
    };
    for path in &paths {
        share.add_path(path).await?;
    }
    let rfcomm = Rfcomm::start().await?;
    println!("Connecting over Bluetooth…");
    let stream = rfcomm.connect(peer).await?;
    let mut local = local_endpoint(name)?;
    local.mediums = Mediums {
        bluetooth: true,
        wifi_hotspot_client: true,
        supports_5_ghz: true,
        ..Mediums::WIFI_LAN
    };
    let pending = connect(stream, &local)
        .await?
        .upgrade_with(local.id, Arc::new(sendling_wifi::JoinOffers));
    send_to(pending, &share).await
}

/// `AA:BB:CC:DD:EE:FF` → bytes in that order.
fn parse_mac(text: &str) -> Result<BluetoothAddress, String> {
    let bytes: Vec<u8> = text
        .split(':')
        .map(|part| u8::from_str_radix(part, 16))
        .collect::<Result<_, _>>()
        .map_err(|err| format!("not a Bluetooth address: {err}"))?;
    BluetoothAddress::try_from(bytes).map_err(|_| "a Bluetooth address has 6 bytes".to_owned())
}
