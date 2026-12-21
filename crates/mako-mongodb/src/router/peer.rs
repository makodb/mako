//! A startup-approved, single-member peer on the same machine. Never
//! resolve a hostname or open a socket from an addShard argument.
use super::*;
use crate::{codec, operation, wire};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub(crate) struct Peer {
    pub(crate) config: bool,
    pub(crate) address: String,
    socket: SocketAddr,
}

fn failed(message: &'static str) -> Error {
    Error::new(96, "OperationFailed", message)
}

fn network(_: std::io::Error) -> Error {
    Error::new(
        6,
        "HostUnreachable",
        "Cannot reach the configured shard peer",
    )
}

fn invalid() -> Error {
    failed("Unexpected reply from the configured shard peer")
}

impl Peer {
    pub(crate) fn parse(address: &str, config: bool) -> std::result::Result<Self, String> {
        let syntax = "expected replicaSet/localhost:port or replicaSet/127.0.0.1:port";
        let (set, member) = address.split_once('/').ok_or(syntax)?;
        let (host, service) = member.split_once(':').ok_or(syntax)?;
        let port = service.parse::<u16>().map_err(|_| syntax)?;
        if !matches!(host, "localhost" | "127.0.0.1")
            || port == 0
            || service != port.to_string()
            || set.is_empty()
            || set
                .bytes()
                .any(|c| c.is_ascii_whitespace() || b"/,\0".contains(&c))
        {
            return Err(syntax.to_owned());
        }
        Ok(Self {
            config,
            address: address.to_owned(),
            socket: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        })
    }

    pub(crate) fn check_listener(&self, address: SocketAddr, config_server: bool) -> Result<()> {
        if config_server == self.config
            || address.ip() != Ipv4Addr::LOCALHOST
            || self.socket == address
        {
            return Err(Error::bad_value(
                "shard peers require distinct IPv4 loopback listeners and complementary roles",
            ));
        }
        Ok(())
    }

    pub(crate) fn set(&self) -> &str {
        self.address.split_once('/').expect("parsed address").0
    }

    pub(crate) fn option(&self) -> &'static str {
        if self.config {
            "makoConfig"
        } else {
            "makoShard"
        }
    }

    /// Verify both the listener's replica identity and the configured
    /// reciprocal address before allowing a catalog or data operation.
    fn connect(&self, local: &str) -> Result<Session> {
        let mut session = Session::open(self.socket)?;
        let hello = session.checked(&doc! {"hello": 1, "$db": "admin"})?;
        let member = self.address.split_once('/').expect("parsed address").1;
        if hello.get_str("setName") != Ok(self.set())
            || hello.get_str("me") != Ok(member)
            || hello.get_bool("isWritablePrimary") != Ok(true)
            || !hello
                .get_array("hosts")
                .is_ok_and(|hosts| hosts.len() == 1 && hosts[0].as_str() == Some(member))
        {
            return Err(failed(
                "The configured peer is not the expected writable primary",
            ));
        }
        let options = session.checked(&doc! {"getCmdLineOpts": 1, "$db": "admin"})?;
        let sharding = options
            .get_document("parsed")
            .and_then(|p| p.get_document("sharding"))
            .map_err(|_| invalid())?;
        let (role, key) = if self.config {
            ("configsvr", "makoShard")
        } else {
            ("shardsvr", "makoConfig")
        };
        if sharding.get_str("clusterRole") != Ok(role) || sharding.get_str(key) != Ok(local) {
            return Err(failed("The peer is not configured for this cluster"));
        }
        Ok(session)
    }

    pub(super) fn check_empty(&self, local: &str) -> Result<()> {
        let mut session = self.connect(local)?;
        let result = session.checked(&doc! {"listDatabases":1, "nameOnly": true, "$db":"admin"})?;
        for entry in result.get_array("databases").map_err(|_| invalid())? {
            let db = entry
                .as_document()
                .and_then(|d| d.get_str("name").ok())
                .ok_or_else(invalid)?;
            if !matches!(db, "admin" | "config" | "local") {
                return Err(failed("The new shard must be empty"));
            }
        }
        Ok(())
    }

    pub(super) fn membership(&self, node: &Node) -> Result<Document> {
        if !node.writable_primary() {
            return Ok(doc! {"ok":1.0,"enabled":false});
        }
        let (local, _) = node.config_address()?;
        let mut session = self.connect(&local)?;
        let result = session.checked(&doc! {"find":"shards", "filter":{"host":&local},
        "limit":2, "$db":"config"})?;
        let cursor = result.get_document("cursor").map_err(|_| invalid())?;
        if cursor.get_i64("id") != Ok(0) || cursor.get_str("ns") != Ok("config.shards") {
            return Err(invalid());
        }
        let batch = cursor.get_array("firstBatch").map_err(|_| invalid())?;
        match batch.as_slice() {
            [] => Ok(doc! {"enabled":false,"ok":1.0}),
            [Bson::Document(shard)]
                if shard.get_str("host") == Ok(&local) && shard.get_i32("state") == Ok(1) =>
            {
                let name = shard.get_str("_id").map_err(|_| invalid())?;
                Ok(
                    doc! {"enabled":true,"shardName":name,"configServer":&self.address,
                    "versions":{},"ok":1.0},
                )
            }
            _ => Err(invalid()),
        }
    }
}

