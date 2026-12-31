//! Loopback TCP addresses for tests that start, stop and restart servers.
//!
//! A TCP probe alone loses its reservation as soon as a server takes over.
//! Hold the same **UDP** port until process exit, even across gaps between
//! listeners. The kernel arbitrates claims across test binaries, including
//! ones with different temporary directories, and releases them on a crash.
//! Exclude ports Linux may assign to bind(0) or outgoing connections.
//! Keep this protocol in sync with the Python launchers in mako_test_ports.py.

use std::fs::read_to_string;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::ops::RangeInclusive;
use std::sync::{LazyLock, Mutex};

// Stay clear of the default MongoDB endpoints used in simulated topologies.
const FIRST: u16 = 16_384;
const COUNT: u16 = 26_000 - FIRST;
const _: () = assert!(FIRST >= 1024 && FIRST + COUNT <= 32_768);
static CLAIMS: Mutex<Vec<UdpSocket>> = Mutex::new(Vec::new());
static AUTOMATIC: LazyLock<AutomaticPorts> = LazyLock::new(|| {
    AutomaticPorts::parse(
        &read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .expect("read ip_local_port_range"),
        &read_to_string("/proc/sys/net/ipv4/ip_local_reserved_ports")
            .expect("read ip_local_reserved_ports"),
    )
});

struct AutomaticPorts {
    local: RangeInclusive<u16>,
    reserved: Vec<RangeInclusive<u16>>,
}

impl AutomaticPorts {
    fn parse(local: &str, reserved: &str) -> Self {
        let mut bounds = local.split_whitespace().map(|s| s.parse::<u16>().unwrap());
        let local = bounds.next().unwrap()..=bounds.next().unwrap();
        let reserved = reserved
            .trim()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (lo, hi) = s.split_once('-').unwrap_or((s, s));
                lo.parse().unwrap()..=hi.parse().unwrap()
            })
            .collect();
        Self { local, reserved }
    }

    fn contains(&self, port: u16) -> bool {
        self.local.contains(&port) && !self.reserved.iter().any(|r| r.contains(&port))
    }
}

/// Keep the TCP listener too when a fixture needs a live or occupied port.
pub fn listener() -> TcpListener {
    // Spread fresh-process tests across the range. Correctness depends only
    // on the exclusive binds, even if two processes start at the same port.
    let mut claims = CLAIMS.lock().unwrap();
    let offset = (std::process::id().wrapping_mul(127) % u32::from(COUNT)) as u16;
    let (claim, socket) = reserve((offset + claims.len() as u16) % COUNT, &AUTOMATIC);
    claims.push(claim);
    socket
}

fn bind(port: u16) -> io::Result<(UdpSocket, TcpListener)> {
    let addr = (Ipv4Addr::LOCALHOST, port);
    Ok((UdpSocket::bind(addr)?, TcpListener::bind(addr)?))
}

fn reserve(start: u16, automatic: &AutomaticPorts) -> (UdpSocket, TcpListener) {
    for i in 0..COUNT {
        let port = FIRST + (start + i) % COUNT;
        if automatic.contains(port) {
            continue;
        }
        match bind(port) {
            Ok(pair) => return pair,
            Err(e) if e.kind() == ErrorKind::AddrInUse => continue,
            Err(e) => panic!("cannot reserve loopback port {port}: {e}"),
        }
    }
    panic!(
        "no free loopback test ports in {FIRST}-{} outside automatic allocation \
         (ip_local_port_range {:?}, ip_local_reserved_ports {:?})",
        FIRST + COUNT - 1,
        automatic.local,
        automatic.reserved
    )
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
    fn automatic_ports_exclude_linux_reservations() {
        let github =
            AutomaticPorts::parse("32768\t60999\n", "32768-35100,37000-37400,40000-64999\n");
        for port in 0..=u16::MAX {
            assert_eq!(
                github.contains(port),
                matches!(port, 35101..=36999 | 37401..=39999)
            );
        }
        let custom = AutomaticPorts::parse("10000 50000", "16385,16387-16389");
        assert!(custom.contains(FIRST));
        assert!(!custom.contains(FIRST + 1));
        assert!(custom.contains(FIRST + 2));
        assert!(!custom.contains(FIRST + 3));
        assert!(!custom.contains(FIRST + 5));
        assert!(custom.contains(FIRST + 6));
    }

    #[test]
    #[should_panic(expected = "no free loopback test ports in 16384-25999")]
    fn refuses_to_fall_back_to_an_automatic_port() {
        reserve(0, &AutomaticPorts::parse("1024 65535", "\n"));
    }

    #[test]
    fn skips_an_unrelated_tcp_listener() {
        let (claim, busy) = reserve(0, &AUTOMATIC);
        let addr = busy.local_addr().unwrap();
        drop(claim);
        let (_, next) = reserve(addr.port() - FIRST, &AUTOMATIC);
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
            assert!(!AUTOMATIC.contains(addr.port()));
        }
    }

    #[test]
    fn another_process_skips_an_offline_server() {
        const PARENT: &str = "MAKO_TEST_PARENT_PORT";
        if let Ok(value) = std::env::var(PARENT) {
            let port = value.parse::<u16>().unwrap();
            // Try the parent's exact candidate first, with its TCP socket free.
            let (_, next) = reserve(port - FIRST, &AUTOMATIC);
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

    #[test]
    fn rust_and_python_servers_restart_during_outgoing_connections() {
        // The Rust parent keeps half the claims across its children's
        // restarts. Each child obtains the other half from the Python API.
        let status = Command::new("python3")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-B", "test_restarts.py"])
            .args((0..128).map(|_| socket_addr().port().to_string()))
            .status()
            .unwrap();
        assert!(status.success(), "{status}");
    }
}
