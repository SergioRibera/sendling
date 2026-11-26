//! `sendling-cli`: drive the protocol stack against real devices.
//!
//! ```text
//! sendling-cli receive --out ~/Downloads        # visible to everyone on the LAN
//! sendling-cli discover                         # list Quick Share devices
//! sendling-cli send --to Pixel photo.jpg        # send to the first match
//! sendling-cli send --addr 192.168.1.20:41233 a.pdf
//! ```
//!
//! `RUST_LOG=sendling=debug` shows every frame decision.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use sendling_connections::mdns::{Advertiser, Discovery, DiscoveryEvent, MdnsError};
use sendling_connections::{
    ConnectionError, EndpointId, LanListener, LocalEndpoint, ServiceId, ServiceInfoError,
    WifiLanServiceInfo, accept, connect,
};
use sendling_share::{
    Advertisement, AdvertisementError, DeviceType, FileToSend, SendOutcome, ShareError, receive,
    send,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;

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
    },
    /// List Quick Share devices advertising on the LAN.
    Discover {
        #[arg(long, default_value_t = 10)]
        seconds: u64,
    },
    /// Send files to a device.
    Send {
        /// Name (case-insensitive substring) of the device to send to.
        #[arg(long, conflicts_with = "addr", required_unless_present = "addr")]
        to: Option<String>,
        /// Address of the device, skipping discovery.
        #[arg(long)]
        addr: Option<SocketAddr>,
        #[arg(required = true)]
        files: Vec<PathBuf>,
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
        Command::Receive { out, yes, port } => receive_loop(&cli.name, out, yes, port).await,
        Command::Discover { seconds } => discover(Duration::from_secs(seconds)).await,
        Command::Send { to, addr, files } => send_files(&cli.name, to, addr, files).await,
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
    })
}

async fn receive_loop(name: &str, out: PathBuf, yes: bool, port: u16) -> Result<(), CliError> {
    // Installed before advertising, so a stop request is never missed.
    let mut shutdown = Shutdown::install();
    let listener = LanListener::bind(port).map_err(CliError::Listen)?;
    let port = listener.port();
    let local = local_endpoint(name)?;
    let info = WifiLanServiceInfo::new(ServiceId::NEARBY_SHARING, local.id, local.info.clone())?;
    let _advertiser = Advertiser::start(ServiceId::NEARBY_SHARING, &info, port)?;
    println!(
        "Visible as {name:?} (endpoint {}), port {port}. Ctrl-C to stop.",
        local.id
    );

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let (socket, peer) = tokio::select! {
            accepted = listener.accept() => accepted.map_err(CliError::Listen)?,
            () = shutdown.wait() => return Ok(()),
        };
        tracing::info!(%peer, "incoming connection");
        // One share at a time: the prompt reads stdin.
        if let Err(err) = handle_incoming(socket, &out, yes, &mut stdin).await {
            eprintln!("share from {peer} failed: {err}");
        }
    }
}

async fn handle_incoming(
    socket: TcpStream,
    out: &std::path::Path,
    yes: bool,
    stdin: &mut tokio::io::Lines<BufReader<tokio::io::Stdin>>,
) -> Result<(), CliError> {
    let share = receive(accept(socket).await?).await?;
    let offer = share.offer();
    println!(
        "\n{} ({:?}) wants to send — PIN {}",
        offer.sender_name.as_deref().unwrap_or("unknown device"),
        offer.sender_device,
        share.pin()
    );
    for file in &offer.files {
        println!(
            "  file {} ({} bytes, {})",
            file.name, file.size, file.mime_type
        );
    }
    for text in &offer.texts {
        println!("  text {:?}", text.title);
    }
    if offer.unsupported > 0 {
        println!(
            "  + {} item(s) this build cannot receive",
            offer.unsupported
        );
    }

    let accepted = yes || {
        println!("Accept? [y/N]");
        let answer = stdin.next_line().await.map_err(CliError::Stdin)?;
        matches!(answer.as_deref().map(str::trim), Some("y" | "Y" | "yes"))
    };
    if !accepted {
        share.reject().await?;
        println!("Declined.");
        return Ok(());
    }
    let received = share.accept(out).await?;
    for path in received.files {
        println!("Saved {}", path.display());
    }
    for text in received.texts {
        println!("Text: {text}");
    }
    Ok(())
}

