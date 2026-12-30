//! Uses SRPC's Rust client, server and reactor directly. Only owned bytes and a
//! pending-reply guard cross worker threads, never SRPC's borrowed archive.
use crate::wire::{self, Action, Error, ErrorCode, Message, Reply, Result, TransactionAction};
use parking_lot::Mutex;
use srpc::{
    client::Client,
    reactor::PollThread,
    request_queue::{ByteBudget, BytePermit},
    serializable::{BinaryWriteArchive, BufferSource},
    server::{PendingRequestGuard, Request, Server, Service, WeakServerConnection},
};
use std::{
    collections::HashMap,
    ffi::CString,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

pub(crate) fn advertised(text: &str) -> Result<String> {
    sto_core::replica_address::advertised(text).map_err(|why| Error::new(ErrorCode::Invalid, why))
}

#[cfg(feature = "runtime-storage")]
pub(crate) fn listener(text: &str) -> Result<String> {
    sto_core::replica_address::listener(text).map_err(|why| Error::new(ErrorCode::Invalid, why))
}

pub type Respond = Box<dyn FnOnce(Reply) + Send>;
type Handler = dyn Fn(Message, Respond) + Send + Sync;
struct Pending {
    xid: i64,
    guard: Option<Box<PendingRequestGuard>>,
    connection: WeakServerConnection,
    _bytes: Option<BytePermit>,
}
impl Pending {
    fn send(self, reply: Reply) {
        let Some(connection) = self.connection.upgrade() else {
            return;
        };
        let bytes = wire::encode(&reply).unwrap_or_else(|_| {
            wire::encode(&Reply::Error(Error::new(
                ErrorCode::Capacity,
                "RPC response exceeds byte limit",
            )))
            .expect("small fixed response")
        });
        let request = Request {
            body: Vec::new(),
            src: BufferSource::new(std::ptr::null(), 0),
            xid: self.xid,
            pending_guard: self.guard,
        };
        connection.reply(
            &request,
            0,
            Some(Box::new(move |archive: &mut BinaryWriteArchive| {
                // SAFETY: serialization consumes this live owned slice synchronously.
                unsafe { archive.write_bytes(bytes.as_ptr(), bytes.len()) };
            })),
        );
    }
}
struct RpcService(Arc<Handler>, ByteBudget);
impl Service for RpcService {
    fn __reg_to__(&mut self, server: &mut Server, index: usize) -> i32 {
        server.reg_fast_rpc(wire::RPC_ID, index)
    }
    fn __dispatch__(&self, _: i32, request: Box<Request>, connection: WeakServerConnection) {
        let permit = self.1.reserve(request.body.len());
        let decoded = request
            .body
            .get(request.src.pos()..)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid RPC frame cursor"))
            .and_then(|bytes| {
                if permit.is_none() {
                    Err(Error::new(ErrorCode::Busy, "RPC payload admission full"))
                } else {
                    wire::decode::<Message>(bytes)
                }
            });
        let pending = Pending {
            xid: request.xid,
            guard: request.pending_guard,
            connection,
            _bytes: permit,
        };
        match decoded {
            Ok(message) => (self.0)(message, Box::new(move |reply| pending.send(reply))),
            Err(error) => pending.send(Reply::Error(error)),
        }
    }
}

pub struct RpcServer {
    server: Option<Server>,
    address: String,
}
impl RpcServer {
    pub fn start(
        network: &Network,
        address: &str,
        handler: impl Fn(Message, Respond) + Send + Sync + 'static,
    ) -> Result<Self> {
        let address = CString::new(address)
            .map_err(|_| Error::new(ErrorCode::Invalid, "NUL in listen address"))?;
        let mut server = Server::new(Some(network.poll.clone()));
        server.reg_service(Box::new(RpcService(
            Arc::new(handler),
            ByteBudget::new(128 << 20),
        )));
        // SAFETY: this NUL-terminated address stays alive throughout start.
        let status = unsafe { server.start(address.as_ptr()) };
        if status != 0 {
            return Err(Error::new(
                ErrorCode::Transport,
                format!("SRPC listen failed: {status}"),
            ));
        }
        let port = server.get_bound_port();
        if port <= 0 {
            return Err(Error::new(
                ErrorCode::Transport,
                "SRPC did not report its listening port",
            ));
        }
        let host = address
            .to_str()
            .expect("address originated as UTF-8")
            .rsplit_once(':')
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "listen address has no port"))?
            .0;
        Ok(Self {
            server: Some(server),
            address: format!("{host}:{port}"),
        })
    }
    pub fn address(&self) -> &str {
        &self.address
    }
    pub fn shutdown(&mut self) {
        self.server.take();
    }
}

