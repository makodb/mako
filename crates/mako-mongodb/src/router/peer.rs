//! A startup-approved, single-member peer on the same machine. Never
//! resolve a hostname or open a socket from an addShard argument.
use super::*;
use crate::{codec, operation, wire};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

mod batches;
mod catalog;
pub(crate) use catalog::{read_distribution, read_indexes};
mod decision;
mod evacuation;
mod indexes;
pub(crate) use batches::Batch;
pub(crate) use decision::{coordinate, recover, Outcome};
pub(super) use evacuation::evacuate;
pub(crate) use indexes::IndexChange;
mod ranges;
mod transaction;
pub(crate) use transaction::Route as TransactionRoute;
mod transfer;
pub(crate) use ranges::gather;

pub(crate) struct Peer {
    pub(crate) config: bool,
    pub(crate) address: String,
    socket: SocketAddr,
    changes: RwLock<()>,
    decisions: decision::Decisions,
    offers: evacuation::Offers,
    transfer: transfer::Transfer,
}

pub(crate) fn internal(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    name: &str,
    command: &Document,
) -> Option<Result<Document>> {
    decision::internal(node, store, worker, name, command)
        .or_else(|| evacuation::internal(node, store, worker, name, command))
}

pub(crate) enum Admission<'a> {
    Command { _guard: RwLockReadGuard<'a, ()> },
    Change { _guard: RwLockWriteGuard<'a, ()> },
}

/// Admission may overlap a short read, including an operation observer.
/// Wait for that read to finish without blocking behind a long-running
/// command indefinitely. No storage transaction is open at this point.
fn acquire<T>(mut attempt: impl FnMut() -> std::sync::TryLockResult<T>) -> Result<T> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match attempt() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < until => {
                operation::check_wait()?;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return Err(conflict()),
        }
    }
}

/// Do not let a routed write start between the peer catalog check and
/// the local catalog commit. No storage lock is held across the network.
pub(crate) fn admit<'a>(node: &'a Node, name: &str) -> Result<Option<Admission<'a>>> {
    let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config && active()) else {
        return Ok(None);
    };
    // A move acquires the gate briefly at admission and publication.
    // Its initiator and its cancellation must never hold a reader slot.
    let name = canonical(name);
    if matches!(
        name,
        "moveCollection" | "abortMoveCollection" | "hello" | "isMaster"
    ) {
        return Ok(None);
    }
    let guard = if matches!(
        name,
        "movePrimary"
            | "changePrimary"
            | "addShard"
            | "removeShard"
            | "transitionToDedicatedConfigServer"
            | "transitionFromDedicatedConfigServer"
            | "createIndexes"
            | "dropIndexes"
            | "moveChunk"
            | "moveRange"
            | "commitTransaction"
    ) {
        Admission::Change {
            _guard: acquire(|| peer.changes.try_write())?,
        }
    } else {
        Admission::Command {
            _guard: acquire(|| peer.changes.try_read())?,
        }
    };
    if matches!(
        name,
        "movePrimary"
            | "changePrimary"
            | "addShard"
            | "removeShard"
            | "transitionToDedicatedConfigServer"
            | "transitionFromDedicatedConfigServer"
            | "reshardCollection"
            | "unshardCollection"
            | "shardCollection"
            | "renameCollection"
            | "drop"
            | "dropDatabase"
            | "collMod"
            | "createIndexes"
            | "dropIndexes"
            | "moveChunk"
            | "moveRange"
            | "convertToCapped"
            | "refineCollectionShardKey"
            | "untrackUnshardedCollection"
    ) && peer.transfer.active()?
    {
        return Err(conflict());
    }
    Ok(Some(guard))
}