async fn discover(duration: Duration) -> Result<(), CliError> {
    let mut discovery = Discovery::start(ServiceId::NEARBY_SHARING)?;
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    // A record resolves again for every interface it arrives on.
    let mut seen = std::collections::HashSet::new();
    loop {
        tokio::select! {
            () = &mut deadline => return Ok(()),
            event = discovery.next() => match event {
                Some(DiscoveryEvent::Found(found)) if !seen.insert(found.fullname.clone()) => {}
                Some(DiscoveryEvent::Found(found)) => {
                    let ad = Advertisement::parse(&found.info.endpoint_info).ok();
                    println!(
                        "{:<24} {:<10} {} {:?}",
                        ad.as_ref().and_then(|a| a.name.as_deref()).unwrap_or("(hidden)"),
                        format!("{:?}", ad.as_ref().map_or(DeviceType::Unknown, |a| a.device_type)),
                        found.info.endpoint_id,
                        found.addresses.iter().filter(|a| a.is_ipv4()).collect::<Vec<_>>(),
                    );
                }
                Some(DiscoveryEvent::Lost { fullname }) => tracing::debug!(%fullname, "lost"),
                None => return Ok(()),
            },
        }
    }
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
    println!("Found {name:?} at {addresses:?}");
    Ok(addresses)
}

async fn send_files(
    name: &str,
    to: Option<String>,
    addr: Option<SocketAddr>,
    paths: Vec<PathBuf>,
) -> Result<(), CliError> {
    let mut files = Vec::with_capacity(paths.len());
    for path in &paths {
        files.push(FileToSend::from_path(path).await?);
    }
    let addresses = match (addr, to) {
        (Some(addr), _) => vec![addr],
        (None, Some(to)) => find(&to).await?,
        (None, None) => unreachable!("invariant: clap requires --to or --addr"),
    };
    // Prefer IPv4: link-local IPv6 needs a scope the record may not carry.
    let mut ordered = addresses;
    ordered.sort_by_key(SocketAddr::is_ipv6);

    let mut last_error = None;
    for address in ordered {
        match TcpStream::connect(address).await {
            Ok(socket) => {
                let pending = connect(socket, &local_endpoint(name)?).await?;
                let outcome = send(pending, &files, |pin| {
                    println!("PIN {pin} — accept on the other device");
                })
                .await?;
                match outcome {
                    SendOutcome::Delivered => println!("Delivered."),
                    SendOutcome::Declined(why) => println!("Declined ({why})."),
                }
                return Ok(());
            }
            Err(err) => last_error = Some(CliError::Connect(address, err)),
        }
    }
    Err(last_error.unwrap_or_else(|| CliError::NotFound("an address".into())))
}

/// Ctrl-C, or SIGTERM on Unix. Returning lets the advertiser drop and send
/// the mDNS goodbye, so peers forget us at once instead of listing a stale
/// entry.
struct Shutdown {
    #[cfg(unix)]
    terminate: Option<tokio::signal::unix::Signal>,
}

impl Shutdown {
    fn install() -> Self {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let terminate = signal(SignalKind::terminate())
                .inspect_err(|err| tracing::warn!("cannot watch SIGTERM: {err}"))
                .ok();
            Self { terminate }
        }
        #[cfg(not(unix))]
        Self {}
    }

    async fn wait(&mut self) {
        #[cfg(unix)]
        if let Some(terminate) = &mut self.terminate {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
        let _ = tokio::signal::ctrl_c().await;
    }
}