type Connections = HashMap<String, Arc<Client>>;

// SRPC cancels all pending calls when a connection closes. A short
// discovery deadline must not cancel an unrelated transaction or write.
#[derive(Default)]
struct ClientCache {
    discovery: Connections,
    requests: Connections,
}
impl ClientCache {
    fn connections(&mut self, discovery: bool) -> &mut Connections {
        if discovery {
            &mut self.discovery
        } else {
            &mut self.requests
        }
    }

    fn len(&self) -> usize {
        self.discovery.len() + self.requests.len()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub struct Network {
    poll: Arc<PollThread>,
    clients: Mutex<ClientCache>,
    client_limit: usize,
    cleanup_pending: AtomicBool,
    payloads: ByteBudget,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            poll: PollThread::create(),
            clients: Mutex::new(ClientCache::default()),
            client_limit: usize::MAX,
            cleanup_pending: AtomicBool::new(false),
            payloads: ByteBudget::new(128 << 20),
        }
    }
}
impl Network {
    /// A bounded connection cache for serial operator tools. Node services keep
    /// their existing connection policy. Failed calls remove their connections.
    pub(crate) fn bounded(client_limit: usize) -> Self {
        let mut network = Self::default();
        network.client_limit = client_limit;
        network
    }
    /// Discovery is read-only. Transaction calls pin the chosen endpoint for
    /// their attempt; an INSTALL is never resent to another participant.
    pub fn find_leader(
        &self,
        owner: u32,
        replicas: &wire::ReplicaSet,
        timeout: Duration,
    ) -> Result<String> {
        sto_core::protocol::contracts::Transport::find_leader(self, owner, replicas, timeout)
    }