fn conflict() -> Error {
    Error::new(
        117,
        "ConflictingOperationInProgress",
        "Shard placement is busy",
    )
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
            changes: RwLock::new(()),
            decisions: decision::Decisions::default(),
            offers: evacuation::Offers::default(),
            transfer: transfer::Transfer::default(),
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

    pub(super) fn check_recipient(&self, local: &str) -> Result<()> {
        self.connect(local).map(drop)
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

    pub(crate) fn membership(&self, node: &Node) -> Result<Document> {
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
        self.send(&codec::encode(request)?, None)
    }

    fn send(&mut self, body: &[u8], sequence: Option<(&str, &[Bson])>) -> Result<Document> {
        self.sequence += 1;
        let size = 21 + body.len();
        if size > crate::MAX_MESSAGE_BYTES {
            return Err(Error::bad_value("shard message too large"));
        }
        let mut message = Vec::with_capacity(size);
        for word in [size as i32, self.sequence, 0, wire::OP_MSG, 0] {
            message.extend_from_slice(&word.to_le_bytes());
        }
        message.push(0);
        message.extend_from_slice(body);
        if let Some((name, rows)) = sequence {
            message.push(1);
            let start = message.len();
            message.extend_from_slice(&[0; 4]);
            message.extend_from_slice(name.as_bytes());
            message.push(0);
            for row in rows {
                let entry = row.as_document().ok_or_else(invalid)?;
                message.extend_from_slice(&codec::encode(entry)?);
                if message.len() > crate::MAX_MESSAGE_BYTES {
                    return Err(Error::bad_value("shard sequence too large"));
                }
            }
            let end = message.len();
            message[start..start + 4].copy_from_slice(&((end - start) as i32).to_le_bytes());
            message[..4].copy_from_slice(&(end as i32).to_le_bytes());
        }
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

fn unavailable() -> Error {
    failed("The selected primary has no matching configured data member")
}

/// An empty read or a non-upserting update must not allocate a primary.
fn creates_namespace(name: &str, command: &Document) -> bool {
    match canonical(name) {
        "create" => true,
        "createIndexes" => command.get_array("indexes").is_ok_and(|a| !a.is_empty()),
        "insert" => command.get_array("documents").is_ok_and(|a| !a.is_empty()),
        "update" => command.get_array("updates").is_ok_and(|a| {
            a.iter().any(|u| {
                u.as_document()
                    .is_some_and(|u| u.get_bool("upsert") == Ok(true))
            })
        }),
        "findAndModify" => command.contains_key("update") && command.get_bool("upsert") == Ok(true),
        _ => false,
    }
}

/// The router owns placement. The selected member owns the write result,
/// cursors, session checks and acknowledgments. Avoid a second execution
/// or a second acknowledgment on the config member.
pub(crate) fn route(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    name: &str,
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Option<Document>> {
    if !active() || command.get_bool("help") == Ok(true) {
        return Ok(None);
    }
    let db = command.get_str("$db").unwrap_or("admin");
    if matches!(db, "admin" | "config" | "local") {
        return Ok(None);
    }
    if command.get_bool("autocommit") == Ok(false)
        && command.contains_key("txnNumber")
        && node.initialized()
    {
        // The session checks and routing for each statement, including
        // its terminal admin command, belong to transaction_command.
        return Ok(None);
    }
    let coll = command
        .get_str(if name == "getMore" {
            "collection"
        } else {
            name
        })
        .ok();
    let (target, assign) = store.read_transaction(worker, |tx| {
        if let Some(coll) = coll {
            if let Some(map) = tx.distributed(db, coll)? {
                return Ok((ranges::route(&map, canonical(name), command)?, false));
            }
        }
        let target = tx.remote_target(db, coll)?;
        if target.is_none()
            && node.shard_peer.is_some()
            && coll.is_some_and(|c| !c.is_empty())
            && creates_namespace(name, command)
        {
            if let Some((_, address)) = tx.new_remote_primary(db)? {
                return Ok((Some((address, false)), true));
            }
        }
        Ok((target, false))
    })?;
    let Some((address, placed)) = target else {
        return Ok(None);
    };
    if placed && matches!(canonical(name), "drop" | "create") {
        return Err(Error::unsupported(
            "Cannot change a remote collection's placement locally",
        ));
    }
    let peer = node
        .shard_peer
        .as_ref()
        .filter(|peer| !peer.config && peer.address == address)
        .ok_or_else(unavailable)?;
    if !matches!(
        canonical(name),
        "find"
            | "getMore"
            | "killCursors"
            | "aggregate"
            | "count"
            | "distinct"
            | "insert"
            | "update"
            | "delete"
            | "findAndModify"
            | "listCollections"
            | "listIndexes"
            | "create"
            | "createIndexes"
            | "dropIndexes"
            | "drop"
    ) || command.contains_key("autocommit")
        || command.contains_key("startTransaction")
    {
        return Err(Error::unsupported(
            "Command outside the remote unsharded database profile",
        ));
    }
    // Verify the startup peer before publishing a new primary. Recheck
    // ownership atomically, then send the write on the verified socket.
    let mut session = peer.connect(&node.config_address()?.0)?;
    if assign {
        store.transaction(worker, |tx| {
            tx.enable_database(db, None)?;
            if tx.remote_target(db, coll)? != Some((address.clone(), false)) {
                return Err(conflict());
            }
            Ok(())
        })?;
    }
    let reply = send_command(&mut session, name, command, raw, sequences)?;
    if name == "createIndexes" {
        let mut envelope = reply.clone();
        envelope.insert("raw", doc! {address:reply});
        return Ok(Some(envelope));
    }
    Ok(Some(reply))
}

fn forward(
    peer: &Peer,
    node: &Node,
    name: &str,
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Document> {
    let mut session = peer.connect(&node.config_address()?.0)?;
    send_command(&mut session, name, command, raw, sequences)
}

fn send_command(
    session: &mut Session,
    name: &str,
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Document> {
    if sequences {
        let field = match name {
            "insert" => "documents",
            "update" => "updates",
            "delete" => "deletes",
            _ => return Err(Error::bad_value("unexpected remote document sequence")),
        };
        let rows = command
            .get_array(field)
            .map_err(|_| Error::bad_value("missing document sequence"))?;
        let body: Document = command
            .iter()
            .filter(|(k, _)| k.as_str() != Some(field))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        session.send(&codec::encode(&body)?, Some((field, rows)))
    } else if let Some(bytes) = raw {
        session.send(bytes, None)
    } else {
        session.exchange(command)
    }
}
