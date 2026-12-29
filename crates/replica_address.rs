//! The Raft host and the transaction protocol share this dependency-free
//! module. Neither layer depends on the other or resolves DNS for a member.
use std::net::{Ipv4Addr, SocketAddrV4};

/// A listener may bind all interfaces or let the OS select a port. Neither
/// choice identifies a server to its peers.
pub fn listener(text: &str) -> Result<String, &'static str> {
    parse(text, true)
}

pub fn advertised(text: &str) -> Result<String, &'static str> {
    parse(text, false)
}

fn parse(text: &str, bind: bool) -> Result<String, &'static str> {
    const IPV4: &str = "expected a numeric IPv4 address and port (for example 127.0.0.1:8000)";
    const PORT: &str = "expected a decimal port in the range 0 through 65535";
    if text.len() > 512 {
        return Err("address too long (maximum 512 bytes)");
    }
    let (ip, port) = text.rsplit_once(':').ok_or(IPV4)?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| IPV4)?;
    if !port.bytes().all(|c| c.is_ascii_digit()) {
        return Err(PORT);
    }
    let port: u16 = port.parse().map_err(|_| PORT)?;
    if ip.is_multicast() {
        return Err("multicast address cannot identify a server");
    }
    if !bind && ip.is_unspecified() {
        return Err(
            "wildcard address is only valid for a listener, supply an advertised IPv4 address",
        );
    }
    if !bind && port == 0 {
        return Err("advertised address requires a nonzero port");
    }
    Ok(SocketAddrV4::new(ip, port).to_string())
}