struct Session {
    stream: TcpStream,
    deadline: Instant,
    sequence: i32,
}

impl Session {
    fn open(socket: SocketAddr) -> Result<Self> {
        let limit = Duration::from_secs(5);
        let wait = operation::remaining_time().unwrap_or(limit).min(limit);
        let deadline = Instant::now() + wait;
        let stream = TcpStream::connect_timeout(&socket, wait).map_err(network)?;
        Ok(Self {
            stream,
            deadline,
            sequence: 0,
        })
    }

    fn wait(&self) -> Result<Duration> {
        operation::check_wait()?;
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|t| !t.is_zero())
            .ok_or_else(|| Error::new(89, "NetworkTimeout", "Timed out waiting for shard peer"))
    }

    fn receive(&mut self, mut bytes: &mut [u8]) -> Result<()> {
        while !bytes.is_empty() {
            self.stream
                .set_read_timeout(Some(self.wait()?))
                .map_err(network)?;
            let n = self.stream.read(bytes).map_err(network)?;
            if n == 0 {
                return Err(invalid());
            }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }

    fn exchange(&mut self, request: &Document) -> Result<Document> {
        let body = codec::encode(request)?;
        if body.len() > crate::MAX_MESSAGE_BYTES - 21 {
            return Err(Error::bad_value("shard message too large"));
        }
        self.sequence += 1;
        let size = 21 + body.len();
        let mut message = Vec::with_capacity(size);
        for word in [size as i32, self.sequence, 0, wire::OP_MSG, 0] {
            message.extend_from_slice(&word.to_le_bytes());
        }
        message.push(0);
        message.extend_from_slice(&body);
        self.stream
            .set_write_timeout(Some(self.wait()?))
            .map_err(network)?;
        self.stream.write_all(&message).map_err(network)?;
        // This channel negotiates no compression, checksums or response streams.
        let mut header = [0; 21];
        self.receive(&mut header)?;
        let size = i32::from_le_bytes(header[..4].try_into().unwrap());
        if !(26..=crate::MAX_MESSAGE_BYTES as i32).contains(&size)
            || header[8..12] != self.sequence.to_le_bytes()
            || header[12..16] != wire::OP_MSG.to_le_bytes()
            || header[16..] != [0; 5]
        {
            return Err(invalid());
        }
        let mut data = vec![0; size as usize - header.len()];
        self.receive(&mut data)?;
        if data[..4] != (size - 21).to_le_bytes() {
            return Err(invalid());
        }
        codec::decode(&data).map_err(|_| invalid())
    }

    fn checked(&mut self, request: &Document) -> Result<Document> {
        let reply = self.exchange(request)?;
        if reply.get_f64("ok") != Ok(1.0) && reply.get_i32("ok") != Ok(1) {
            return Err(failed("Cannot verify shard peer"));
        }
        Ok(reply)
    }
}
