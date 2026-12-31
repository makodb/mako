use crate::{
    runtime::Message,
    snapshot::{self, Image},
    wire::{self, Envelope, Request as WireRequest, Response},
    Config, Peer, Position,
};
use srpc::client::{deserialize_from, BufferingConfig, Client, FutureAttr};
use srpc::reactor::PollThread;
use srpc::reconnect_policy::ReconnectPolicy;
use srpc::request_options::RequestOptions;
use srpc::request_queue::BytePermit;
use srpc::serializable::{BufferSource, Serialize};
use srpc::server::{PendingRequestGuard, Request, Server, Service, WeakServerConnection};
use std::ffi::CString;
use std::sync::{mpsc, Arc};

#[cfg(test)]
#[path = "transport_history.rs"]
mod history_tests;

pub(crate) struct ReplyToken {
    pub(crate) received: std::time::Instant,
    xid: i64,
    connection: WeakServerConnection,
    _pending: Option<Box<PendingRequestGuard>>,
    isolation: crate::Isolation,
    _bytes: Option<srpc::request_queue::BytePermit>,
}
impl ReplyToken {
    pub fn send(self, response: Response) {
        let response = if self.isolation.active() {
            Response::Error("Raft peer isolated by test hook".into())
        } else {
            response
        };
        if let Some(connection) = self.connection.upgrade() {
            let request = Request {
                body: Vec::new(),
                src: BufferSource::new(std::ptr::null(), 0),
                xid: self.xid,
                pending_guard: None,
            };
            match wire::encode(&response) {
                Ok(bytes) => connection.reply(
                    &request,
                    0,
                    Some(Box::new(move |archive| {
                        Serialize::serialize(&bytes, archive);
                    })),
                ),
                Err(_) => connection.reply(&request, 22, None),
            }
        }
    }
}
struct RpcService {
    tx: mpsc::SyncSender<Message>,
    isolation: crate::Isolation,
    payloads: srpc::request_queue::ByteBudget,
}
impl Service for RpcService {
    fn __reg_to__(&mut self, server: &mut Server, index: usize) -> i32 {
        server.reg_fast_rpc(wire::RPC, index)
    }
    fn __dispatch__(&self, _: i32, mut request: Box<Request>, connection: WeakServerConnection) {
        let permit = self.payloads.reserve(request.body.len());
        let admitted = permit.is_some();
        let token = ReplyToken {
            received: std::time::Instant::now(),
            xid: request.xid,
            connection,
            _pending: request.pending_guard.take(),
            isolation: self.isolation.clone(),
            _bytes: permit,
        };
        if !admitted {
            token.send(Response::Error("Raft inbound byte budget full".into()));
            return;
        }
        if self.isolation.active() {
            token.send(Response::Error("Raft peer isolated by test hook".into()));
            return;
        }
        let decoded = request
            .body
            .get(request.src.pos_..)
            .ok_or_else(|| "invalid RPC cursor".to_string())
            .and_then(wire::decode::<Envelope>);
        match decoded {
            Ok(envelope) => {
                if let Err(failure) = self.tx.try_send(Message::Inbound(envelope, token)) {
                    let (mpsc::TrySendError::Full(message)
                    | mpsc::TrySendError::Disconnected(message)) = failure;
                    if let Message::Inbound(_, token) = message {
                        token.send(Response::Error("Raft inbox full or stopped".into()));
                    }
                }
            }
            Err(error) => token.send(Response::Error(error)),
        }
    }
}
pub(crate) fn listen(
    config: &Config,
    tx: mpsc::SyncSender<Message>,
    poll: Arc<PollThread>,
    isolation: crate::Isolation,
) -> Result<Server, String> {
    let mut server = Server::new(Some(poll));
    server.reg_service(Box::new(RpcService { tx, isolation, payloads: srpc::request_queue::ByteBudget::new(128 << 20) }));
    let address = CString::new(config.listen.as_str()).map_err(|e| e.to_string())?;
    // SAFETY: NUL-terminated address is live for the entire synchronous call.
    let code = unsafe { server.start(address.as_ptr()) };
    if code != 0 {
        return Err(format!("SRPC listen {} failed: {code}", config.listen));
    }
    Ok(server)
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Tag {
    CatchUp {
        ordinal: usize,
        term: u64,
        end: u64,
    },
    LearnerAppend {
        peer: u16,
        term: u64,
        end: u64,
    },
    LearnerSnapshot {
        peer: u16,
        term: u64,
        position: Position,
    },
    Retired,
    Vote {
        campaign: u64,
        peer: u16,
    },
    Append {
        slot: usize,
        term: u64,
        round: u64,
        end: u64,
    },
    Snapshot {
        ordinal: usize,
        peer: u16,
        term: u64,
        position: Position,
    },
    Contact {
        ordinal: usize,
        peer: u16,
        term: u64,
    },
}
pub(crate) struct SnapshotOffer {
    pub image: Image,
    pub term: u64,
    pub fingerprint: Option<[u8; 32]>,
}

pub(crate) enum Job {
    Inspect(mpsc::Sender<crate::PeerStatus>),
    Rpc {
        request: WireRequest,
        tag: Tag,
        permit: Option<BytePermit>,
    },
    Snapshot {
        offer: SnapshotOffer,
        tag: Tag,
        permit: BytePermit,
    },
}

fn connect_peer(client: &Client, address: &CString) -> i32 {
    // Raft schedules the next probe. Queuing an RPC for SRPC reconnect
    // would keep the peer in flight until replay or the RPC timeout.
    client.set_reconnect_policy(&ReconnectPolicy::no_retry());
    let code = client.connect(address.as_ptr(), true);
    if code == 0 {
        // SRPC stores the buffering policy on each new connection.
        client.set_buffering_config(&BufferingConfig::disabled());
    }
    code
}

pub(crate) fn peer_thread(
    config: Config,
    peer: Peer,
    tx: mpsc::SyncSender<Message>,
    poll: Arc<PollThread>,
    isolation: crate::Isolation,
    membership_index: u64,
) -> std::io::Result<(mpsc::SyncSender<Job>, std::thread::JoinHandle<()>)> {
    #[cfg(feature = "test-hooks")]
    let isolation = crate::Isolation {
        peer: peer.id,
        ..isolation
    };
    let (jobs, incoming) = mpsc::sync_channel::<Job>(8);
    let thread =
        crate::runtime::spawn_worker(format!("raft-{}-to-{}", config.group, peer.id), move || {
            let client = Client::create(poll);
            let address = match CString::new(peer.address.as_str()) {
                Ok(a) => a,
                Err(_) => return,
            };
            // One snapshot worker per destination and membership generation.
            // The receiver orders generations before these worker-local IDs.
            let mut transfers = 0u64;
            while let Ok(job) = incoming.recv() {
                let (tag, inspect) = match &job {
                    Job::Rpc { tag, .. } | Job::Snapshot { tag, .. } => (Some(*tag), None),
                    Job::Inspect(reply) => (None, Some(reply.clone())),
                };
                let started = std::time::Instant::now();
                let mut connected = client.connected();
                let connect_error = if !connected && !isolation.active() {
                    let code = connect_peer(&client, &address);
                    connected = code == 0;
                    code
                } else {
                    0
                };
                let result = if isolation.active() {
                    Err("Raft peer isolated by test hook".into())
                } else if connected {
                    match job {
                        Job::Inspect(_) => call(
                            &client,
                            &config,
                            peer.id,
                            WireRequest::Inspect,
                            &isolation,
                            membership_index,
                        ),
                        Job::Rpc {
                            request, permit, ..
                        } => {
                            let result = call(
                                &client,
                                &config,
                                peer.id,
                                request,
                                &isolation,
                                membership_index,
                            );
                            drop(permit);
                            result
                        }
                        Job::Snapshot { offer, permit, .. } => send_snapshot(
                            &client,
                            &config,
                            peer.id,
                            offer,
                            &isolation,
                            (membership_index, &mut transfers),
                            permit,
                        ),
                    }
                } else {
                    Err(format!(
                        "peer {} connect failed: code={connect_error}",
                        peer.address
                    ))
                };
                if let Err(error) = &result {
                    if connected {
                        eprintln!(
                            "raft-host transport group={} node={} peer={} request={:?} error={}",
                            config.group, config.node, peer.id, tag, error
                        );
                    }
                    client.close();
                }
                if let Some(tag) = tag {
                    let msg = Message::Network(membership_index, peer.id, tag, result, started);
                    if tx.send(msg).is_err() {
                        break;
                    }
                } else if let (Some(reply), Ok(Response::Status(status))) = (inspect, result) {
                    if status.node == peer.id {
                        let _ = reply.send(status);
                    }
                }
            }
            client.close();
        })?;
    Ok((jobs, thread))
}
fn call(
    client: &Arc<Client>,
    cfg: &Config,
    recipient: u16,
    request: WireRequest,
    isolation: &crate::Isolation,
    membership_index: u64,
) -> Result<Response, String> {
    if isolation.active() {
        return Err("Raft peer isolated by test hook".into());
    }
    // A private generation may need a long bounded hash/fsync/publication.
    // A separate transport lane keeps leader contacts flowing meanwhile.
    let timeout = if matches!(request, WireRequest::SnapshotFinish { .. }) {
        cfg.rpc_timeout.max(std::time::Duration::from_secs(60))
    } else {
        cfg.rpc_timeout
    };
    let options = RequestOptions {
        timeout_ms: timeout.as_millis().max(1) as u64,
        total_timeout_ms: timeout.as_millis().max(1) as u64,
        ..RequestOptions::new()
    };
    #[cfg(feature = "test-hooks")]
    let observe = isolation
        .hook
        .observe(isolation.peer, membership_index, &request);
    #[cfg(feature = "test-hooks")]
    observe(false)?;
    let bytes = wire::encode(&Envelope {
        version: wire::VERSION,
        sync_writes: cfg.sync_writes,
        group: cfg.group,
        initial_state: cfg.initial_state,
        sender: cfg.node,
        recipient,
        membership_index,
        request,
    })?;
    let started = std::time::Instant::now();
    // This lane already has its own blocking worker. request_with_options
    // would spawn another OS thread and copy a coordinator reply for every
    // heartbeat; direct request + bounded future wait needs neither.
    let future = client
        .request(wire::RPC, &FutureAttr::default(), |archive| {
            // SAFETY: byte slice remains borrowed while the synchronous serializer runs.
            unsafe {
                archive.write_bytes(bytes.as_ptr(), bytes.len());
            }
        })
        .map_err(|code| format!("SRPC send failed: {code}"))?;
    future.set_options(&options);
    let ready = future.wait_with_options();
    let error = future.get_error_code();
    if !ready || error != 0 {
        return Err(format!(
            "SRPC response unavailable: code={error} elapsed={:?}",
            started.elapsed()
        ));
    }
    if isolation.active() {
        return Err("Raft peer isolated by test hook".into());
    }
    let mut bytes = Vec::<u8>::new();
    deserialize_from(future.get_reply(), &mut bytes);
    #[cfg(feature = "test-hooks")]
    observe(true)?;
    wire::decode(&bytes)
}
fn send_snapshot(
    client: &Arc<Client>,
    cfg: &Config,
    recipient: u16,
    offer: SnapshotOffer,
    isolation: &crate::Isolation,
    (membership_index, counter): (u64, &mut u64),
    permit: BytePermit,
) -> Result<Response, String> {
    let SnapshotOffer { image, term, fingerprint } = offer;
    // Validate on the snapshot worker before Begin. Starting the receiver's
    // idle timer first could expire the transfer while we read a large image.
    let manifest = image.validate().map_err(|e| e.to_string())?;
    let transfer = counter
        .checked_add(1)
        .ok_or("snapshot transfer ID exhausted")?;
    *counter = transfer;
    let position = image.reference.position;
    let begin = call(
        client,
        cfg,
        recipient,
        WireRequest::SnapshotBegin {
            term,
            transfer,
            position,
            digest: image.reference.digest,
            fingerprint,
        },
        isolation,
        membership_index,
    )?;
    if let Response::SnapshotCurrent { term } = begin {
        return Ok(Response::Snapshot {
            term,
            accepted: true,
        });
    }
    if !matches!(begin, Response::Snapshot { accepted: true, .. }) {
        return Ok(begin);
    }
    let files = std::iter::once(snapshot::MANIFEST.to_owned())
        .chain(manifest.files.into_iter().map(|f| f.name));
    for file in files {
        let started = std::time::Instant::now();
        let mut transferred = 0u64;
        snapshot::stream_file(
            &image.directory.join(&file),
            cfg.snapshot_chunk_bytes,
            |offset, bytes, last| {
                let count = bytes.len() as u64;
                let reply = call(
                    client,
                    cfg,
                    recipient,
                    WireRequest::SnapshotChunk {
                        term,
                        transfer,
                        position,
                        file: file.clone(),
                        offset,
                        bytes,
                        last,
                    },
                    isolation,
                    membership_index,
                )
                .map_err(|error| {
                    format!("snapshot file={file} offset={offset} bytes={count}: {error}")
                })?;
                match reply {
                    Response::Snapshot { accepted: true, .. } => {
                        transferred = offset + count;
                        Ok(())
                    }
                    other => Err(format!(
                        "snapshot file={file} offset={offset} bytes={count} rejected: {other:?}"
                    )),
                }
            },
        )?;
        #[cfg(feature = "test-hooks")]
        if file != snapshot::MANIFEST && transferred != 0 {
            crate::test_hooks::file_sent(cfg.group, recipient, position.index);
        }
        eprintln!(
            "raft-host snapshot file group={} node={} position={:?} file={} bytes={} elapsed={:?}",
            cfg.group,
            cfg.node,
            position,
            file,
            transferred,
            started.elapsed()
        );
    }
    // Release the chunk allowance before the potentially long publication.
    drop(permit);
    call(
        client,
        cfg,
        recipient,
        WireRequest::SnapshotFinish {
            term,
            transfer,
            position,
        },
        isolation,
        membership_index,
    )
}