    fn client(&self, endpoint: &str, deadline: Instant, discovery: bool) -> Result<Arc<Client>> {
        let mut clients = self
            .clients
            .try_lock_for(deadline.saturating_duration_since(Instant::now()))
            .ok_or_else(|| Error::new(ErrorCode::Transport, "connection deadline elapsed"))?;
        // A timed-out call can close a connection while another connect
        // owns this cache. Reclaim those slots before lookup or capacity checks.
        if self.cleanup_pending.swap(false, Ordering::AcqRel) {
            clients.discovery.retain(|_, client| client.connected());
            clients.requests.retain(|_, client| client.connected());
        }
        if let Some(client) = clients.connections(discovery).get(endpoint) {
            return Ok(client.clone());
        }
        if clients.len() >= self.client_limit {
            return Err(Error::new(
                ErrorCode::Capacity,
                "connection cache capacity reached; start a new CLI session",
            ));
        }
        let address = CString::new(endpoint)
            .map_err(|_| Error::new(ErrorCode::Invalid, "NUL in peer address"))?;
        let client = Client::create(self.poll.clone());
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::new(
                ErrorCode::Transport,
                "connection deadline elapsed",
            ));
        }
        let mut factory = srpc::tcp_channel::TcpFactory::new(self.poll.clone());
        factory.set_connect_timeout_ms(remaining.as_millis().clamp(1, i32::MAX as u128) as i32);
        client.set_channel_factory(Some(srpc::tcp_channel::make_tcp_factory_proxy(Arc::new(
            factory,
        ))));
        let code = client.connect(address.as_ptr(), true);
        if code != 0 {
            return Err(Error::new(
                ErrorCode::Transport,
                format!("connect {endpoint}: SRPC {code}"),
            ));
        }
        clients
            .connections(discovery)
            .insert(endpoint.into(), client.clone());
        Ok(client)
    }
    pub fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        let read = matches!(&message, Message::Gateway(r) | Message::NumberedGateway { request: r, .. }
            if r.kind == mako_sharding::gateway::GET);
        let reply = self.call_inner(endpoint, message, timeout);
        if read {
            reply
                .map(crate::gateway_protocol::read_reply)
                .map_err(crate::gateway_protocol::read_error)
        } else {
            reply
        }
    }
    fn call_inner(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        let deadline = Instant::now() + timeout;
        let may_commit = matches!(&message, Message::Participant(r) if matches!(r.action, Action::Install { .. }))
            || matches!(&message, Message::Gateway(r) | Message::NumberedGateway { request: r, .. }
                if r.kind != mako_sharding::gateway::GET)
            || matches!(
                &message,
                Message::OpenSession(_)
                    | Message::CloseSession(_)
                    | Message::SessionLimits(Some(_))
            )
            || matches!(&message, Message::Transaction(r) if !matches!(r.action, TransactionAction::Lock | TransactionAction::ValidateRead(_)))
            || matches!(&message, Message::TransactionOutcome { resolve: true, .. });
        // Oversized local encoding cannot have sent an effect.
        let _permit = self
            .payloads
            .reserve(wire::encoded_size(&message)?)
            .ok_or_else(|| Error::new(ErrorCode::Busy, "outbound RPC byte budget full"))?;
        let bytes = wire::encode(&message)?;
        let discovery = matches!(
            message,
            Message::ReplicaStatus | Message::ConfirmLeader { .. }
        );
        let client = self.client(endpoint, deadline, discovery)?;
        if Instant::now() >= deadline {
            return Err(Error::new(
                ErrorCode::Transport,
                "connection deadline elapsed before send",
            ));
        }
        let (send, receive) = mpsc::sync_channel(1);
        let sent = client.request_async(
            wire::RPC_ID,
            |archive| {
                // SAFETY: SRPC serializes synchronously from these live request bytes.
                unsafe { archive.write_bytes(bytes.as_ptr(), bytes.len()) };
            },
            Some(Box::new(move |code, data, len| {
                let result = if code != 0 {
                    Err(Error::new(
                        ErrorCode::Transport,
                        format!("SRPC reply failed: {code}"),
                    ))
                } else if len > wire::MAX_BYTES || (len > 0 && data.is_null()) {
                    Err(Error::new(ErrorCode::Transport, "invalid reply span"))
                } else {
                    // SAFETY: the validated span is borrowed only during this callback.
                    let bytes = if len == 0 {
                        &[]
                    } else {
                        unsafe { std::slice::from_raw_parts(data, len) }
                    };
                    wire::decode::<Reply>(bytes)
                };
                let _ = send.try_send(result);
            })),
        );
        let result = match sent {
            Ok(_) => receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| Err(Error::new(ErrorCode::Transport, "RPC deadline elapsed"))),
            Err(code) => Err(Error::new(
                ErrorCode::Transport,
                format!("SRPC send failed: {code}"),
            )),
        };
        if result.is_err() {
            // Cancel the pending future as well as the caller's wait. Subsequent
            // calls reconnect; they never silently replay a transaction body.
            client.close();
            if let Some(mut cache) = self.clients.try_lock() {
                let clients = cache.connections(discovery);
                if clients
                    .get(endpoint)
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                {
                    clients.remove(endpoint);
                }
            } else {
                // close() has already marked the client disconnecting.
                // Never wait beyond this RPC's deadline to remove it.
                self.cleanup_pending.store(true, Ordering::Release);
            }
        }
        result.map_err(|mut error| {
            if may_commit {
                error.code = ErrorCode::Unknown;
            }
            error
        })
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        let clients = self.clients.get_mut();
        for (_, client) in clients.discovery.drain().chain(clients.requests.drain()) {
            client.close();
        }
        self.poll.shutdown();
    }
}

