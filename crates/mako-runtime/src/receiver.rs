//! One service owns local and remote participants through prepare and recovery.
use crate::{
    prepared::{self, NativeEngine},
    rpc::{Network, Respond, RpcServer},
    storage::Store,
    wire::*,
};
use sto_core::protocol::{contracts::Transport, journal::TransactionId, participant::Lane};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Weak,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

enum WorkKind {
    Participant(Request),
    Transaction(TransactionRequest),
    Open(u64),
    OpenNumbered(TransactionId, u64),
    Restore(TransactionId),
}
struct Work {
    request: WorkKind,
    respond: Respond,
}
impl Work {
    fn reject(self, code: ErrorCode, message: &str) {
        (self.respond)(Reply::Error(Error::new(code, message)));
    }
}
struct Actor {
    sender: SyncSender<Work>,
    thread: Option<JoinHandle<()>>,
}
struct Dispatch {
    message: Option<Message>,
    // Private to this process. A peer cannot request the local read worker's
    // release path through the wire protocol.
    local_read_release: bool,
    respond: Respond,
}
struct Listener {
    stop: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) struct ParticipantService {
    store: Weak<Store>,
    network: Arc<Network>,
    stopped: Arc<AtomicBool>,
    sender: Option<SyncSender<Dispatch>>,
    control: Mutex<Option<JoinHandle<()>>>,
    actors: Mutex<BTreeMap<(u32, u32), Actor>>,
    queue_capacity: usize,
    payloads: srpc::request_queue::ByteBudget,
    listener: Mutex<Option<Listener>>,
}
impl ParticipantService {
    pub(crate) fn for_store(store: &Arc<Store>, network: Arc<Network>) -> Result<Arc<Self>> {
        Self::with_capacity(store, network, 256)
    }
    fn with_capacity(
        store: &Arc<Store>,
        network: Arc<Network>,
        queue_capacity: usize,
    ) -> Result<Arc<Self>> {
        store
            .participants
            .get_or_init(|| Self::start(store, network, queue_capacity))
            .clone()
    }
    fn start(
        store: &Arc<Store>,
        network: Arc<Network>,
        queue_capacity: usize,
    ) -> Result<Arc<Self>> {
        let (sender, receive) = mpsc::sync_channel::<Dispatch>(queue_capacity);
        let service = Arc::new(Self {
            store: Arc::downgrade(store),
            network,
            stopped: Arc::new(AtomicBool::new(false)),
            sender: Some(sender),
            control: Mutex::new(None),
            actors: Mutex::new(BTreeMap::new()),
            queue_capacity,
            payloads: srpc::request_queue::ByteBudget::new(128 << 20),
            listener: Mutex::new(None),
        });
        let weak = Arc::downgrade(&service);
        let stopped = service.stopped.clone();
        let thread = thread::Builder::new()
            .name(format!("shard-{}-control", store.owner))
            .spawn(move || {
                let mut recovered_term = None;
                while !stopped.load(Ordering::Acquire) {
                    let work = match receive.recv_timeout(Duration::from_millis(100)) {
                        Ok(work) => work,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let Some(service) = weak.upgrade() else {
                        break;
                    };
                    let Some(store) = service.store.upgrade() else {
                        break;
                    };
                    if let Some(Message::ConfirmLeader {
                        owner,
                        group,
                        term,
                        timeout_ms,
                    }) = work.message
                    {
                        (work.respond)(crate::replication::confirm_leader(
                            &store, owner, group, term, timeout_ms,
                        ));
                        continue;
                    }
                    if let Some(Message::SnapshotPin {
                        owner,
                        timestamp,
                        action,
                    }) = &work.message
                    {
                        let pin = store.remote_snapshot(*owner, *timestamp, *action);
                        (work.respond)(Reply::SnapshotPin {
                            owner: store.owner,
                            timestamp: *timestamp,
                            pin,
                        });
                        continue;
                    }
                    if let Some(Message::History { owner, change }) = &work.message {
                        let status = if *owner == store.owner {
                            store.log.history(*change)
                        } else {
                            Err(Error::new(
                                ErrorCode::Invalid,
                                "history request sent to another shard",
                            ))
                        };
                        (work.respond)(Reply::History {
                            owner: store.owner,
                            status,
                        });
                        continue;
                    }
                    let result = (|| {
                        store.health()?;
                        let status = store.log.replica_status(store.owner);
                        // A status observation never replaces the blocking
                        // health check above or a read barrier.
                        if !status.leader {
                            // A demotion must not strand the embedded worker's
                            // own unprepared read. Only its terminal Abort can
                            // reach the original participant here. The lane
                            // still checks the lease, sequence and phase.
                            if work.local_read_release
                                && matches!(&work.message, Some(Message::Participant(r))
                                    if r.stream.node == store.owner && r.action == Action::Abort)
                            {
                                return Ok(());
                            }
                            // On the leader the participant lane must consume
                            // the sequence even when the read has expired.
                            if let Some(Message::Participant(Request {
                                action:
                                    Action::SnapshotGet { timestamp, .. }
                                    | Action::SnapshotScanPage { timestamp, .. },
                                ..
                            })) = &work.message
                            {
                                store.check_snapshot_time(*timestamp)?;
                            }
                            return Err(Error::new(
                                ErrorCode::RouteChanged,
                                "participant authority unavailable",
                            ));
                        }
                        if recovered_term != Some(status.term) {
                            service.restore(&store)?;
                            recovered_term = Some(status.term);
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        (work.respond)(Reply::Error(error));
                        continue;
                    }
                    let Some(message) = work.message else {
                        (work.respond)(Reply::OpenStream(Ok(0)));
                        continue;
                    };
                    match message {
                        Message::OpenSession(resume) => {
                            use sto_core::protocol::sessions::Kind;
                            let opened = store
                                .log
                                .sessions()
                                .map(|sessions| match resume {
                                    Some((client, number)) => sessions
                                        .gateway_group(client, number)
                                        .map(|group| GatewaySession { client, group }),
                                    None => sessions
                                        .open(Kind::Gateway)
                                        .map(|client| GatewaySession { client, group: 0 }),
                                })
                                .transpose();
                            (work.respond)(Reply::Session(opened));
                        }
                        Message::CloseSession(session) => {
                            let closed = match store.log.sessions() {
                                Some(sessions) => sessions.close(session),
                                None => Err(Error::new(
                                    ErrorCode::Invalid,
                                    "sessions require one database",
                                )),
                            };
                            (work.respond)(Reply::SessionClosed(closed));
                        }
                        Message::SessionLimits(limits) => {
                            let result = store
                                .log
                                .sessions()
                                .ok_or_else(|| {
                                    Error::new(
                                        ErrorCode::Invalid,
                                        "session limits require one database",
                                    )
                                })
                                .and_then(|sessions| {
                                    if let Some(limits) = limits {
                                        sessions.configure(limits)?;
                                    }
                                    sessions.limits()
                                });
                            (work.respond)(Reply::SessionLimits(result));
                        }
                        Message::Checkpoint { owner } => {
                            let position = if owner == store.owner {
                                store.log.checkpoint()
                            } else {
                                Err(Error::new(
                                    ErrorCode::Invalid,
                                    "checkpoint sent to another shard",
                                ))
                            };
                            (work.respond)(Reply::Checkpoint {
                                owner: store.owner,
                                position,
                            });
                        }
                        Message::Participant(request) => service.enqueue(
                            request.stream,
                            Work {
                                request: WorkKind::Participant(request),
                                respond: work.respond,
                            },
                        ),
                        Message::Transaction(request) => service.enqueue(
                            Stream {
                                node: request.id.coordinator,
                                worker: request.id.worker,
                            },
                            Work {
                                request: WorkKind::Transaction(request),
                                respond: work.respond,
                            },
                        ),
                        Message::OpenNumberedStream { id, run }
                            if store.log.sessions().is_some()
                                && sto_core::protocol::sessions::numbered(id.incarnation) =>
                        {
                            service.enqueue(
                                Stream {
                                    node: id.coordinator,
                                    worker: id.worker,
                                },
                                Work {
                                    request: WorkKind::OpenNumbered(id, run),
                                    respond: work.respond,
                                },
                            )
                        }
                        // This claim has no room for the session's token.
                        Message::OpenStream { nonce, .. }
                            if store.log.sessions().is_some()
                                && sto_core::protocol::sessions::numbered(nonce) =>
                        {
                            (work.respond)(Reply::Error(Error::new(
                                ErrorCode::SessionExpired,
                                "session token missing",
                            )))
                        }
                        Message::OpenStream { stream, nonce } => service.enqueue(
                            stream,
                            Work {
                                request: WorkKind::Open(nonce),
                                respond: work.respond,
                            },
                        ),
                        Message::TransactionOutcome {
                            transaction,
                            resolve,
                        } => {
                            let outcome = prepared::local_decision(&store, &transaction, resolve);
                            (work.respond)(Reply::TransactionOutcome {
                                id: transaction.id,
                                owner: store.owner,
                                outcome,
                            });
                        }
                        _ => (work.respond)(Reply::Error(Error::new(
                            ErrorCode::Invalid,
                            "unsupported participant service request",
                        ))),
                    }
                }
                for work in receive.try_iter() {
                    (work.respond)(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
                }
            })
            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
        *service.control.lock() = Some(thread);
        Ok(service)
    }
    pub(crate) fn endpoint(self: &Arc<Self>, store: &Arc<Store>) -> Result<String> {
        if let Some(endpoint) = store.endpoint.read().clone() {
            return Ok(endpoint);
        }
        let mut listener = self.listener.lock();
        if let Some(endpoint) = store.endpoint.read().clone() {
            return Ok(endpoint);
        }
        let weak = Arc::downgrade(self);
        let network = self.network.clone();
        let (stop, stopped) = mpsc::sync_channel(1);
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name(format!("shard-{}-listener", store.owner))
            .spawn(move || {
                let server = RpcServer::start(&network, "127.0.0.1:0", move |message, respond| {
                    if let Some(service) = weak.upgrade() {
                        if matches!(message, Message::ReplicaStatus) {
                            if let Some(store) = service.store.upgrade() {
                                respond(Reply::ReplicaStatus(
                                    store.replica_status(),
                                ));
                            } else {
                                respond(Reply::Error(Error::new(
                                    ErrorCode::Closed,
                                    "shard stopped",
                                )));
                            }
                        } else {
                            service.dispatch(message, respond);
                        }
                    } else {
                        respond(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
                    }
                });
                match server {
                    Ok(mut server) => {
                        if ready.send(Ok(server.address().to_owned())).is_ok() {
                            let _ = stopped.recv();
                        }
                        server.shutdown();
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|error| Error::new(ErrorCode::Fatal, error.to_string()))?;
        let endpoint = started
            .recv()
            .map_err(|_| Error::new(ErrorCode::Fatal, "local listener failed"))??;
        *store.endpoint.write() = Some(endpoint.clone());
        *listener = Some(Listener {
            stop,
            thread: Some(thread),
        });
        Ok(endpoint)
    }
    fn actor(&self, stream: Stream) -> Result<SyncSender<Work>> {
        let mut actors = self.actors.lock();
        if let Some(actor) = actors.get(&(stream.node, stream.worker)) {
            return Ok(actor.sender.clone());
        }
        if actors.len() >= 256 {
            return Err(Error::new(ErrorCode::Capacity, "participant worker limit"));
        }
        let store = self
            .store
            .upgrade()
            .ok_or_else(|| Error::new(ErrorCode::Closed, "shard stopped"))?;
        let (sender, receive) = mpsc::sync_channel(self.queue_capacity);
        let (ready, started) = mpsc::sync_channel(1);
        let network = self.network.clone();
        let stopped = self.stopped.clone();
        let thread = thread::Builder::new()
            .name(format!(
                "shard-{}-{}-{}",
                store.owner, stream.node, stream.worker
            ))
            .spawn(move || lane_loop(store, network, stopped, receive, ready))
            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
        let startup = started.recv().map_err(|_| {
            Error::new(ErrorCode::Fatal, "participant worker initialization failed")
        })?;
        if let Err(error) = startup {
            let _ = thread.join();
            return Err(error);
        }
        actors.insert(
            (stream.node, stream.worker),
            Actor {
                sender: sender.clone(),
                thread: Some(thread),
            },
        );
        Ok(sender)
    }
    fn restore(&self, store: &Store) -> Result<()> {
        let entries = store.journal.entries()?;
        let mut streams = BTreeMap::new();
        // Restore every unresolved write lock before any foreground request.
        for entry in entries.iter().filter(|entry| entry.unresolved()) {
            let id = entry.transaction.id;
            if streams.insert((id.coordinator, id.worker), id).is_some() {
                return Err(Error::new(
                    ErrorCode::Unknown,
                    "multiple prepared attempts own one participant stream",
                ));
            }
            let sender = self.actor(Stream {
                node: id.coordinator,
                worker: id.worker,
            })?;
            let (send, receive) = mpsc::sync_channel(1);
            sender
                .send(Work {
                    request: WorkKind::Restore(id),
                    respond: Box::new(move |reply| {
                        let _ = send.send(reply);
                    }),
                })
                .map_err(|_| Error::new(ErrorCode::Closed, "recovery worker stopped"))?;
            match receive
                .recv()
                .map_err(|_| Error::new(ErrorCode::Closed, "recovery worker stopped"))?
            {
                Reply::OpenStream(Ok(_)) => (),
                Reply::Error(error) | Reply::OpenStream(Err(error)) => return Err(error),
                _ => return Err(Error::new(ErrorCode::Fatal, "invalid recovery reply")),
            }
        }
        // A new authority may resolve a registration which never reached local
        // Prepare. CAS preserves an earlier Commit and fences its old writer.
        for entry in entries.iter().filter(|entry| entry.begun) {
            let outcome = match entry.decision {
                Some(outcome) => Some(outcome),
                None => prepared::local_decision(store, &entry.transaction, true)?,
            };
            // A registration-only crash has no participant worker to drive
            // completion. Record the authoritative Abort before reclamation.
            use sto_core::protocol::{
                journal::{Outcome, Record},
                sessions,
            };
            if store.log.sessions().is_some()
                && sessions::numbered(entry.transaction.id.incarnation)
                && entry.participant.is_none()
                && outcome == Some(Outcome::Abort)
            {
                store.journal.apply(&Record::Complete {
                    transaction: entry.transaction.clone(),
                    outcome: Outcome::Abort,
                })?;
            }
        }
        Ok(())
    }
    fn enqueue(&self, stream: Stream, work: Work) {
        if self.stopped.load(Ordering::Acquire) {
            work.reject(ErrorCode::Closed, "participant service stopped");
            return;
        }
        let sender = match self.actor(stream) {
            Ok(sender) => sender,
            Err(error) => {
                (work.respond)(Reply::Error(error));
                return;
            }
        };
        if let Err(error) = sender.try_send(work) {
            let (work, code) = match error {
                mpsc::TrySendError::Full(work) => (work, ErrorCode::Busy),
                mpsc::TrySendError::Disconnected(work) => (work, ErrorCode::Closed),
            };
            work.reject(code, "participant lane unavailable");
        }
    }
    pub(crate) fn dispatch(&self, message: Message, respond: Respond) {
        self.send(Dispatch {
            message: Some(message),
            local_read_release: false,
            respond,
        });
    }
    pub(crate) fn recover(&self) -> Result<()> {
        let (send, receive) = mpsc::sync_channel(1);
        self.send(Dispatch {
            message: None,
            local_read_release: false,
            respond: Box::new(move |reply| {
                let _ = send.send(reply);
            }),
        });
        match receive
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| Error::new(ErrorCode::Unknown, "recovery admission deadline"))?
        {
            Reply::OpenStream(Ok(_)) => Ok(()),
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Fatal,
                "invalid recovery admission reply",
            )),
        }
    }
    fn send(&self, mut work: Dispatch) {
        if self.stopped.load(Ordering::Acquire) {
            (work.respond)(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
            return;
        }
        // Covers embedded callers too; the response closure carries this
        // reservation through control and participant queues until completion.
        let size = work.message.as_ref().map(encoded_size).transpose();
        let permit = match size {
            Ok(size) => self.payloads.reserve(size.unwrap_or(0)),
            Err(error) => { (work.respond)(Reply::Error(error)); return; }
        };
        let Some(permit) = permit else {
            (work.respond)(Reply::Error(Error::new(ErrorCode::Busy, "participant payload admission full")));
            return;
        };
        let respond = work.respond;
        work.respond = Box::new(move |reply| { let _permit = permit; respond(reply); });
        if let Err(error) = self.sender.as_ref().expect("live service").try_send(work) {
            let (work, code) = match error {
                mpsc::TrySendError::Full(work) => (work, ErrorCode::Busy),
                mpsc::TrySendError::Disconnected(work) => (work, ErrorCode::Closed),
            };
            (work.respond)(Reply::Error(Error::new(
                code,
                "participant control unavailable",
            )));
        }
    }
    pub(crate) fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(mut listener) = self.listener.lock().take() {
            drop(listener.stop);
            if let Some(thread) = listener.thread.take() {
                if thread.thread().id() != thread::current().id() {
                    let _ = thread.join();
                }
            }
        }
        let current = thread::current().id();
        if let Some(thread) = self.control.lock().take() {
            if thread.thread().id() != current {
                let _ = thread.join();
            }
        }
        let actors = std::mem::take(&mut *self.actors.lock());
        for (_, mut actor) in actors {
            drop(actor.sender);
            if let Some(thread) = actor.thread.take() {
                if thread.thread().id() != current {
                    let _ = thread.join();
                }
            }
        }
    }
}
impl Drop for ParticipantService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) struct LocalTransport {
    pub(crate) service: Arc<ParticipantService>,
    pub(crate) network: Arc<Network>,
    pub(crate) endpoint: String,
    pub(crate) owner: u32,
    pub(crate) deadline: Option<std::time::Instant>,
    pub(crate) plain: bool,
}
impl LocalTransport {
    fn remaining(&self, timeout: Duration) -> Duration {
        self.deadline.map_or(timeout, |limit| {
            timeout.min(limit.saturating_duration_since(std::time::Instant::now()))
        })
    }

    fn deliver(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        // The embedded caller stops waiting at its deadline. Its worker
        // still owns the stream and must collect the release acknowledgement.
        // Give only that Abort the normal RPC timeout. No late data request
        // or new attempt can use it.
        let release = self.plain
            && matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort));
        let timeout = if release {
            timeout
        } else {
            self.remaining(timeout)
        };
        if self.plain && timeout.is_zero() {
            return Err(Error::new(ErrorCode::Transport, "read deadline elapsed"));
        }
        if endpoint != self.endpoint {
            return self.network.call(endpoint, message, timeout);
        }
        let (send, receive) = mpsc::sync_channel(1);
        self.service.send(Dispatch {
            message: Some(message),
            local_read_release: release,
            respond: Box::new(move |reply| {
                let _ = send.send(reply);
            }),
        });
        receive
            .recv_timeout(timeout)
            .map_err(|_| Error::new(ErrorCode::Transport, "local participant deadline elapsed"))
    }
}
impl Transport for LocalTransport {
    fn find_leader(&self, owner: u32, replicas: &ReplicaSet, timeout: Duration) -> Result<String> {
        if owner == self.owner {
            Ok(self.endpoint.clone())
        } else {
            self.network
                .find_leader(owner, replicas, self.remaining(timeout))
        }
    }
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        // Standalone scans and embedded reads have a call deadline. If a
        // release reply was lost, the participant can replay the exact Abort.
        if self.deadline.is_some()
            && matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort))
        {
            let reply = self.deliver(endpoint, message.clone(), timeout);
            if !matches!(&reply, Err(e) | Ok(Reply::Error(e))
                if matches!(e.code, ErrorCode::Transport | ErrorCode::Closed))
                || self.remaining(timeout).is_zero()
            {
                return reply;
            }
        }
        self.deliver(endpoint, message, timeout)
    }
}
pub(crate) fn fresh_lease() -> Result<u64> {
    use std::io::Read;
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| Error::new(ErrorCode::Fatal, format!("stream lease entropy: {error}")))?;
    Ok(u64::from_ne_bytes(bytes).max(1))
}
fn lane_loop(
    store: Arc<Store>,
    network: Arc<Network>,
    stopped: Arc<AtomicBool>,
    receive: Receiver<Work>,
    ready: SyncSender<Result<()>>,
) {
    let engine = match NativeEngine::new(&store, network) {
        Ok(engine) => engine,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let weak = Arc::downgrade(&store);
    drop(store);
    let mut lane = Lane::new(engine);
    if ready.send(Ok(())).is_err() {
        return;
    }
    #[cfg(feature = "logging")]
    let mut restored: Option<(TransactionId, std::time::Instant)> = None;
    while !stopped.load(Ordering::Acquire) {
        // The coordinator can open after this participant. Recheck a
        // restored local-shard vote even if reads never leave the lane idle.
        // The control thread has already received the restore reply.
        #[cfg(feature = "logging")]
        if let Some((id, _)) = restored.filter(|(_, at)| std::time::Instant::now() >= *at) {
            restored = prepared::retry_restored(&mut lane, id)
                .then(|| (id, std::time::Instant::now() + Duration::from_secs(1)));
        }
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(work) => {
                let packet = match &work.request {
                    // Releasing an unprepared body is always safe. Its number
                    // can be closed already, and must not keep the lane.
                    WorkKind::Participant(r) if r.action == Action::Abort => None,
                    WorkKind::Participant(r) => lane.claimed_id(r).map(|id| (id, true)),
                    WorkKind::Transaction(r) => Some((r.id, false)),
                    WorkKind::OpenNumbered(id, _) => Some((*id, true)),
                    WorkKind::Open(_) | WorkKind::Restore(_) => None,
                };
                if let Some((id, body)) =
                    packet.filter(|(id, _)| sto_core::protocol::sessions::numbered(id.incarnation))
                {
                    if let Some(store) = weak.upgrade() {
                        if let Some(sessions) = store.log.sessions() {
                            if let Err(error) = sessions.check_packet(id, body) {
                                (work.respond)(Reply::Error(error));
                                continue;
                            }
                        }
                    }
                }
                let reply = match work.request {
                    WorkKind::Participant(request) => Reply::Participant(lane.process(request)),
                    WorkKind::Transaction(request) => {
                        Reply::Transaction(prepared::transaction(&mut lane, request))
                    }
                    WorkKind::Open(nonce) => {
                        Reply::OpenStream(fresh_lease().and_then(|lease| lane.claim(nonce, lease)))
                    }
                    WorkKind::OpenNumbered(id, run) => Reply::OpenStream(
                        fresh_lease().and_then(|lease| lane.claim_attempt(id, run, lease)),
                    ),
                    WorkKind::Restore(id) => {
                        let result = lane.engine_mut().restore(id);
                        // A stream whose transaction already finished stays
                        // open for its next one.
                        if matches!(result, Ok(true)) {
                            lane.seal_external();
                            #[cfg(feature = "logging")]
                            if weak.upgrade().is_some_and(|store| {
                                !store.migration
                                    && store.log.sessions().is_none()
                                    && store
                                        .local
                                        .get()
                                        .and_then(|log| log.local_host())
                                        .is_some_and(|host| host.raft().is_none())
                            }) {
                                restored = Some((id, std::time::Instant::now()));
                            }
                        }
                        Reply::OpenStream(result.map(|_| 0))
                    }
                };
                (work.respond)(reply);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => prepared::resolve_idle(&mut lane),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    for work in receive.try_iter() {
        work.reject(ErrorCode::Closed, "shard stopped");
    }
}

pub struct RunningShard {
    membership: Option<crate::membership::Worker>,
    replica_inspection: Option<crate::membership::Worker>,
    server: Option<RpcServer>,
    gateway: Option<crate::gateway::RunningGateway>,
    stopped: Arc<AtomicBool>,
    _service: Arc<ParticipantService>,
    _network: Arc<Network>,
    _store: Arc<Store>,
}
impl RunningShard {
    pub fn address(&self) -> &str {
        self.server.as_ref().expect("running listener").address()
    }
    pub fn start(
        store: Arc<Store>,
        network: Arc<Network>,
        address: &str,
        nodes: u32,
        workers_per_node: u32,
        queue_capacity: usize,
    ) -> Result<Self> {
        Self::start_inner(
            store,
            network,
            address,
            nodes,
            workers_per_node,
            queue_capacity,
            None,
        )
    }
    pub fn start_with_gateway(
        store: Arc<Store>,
        network: Arc<Network>,
        address: &str,
        nodes: u32,
        workers_per_node: u32,
        queue_capacity: usize,
        gateway: crate::gateway::Config,
    ) -> Result<Self> {
        Self::start_inner(
            store,
            network,
            address,
            nodes,
            workers_per_node,
            queue_capacity,
            Some(gateway),
        )
    }
    fn start_inner(
        store: Arc<Store>,
        network: Arc<Network>,
        address: &str,
        nodes: u32,
        workers_per_node: u32,
        queue_capacity: usize,
        gateway: Option<crate::gateway::Config>,
    ) -> Result<Self> {
        if nodes
            .checked_mul(workers_per_node)
            .is_none_or(|count| count == 0 || count > 256)
            || queue_capacity == 0
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid participant worker/queue count",
            ));
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let service = ParticipantService::with_capacity(&store, network.clone(), queue_capacity)?;
        // A change calls back into the manager to check its durable receipt.
        // The same manager may be waiting here for a status read. Let that
        // read finish on a separate bounded worker, with the same Raft barrier.
        let managed_replica = store.membership.get().is_some()
            && store.log.replica_status(store.owner).group.is_some();
        let mut running = Self {
            membership: Some(crate::membership::Worker::start(&store, network.clone())?),
            replica_inspection: managed_replica
                .then(|| crate::membership::Worker::start(&store, network.clone()))
                .transpose()?,
            server: None,
            gateway: None,
            stopped: stopped.clone(),
            _service: service.clone(),
            _network: network.clone(),
            _store: store.clone(),
        };
        if let Some(config) = gateway {
            running.gateway = Some(crate::gateway::RunningGateway::start(
                store.clone(),
                network.clone(),
                config,
                queue_capacity,
                nodes > 1,
            )?);
        }
        // Worker::drop disconnects its receiver before joining. Keep the
        // sender there through gateway startup, which can still fail.
        let membership_send = running
            .membership
            .as_mut()
            .unwrap()
            .send
            .take()
            .expect("membership sender");
        let gateway = running.gateway.as_ref().map(|gateway| gateway.sender());
        let inspection_send = running
            .replica_inspection
            .as_mut()
            .and_then(|w| w.send.take());
        let endpoint = store.clone();
        let weak = Arc::downgrade(&store);
        running.server = Some(RpcServer::start(
            &network,
            address,
            move |message, respond| {
                if stopped.load(Ordering::Acquire) {
                    respond(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
                    return;
                }
                let Some(store) = weak.upgrade() else {
                    respond(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
                    return;
                };
                match message {
                    Message::ReplicaStatus => {
                        respond(Reply::ReplicaStatus(store.replica_status()))
                    }
                    message @ (Message::Gateway(_)
                    | Message::NumberedGateway { .. }
                    | Message::Route(_)) => {
                        if let Some(gateway) = &gateway {
                            gateway.dispatch(message, respond);
                        } else {
                            respond(Reply::Error(Error::new(
                                ErrorCode::Invalid,
                                "gateway is not configured",
                            )));
                        }
                    }
                    Message::Capture { owner, payload } if owner == store.owner => {
                        crate::migration::capture(owner, payload, respond);
                    }
                    Message::Migration {
                        owner,
                        operation,
                        payload,
                    } => {
                        if owner != store.owner {
                            respond(Reply::Error(Error::new(
                                ErrorCode::Invalid,
                                "wrong migration owner",
                            )));
                        } else {
                            crate::migration::dispatch(owner, operation, payload, respond);
                        }
                    }
                    message @ (Message::ShardRegistry { .. }
                    | Message::ShardReplication { .. }
                    | Message::ConfirmLeader { .. }) => {
                        let sender = match (&message, &inspection_send) {
                            (Message::ConfirmLeader { .. }, Some(reader)) => reader,
                            (Message::ShardReplication { payload, .. }, Some(reader))
                                if crate::replication::is_inspection(payload) =>
                            {
                                reader
                            }
                            _ => &membership_send,
                        };
                        if let Err(error)=sender.try_send((message,respond)) {
                            let (_,respond)=match error {mpsc::TrySendError::Full(x)|mpsc::TrySendError::Disconnected(x)=>x};
                            respond(Reply::Error(Error::new(ErrorCode::Busy,"membership queue full")));
                        }
                    }
                    message => {
                        let stream = match &message {
                            Message::Participant(request) => Some(request.stream),
                            Message::OpenStream { stream, .. } => Some(*stream),
                            Message::OpenNumberedStream { id, .. } => Some(Stream {
                                node: id.coordinator,
                                worker: id.worker,
                            }),
                            Message::Transaction(request) => Some(Stream {
                                node: request.id.coordinator,
                                worker: request.id.worker,
                            }),
                            _ => None,
                        };
                        if stream.is_some_and(|stream| {
                            store.membership.get().map_or(stream.node >= nodes,|m|!m.known(stream.node)) || stream.worker >= workers_per_node
                        }) {
                            respond(Reply::Error(Error::new(
                                ErrorCode::Invalid,
                                "participant stream outside configured lanes",
                            )));
                        } else {
                            service.dispatch(message, respond);
                        }
                    }
                }
            },
        )?);
        *endpoint.endpoint.write() = Some(running.address().into());
        Ok(running)
    }
}
impl Drop for RunningShard {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(mut server) = self.server.take() {
            server.shutdown();
        }
        self.membership.take();
        self.replica_inspection.take();
        self.gateway.take();
        // The Store owns prepared workers. Closing a listener is not an Abort.
    }
}
