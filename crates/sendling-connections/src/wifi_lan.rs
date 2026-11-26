//! The Wi-Fi LAN listener.
//!
//! Peers pick any address from the mDNS record, IPv6 link-local included, so
//! the listener must take both families on one port. Two sockets with
//! `IPV6_V6ONLY` set behave the same on Linux, macOS and Windows (whose
//! defaults for a dual-stack `[::]` socket differ).

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::{TcpListener, TcpStream};

const BACKLOG: i32 = 128;

/// Accepts Wi-Fi LAN connections on IPv4 and, when available, IPv6.
#[derive(Debug)]
pub struct LanListener {
    v4: TcpListener,
    v6: Option<TcpListener>,
    port: u16,
}

impl LanListener {
    /// Listen on `port` (0 picks one) on every IPv4 and IPv6 address.
    ///
    /// IPv6 is best effort: a host without it still gets an IPv4 listener.
    ///
    /// # Errors
    /// The IPv4 socket cannot be bound.
    pub fn bind(port: u16) -> io::Result<Self> {
        let v4 = listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
        let port = v4.local_addr()?.port();
        let v6 = match listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))) {
            Ok(listener) => Some(listener),
            Err(err) => {
                tracing::warn!("no IPv6 listener on port {port}: {err}");
                None
            }
        };
        Ok(Self { v4, v6, port })
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The next connection, from either family.
    ///
    /// # Errors
    /// Accepting failed.
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        match &self.v6 {
            Some(v6) => tokio::select! {
                accepted = self.v4.accept() => accepted,
                accepted = v6.accept() => accepted,
            },
            None => self.v4.accept().await,
        }
    }
}

fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    // Restarting the receiver right after a transfer must not fail on
    // sockets still in TIME_WAIT. Not on Windows, where SO_REUSEADDR lets
    // another process bind the same port.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    socket.listen(BACKLOG)?;
    TcpListener::from_std(socket.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_both_families_on_one_port() {
        let listener = LanListener::bind(0).unwrap();
        let port = listener.port();
        for address in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        ] {
            if address.is_ipv6() && listener.v6.is_none() {
                continue;
            }
            let (connected, accepted) =
                tokio::join!(TcpStream::connect(address), listener.accept());
            connected.unwrap();
            assert_eq!(accepted.unwrap().1.is_ipv6(), address.is_ipv6());
        }
    }
}