impl sto_core::protocol::contracts::Transport for Network {
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        Network::call(self, endpoint, message, timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Identity, Request, Response, Stream, TransactionRequest, Value};
    use sto_core::clock::{
        distributed::{CommitTime, DistributedTerm},
        MakoTimestamp,
    };
    #[test]
    fn connection_contention_respects_the_call_deadline() {
        let network = Arc::new(Network::default());
        let guard = network.clients.lock();
        let other = network.clone();
        let start = Instant::now();
        let call = std::thread::spawn(move || {
            other.call(
                "127.0.0.1:1",
                Message::ReplicaStatus,
                Duration::from_millis(20),
            )
        });
        assert_eq!(call.join().unwrap().unwrap_err().code, ErrorCode::Transport);
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(guard);
    }
    #[test]
    fn discovery_timeout_does_not_wait_for_an_unrelated_connect_on_cleanup() {
        let network = Arc::new(Network::bounded(1));
        let (hold, received) = mpsc::sync_channel(1);
        let slow = RpcServer::start(&network, &mako_test_ports::address(), move |request, reply| {
            assert!(matches!(request, Message::ReplicaStatus));
            hold.send(reply).unwrap();
        })
        .unwrap();
        let seeds = wire::ReplicaSet {
            group: 7,
            endpoints: vec![slow.address().to_owned()],
        };
        let (done, completed) = mpsc::sync_channel(1);
        let other = network.clone();
        let caller = std::thread::spawn(move || {
            done.send(other.find_leader(0, &seeds, Duration::from_millis(250)))
                .unwrap();
        });
        let pending = received.recv_timeout(Duration::from_secs(3)).unwrap();
        // A concurrent connect owns this lock past the status deadline.
        // Cleanup must still cancel the request and let discovery return.
        let cache = network.clients.lock();
        let result = completed.recv_timeout(Duration::from_secs(1));
        drop(cache);
        caller.join().unwrap();
        assert_eq!(result.unwrap().unwrap_err().code, ErrorCode::RouteChanged);
        drop(pending);
        let replacement = RpcServer::start(&network, &mako_test_ports::address(), |_, reply| {
            reply(Reply::ReplicaStatus(wire::ReplicaStatus::default()))
        })
        .unwrap();
        assert!(matches!(
            network.call(
                replacement.address(),
                Message::ReplicaStatus,
                Duration::from_secs(1)
            ),
            Ok(Reply::ReplicaStatus(_))
        ));
    }
    #[test]
    fn discovery_timeout_cannot_cancel_an_in_flight_mutation() {
        let network = Arc::new(Network::default());
        let (save, pending) = mpsc::sync_channel(1);
        let (hold, delayed) = mpsc::sync_channel(1);
        let server = RpcServer::start(
            &network,
            &mako_test_ports::address(),
            move |request, reply| match request {
                Message::CloseSession(_) => save.send(reply).unwrap(),
                Message::ReplicaStatus => reply(Reply::ReplicaStatus(wire::ReplicaStatus {
                    owner: 0,
                    group: Some(7),
                    term: 3,
                    leader: true,
                    healthy: true,
                    durable_receipts: true,
                    ..Default::default()
                })),
                Message::ConfirmLeader { .. } => hold.send(reply).unwrap(),
                _ => panic!("unexpected request"),
            },
        )
        .unwrap();
        let endpoint = server.address().to_owned();
        let sending = network.clone();
        let caller = std::thread::spawn(move || {
            sending.call(
                &endpoint,
                Message::CloseSession(1.into()),
                Duration::from_secs(3),
            )
        });
        let complete = pending.recv_timeout(Duration::from_secs(3)).unwrap();
        let group = wire::ReplicaSet {
            group: 7,
            endpoints: vec![server.address().to_owned()],
        };
        let error = network
            .find_leader(0, &group, Duration::from_millis(250))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteChanged);
        let _stalled = delayed.recv_timeout(Duration::from_secs(1)).unwrap();
        complete(Reply::SessionClosed(Ok(())));
        let response = caller.join().unwrap();
        assert!(
            matches!(response, Ok(Reply::SessionClosed(Ok(())))),
            "{response:?}"
        );
    }
    #[test]
    fn native_srpc_preserves_owned_request_and_reply_across_worker_threads() {
        let network = Network::default();
        let (send, receive) = mpsc::sync_channel::<(Message, Respond)>(4);
        let mut server = RpcServer::start(&network, &mako_test_ports::address(), move |request, reply| {
            send.send((request, reply)).unwrap()
        })
        .unwrap();
        let worker = std::thread::spawn(move || {
            let (Message::Participant(request), reply) = receive.recv().unwrap() else {
                panic!("wrong message");
            };
            reply(Reply::Participant(Response {
                identity: request.identity,
                result: Ok(Value::Timestamp(
                    MakoTimestamp::new(1 << 48, 42, 7).unwrap(),
                )),
            }));
        });
        let identity = Identity {
            incarnation: 7,
            attempt: 1,
            sequence: 1,
            term: 0,
        };
        let request = Request {
            stream: Stream { node: 0, worker: 0 },
            identity,
            action: Action::Timestamp,
        };
        let reply = network
            .call(
                server.address(),
                Message::Participant(request),
                Duration::from_secs(3),
            )
            .unwrap();
        assert!(
            matches!(reply, Reply::Participant(r) if r.identity == identity && r.result == Ok(Value::Timestamp(MakoTimestamp::new(1 << 48, 42, 7).unwrap())))
        );
        worker.join().unwrap();
        server.shutdown();
    }
    #[test]
    fn bounded_network_rejects_new_endpoints_until_failed_connection_is_released() {
        let network = Network::bounded(1);
        let mut first = RpcServer::start(&network, &mako_test_ports::address(), |_, reply| {
            reply(Reply::Migration {
                status: 0,
                payload: Vec::new(),
            })
        })
        .unwrap();
        let second = RpcServer::start(&network, &mako_test_ports::address(), |_, reply| {
            reply(Reply::Migration {
                status: 0,
                payload: Vec::new(),
            })
        })
        .unwrap();
        assert!(matches!(
            network.call(
                first.address(),
                Message::ReplicaStatus,
                Duration::from_secs(1)
            ),
            Ok(Reply::Migration { status: 0, .. })
        ));
        assert_eq!(
            network
                .call(
                    second.address(),
                    Message::ReplicaStatus,
                    Duration::from_secs(1)
                )
                .unwrap_err()
                .code,
            ErrorCode::Capacity
        );
        first.shutdown();
        assert!(network
            .call(
                first.address(),
                Message::ReplicaStatus,
                Duration::from_secs(1)
            )
            .is_err());
        assert!(network.clients.lock().is_empty());
        assert!(matches!(
            network.call(
                second.address(),
                Message::ReplicaStatus,
                Duration::from_secs(1)
            ),
            Ok(Reply::Migration { status: 0, .. })
        ));
    }
    #[test]
    fn timed_out_decision_is_unknown_and_pending_call_is_cancelled() {
        let network = Network::default();
        let pending = Arc::new(Mutex::new(Vec::new()));
        let hold = pending.clone();
        let mut server = RpcServer::start(&network, &mako_test_ports::address(), move |_, reply| {
            hold.lock().push(reply)
        })
        .unwrap();
        let transaction = sto_core::protocol::journal::Transaction {
            version: sto_core::protocol::journal::VERSION,
            id: sto_core::protocol::journal::TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 7,
                attempt: 1,
                token: [0; 2],
            },
            commit_time: CommitTime::new(
                MakoTimestamp::new(10, 0, 1).unwrap(),
                DistributedTerm::new(0).unwrap(),
            ),
            durable: false,
            members: vec![sto_core::protocol::journal::Member {
                owner: 0,
                endpoints: vec![server.address().into()],
                lease: 1,
            }],
        };
        let request = TransactionRequest {
            id: transaction.id,
            lease: 1,
            term: 0,
            action: TransactionAction::Decide {
                transaction,
                outcome: sto_core::protocol::journal::Outcome::Commit,
            },
        };
        assert_eq!(
            network
                .call(
                    server.address(),
                    Message::Transaction(request),
                    Duration::from_millis(100)
                )
                .unwrap_err()
                .code,
            ErrorCode::Unknown
        );
        assert!(network.clients.lock().is_empty());
        pending.lock().clear();
        server.shutdown();
    }
}
