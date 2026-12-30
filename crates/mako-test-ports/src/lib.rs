//! Loopback TCP addresses for tests that start, stop and restart servers.
//!
//! A TCP probe alone loses its reservation as soon as a server takes over.
//! Hold the same **UDP** port until process exit, even across gaps between
//! listeners. The kernel arbitrates claims across test binaries, including
//! ones with different temporary directories, and releases them on a crash.
//! Stay below Linux's default ephemeral range so outgoing connections to an
//! offline replica cannot take its future TCP port.

use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::sync::Mutex;

// Stay clear of the default MongoDB endpoints used in simulated topologies.
const FIRST: u16 = 16_384;
const COUNT: u16 = 26_000 - FIRST;
const _: () = assert!(FIRST >= 1024 && FIRST + COUNT <= 32_768);
static CLAIMS: Mutex<Vec<UdpSocket>> = Mutex::new(Vec::new());

/// Keep the TCP listener too when a fixture needs a live or occupied port.
pub fn listener() -> TcpListener {
    // Spread fresh-process tests across the range. Correctness depends only
    // on the exclusive binds, even if two processes start at the same port.
    let mut claims = CLAIMS.lock().unwrap();
    let offset = (std::process::id().wrapping_mul(127) % u32::from(COUNT)) as u16;
    let (claim, socket) = reserve((offset + claims.len() as u16) % COUNT);
    claims.push(claim);
    socket
}

fn bind(port: u16) -> io::Result<(UdpSocket, TcpListener)> {
    let addr = (Ipv4Addr::LOCALHOST, port);
    Ok((UdpSocket::bind(addr)?, TcpListener::bind(addr)?))
}

fn reserve(start: u16) -> (UdpSocket, TcpListener) {
    for i in 0..COUNT {
        let port = FIRST + (start + i) % COUNT;
        match bind(port) {
            Ok(pair) => return pair,
            Err(e) if e.kind() == ErrorKind::AddrInUse => continue,
            Err(e) => panic!("cannot reserve loopback port {port}: {e}"),
        }
    }
    panic!("no free loopback test ports below 32768")
}

/// The caller can hand this address directly to a server or its child process.
pub fn socket_addr() -> SocketAddr {
    listener().local_addr().unwrap()
}

pub fn address() -> String {
    socket_addr().to_string()
}

pub fn addresses(count: usize) -> Vec<String> {
    let addresses: Vec<_> = (0..count).map(|_| address()).collect();
    assert_eq!(
        addresses
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        count
    );
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::process::Command;

    #[test]
    fn skips_an_unrelated_tcp_listener() {
        let (claim, busy) = reserve(0);
        let addr = busy.local_addr().unwrap();
        drop(claim);
        let (_, next) = reserve(addr.port() - FIRST);
        assert_ne!(next.local_addr().unwrap(), addr);
    }

    #[test]
    fn threads_never_reissue_a_closed_port() {
        let workers = [(); 4].map(|_| std::thread::spawn(|| addresses(16)));
        let addresses: HashSet<_> = workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect();
        assert_eq!(addresses.len(), 64);
        for address in addresses {
            let socket = TcpListener::bind(address).unwrap();
            let addr = socket.local_addr().unwrap();
            assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
            assert!((1024..32768).contains(&addr.port()));
        }
    }

    #[test]
    fn another_process_skips_an_offline_server() {
        const PARENT: &str = "MAKO_TEST_PARENT_PORT";
        if let Ok(value) = std::env::var(PARENT) {
            let port = value.parse::<u16>().unwrap();
            // Try the parent's exact candidate first, with its TCP socket free.
            let (_, next) = reserve(port - FIRST);
            assert_ne!(next.local_addr().unwrap().port(), port);
            return;
        }
        let addr = listener().local_addr().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::another_process_skips_an_offline_server"])
            .env(PARENT, addr.port().to_string())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        drop(TcpListener::bind(addr).unwrap());
    }
}
