//! Listener-local connection and operation ownership. Inspection copies handles
//! under the registry lock; BSON construction and command work run without it.
use crate::error::{Error, Result};
use bson::{doc, Bson, Document};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Instant,
};

mod background;
pub(crate) use background::Background;

#[derive(Default)]
struct State {
    next_operation: u32,
    connections: BTreeMap<i64, Client>,
}

#[derive(Clone)]
struct Client {
    background: Option<Arc<background::Description>>,
    owner: Option<crate::authorization::access::Owner>,
    address: Option<String>,
    metadata: Option<Arc<Document>>,
    operation: Option<Arc<Active>>,
}

struct Active {
    id: u32,
    exhaust: bool,
    started: Instant,
    command: Arc<Document>,
    source: OnceLock<String>,
    interrupted: Arc<AtomicI32>,
    checks: AtomicU64,
    waiting_for_backup: AtomicBool,
    backup_wait_micros: AtomicU64,
    session: Mutex<Option<Document>>,
    cursor: Mutex<Option<Document>>,
    deadline: OnceLock<Instant>,
    phase: Mutex<Option<Arc<Phase>>>,
}

struct Phase {
    kind: &'static str,
    namespace: String,
    command: Document,
}

pub(crate) struct Registry {
    host: String,
    process: bson::oid::ObjectId,
    state: Mutex<State>,
    shutdown: Option<Arc<AtomicBool>>,
    pub(crate) logs: crate::server_admin::Logs,
    pub(crate) metrics: crate::server_admin::Metrics,
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "operation registry is poisoned")
}

impl Registry {
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn new(host: String) -> Arc<Self> {
        Self::configured(host, None, 1)
    }

    pub fn listening(host: String, shutdown: Arc<AtomicBool>, limit: usize) -> Arc<Self> {
        Self::configured(host, Some(shutdown), limit)
    }

    fn configured(host: String, shutdown: Option<Arc<AtomicBool>>, limit: usize) -> Arc<Self> {
        Arc::new(Self {
            host,
            process: bson::oid::ObjectId::new(),
            state: Mutex::new(State::default()),
            shutdown,
            logs: crate::server_admin::Logs::default(),
            metrics: crate::server_admin::Metrics::new(limit),
        })
    }

    pub fn client_counts(&self) -> Result<crate::server_admin::Clients> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        let connections = state
            .connections
            .values()
            .filter(|client| client.background.is_none());
        let mut clients = crate::server_admin::Clients {
            current: connections.clone().count(),
            ..Default::default()
        };
        for active in connections.filter_map(|client| client.operation.as_ref()) {
            clients.active += 1;
            if active.waiting_for_backup.load(Ordering::Acquire) {
                clients.pending += 1;
            } else {
                let name = active
                    .command
                    .keys()
                    .next()
                    .and_then(bson::FieldName::as_str)
                    .unwrap_or("");
                if matches!(name, "hello" | "isMaster" | "ismaster")
                    && active.command.contains_key("topologyVersion")
                {
                    clients.awaiting_topology += 1;
                    if active.exhaust {
                        if name == "hello" {
                            clients.exhaust_hello += 1;
                        } else {
                            clients.exhaust_legacy += 1;
                        }
                    }
                }
                if crate::server_admin::writes(name) {
                    clients.writers += 1;
                } else if crate::server_admin::reads(name) {
                    clients.readers += 1;
                }
            }
        }
        Ok(clients)
    }

    pub fn request_shutdown(&self) -> Result<()> {
        // The transport, never a client-supplied hostname or request field,
        // determines whether this unauthenticated peer is local.
        let local = client_address()
            .ok()
            .and_then(|v| v.parse::<std::net::SocketAddr>().ok())
            .is_some_and(|address| address.ip().to_canonical().is_loopback());
        let Some(stop) = self.shutdown.as_ref().filter(|_| local) else {
            return Err(Error::new(
                13,
                "Unauthorized",
                "shutdown must run from localhost when running db without auth",
            ));
        };
        stop.store(true, Ordering::Release);
        Ok(())
    }

    pub fn interrupt_all(&self) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for operation in state
            .connections
            .values()
            .filter_map(|client| client.operation.as_ref())
        {
            crate::session_cache::mark_interrupted(&operation.interrupted, 11600);
        }
    }

    pub fn connect(self: &Arc<Self>, id: i64, address: Option<String>) -> Result<Connection> {
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        if state.connections.contains_key(&id) {
            return Err(Error::new(
                1,
                "InternalError",
                "connection is already registered",
            ));
        }
        state.connections.insert(
            id,
            Client {
                background: None,
                owner: None,
                address,
                metadata: None,
                operation: None,
            },
        );
        self.metrics.connected();
        drop(state);
        if self.shutdown.is_some() {
            self.logs.connection(id, true);
        }
        Ok(Connection {
            registry: Arc::clone(self),
            id,
        })
    }

    pub fn interrupt(&self, id: u32) -> Result<()> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        for client in state.connections.values() {
            // Resolve the id and its owner together under the registry lock.
            // An operation outside the caller's inventory behaves like an absent id.
            if let Some(operation) = client.operation.as_ref().filter(|operation| {
                operation.id == id
                    && crate::authorization::access::may_observe(client.owner.as_ref(), true)
            }) {
                crate::session_cache::mark_interrupted(&operation.interrupted, 11601);
            }
        }
        Ok(())
    }

    pub fn snapshot(&self, include_idle: bool) -> Result<Vec<Document>> {
        self.visible(include_idle, true)
    }

    pub(crate) fn visible(&self, include_idle: bool, all_users: bool) -> Result<Vec<Document>> {
        let clients: Vec<_> = self
            .state
            .lock()
            .map_err(|_| poisoned())?
            .connections
            .iter()
            .filter(|(_, client)| {
                include_idle || (client.background.is_none() && client.operation.is_some())
            })
            .filter(|(_, client)| {
                crate::authorization::access::may_observe(client.owner.as_ref(), all_users)
            })
            .map(|(id, client)| (*id, client.clone()))
            .collect();
        let timestamp =
            crate::expression::diagnostic_date(bson::DateTime::now().timestamp_millis());
        clients
            .into_iter()
            .map(|(id, client)| {
                if let Some(job) = client.background {
                    return job.describe(&self.host, &timestamp, client.operation.as_deref());
                }
                let mut row = doc! {"type":"op", "host":&self.host, "desc":format!("conn{id}")};
                row.insert(
                    "connectionId",
                    i32::try_from(id)
                        .map(bson::Bson::Int32)
                        .unwrap_or(bson::Bson::Int64(id)),
                );
                if let Some(address) = client.address {
                    row.insert("client", address);
                }
                if let Some(metadata) = client.metadata {
                    if let Ok(application) = metadata.get_document("application") {
                        if let Ok(name) = application.get_str("name") {
                            row.insert("appName", name);
                        }
                    }
                    row.insert("clientMetadata", (*metadata).clone());
                }
                if let Some(owner) = client.owner {
                    row.insert(
                        "effectiveUsers",
                        vec![doc! {"user":owner.name.name,"db":owner.name.db}],
                    );
                }
                row.insert("active", client.operation.is_some());
                row.insert("currentOpTime", &timestamp);
                row.insert("isFromUserConnection", true);
                row.insert("threaded", true);
                if let Some(operation) = client.operation {
                    row.insert("opid", operation.id as i32);
                    if let Some(session) = &*operation.session.lock().map_err(|_| poisoned())? {
                        row.insert("lsid", session.clone());
                    }
                    let elapsed = operation.started.elapsed();
                    row.insert(
                        "secs_running",
                        elapsed.as_secs().min(i64::MAX as u64) as i64,
                    );
                    row.insert(
                        "microsecs_running",
                        elapsed.as_micros().min(i64::MAX as u128) as i64,
                    );
                    let command = operation.command.as_ref();
                    let name = command.keys().next().and_then(bson::FieldName::as_str);
                    let database = command.get_str("$db").unwrap_or("");
                    let collection = if name == Some("getMore") {
                        command.get_str("collection").ok()
                    } else {
                        command
                            .keys()
                            .next()
                            .and_then(|name| command.get_str(name).ok())
                    };
                    let namespace = if name == Some("currentOp")
                        || (name == Some("aggregate") && collection.is_none())
                    {
                        format!("{database}.$cmd.aggregate")
                    } else if name == Some("waitForFailPoint")
                        || name == Some("getMore")
                            && collection.is_some_and(|name| name.starts_with("$cmd."))
                    {
                        format!("{database}.$cmd")
                    } else if let Some(collection) = collection {
                        format!("{database}.{collection}")
                    } else {
                        format!("{database}.$cmd")
                    };
                    let kind = match name {
                        Some("find") => "query",
                        Some("getMore") => "getmore",
                        Some("insert") => "insert",
                        Some("update") => "update",
                        Some("delete") => "remove",
                        _ => "command",
                    };
                    let phase = operation.phase.lock().map_err(|_| poisoned())?.clone();
                    row.insert("op", phase.as_ref().map_or(kind, |phase| phase.kind));
                    row.insert(
                        "ns",
                        phase
                            .as_ref()
                            .map_or(namespace.as_str(), |phase| &phase.namespace),
                    );
                    row.insert("redacted", active_sensitive(command));
                    row.insert(
                        "command",
                        phase
                            .as_ref()
                            .map_or(command, |phase| &phase.command)
                            .clone(),
                    );
                    if matches!(
                        name,
                        Some("find" | "aggregate" | "currentOp" | "distinct" | "getMore")
                    ) {
                        row.insert("queryFramework", "mako");
                    }
                    if let Some(cursor) = &*operation.cursor.lock().map_err(|_| poisoned())? {
                        row.insert("cursor", cursor.clone());
                    }
                    if operation.interrupted.load(Ordering::Acquire) != 0 {
                        row.insert("killPending", true);
                    }
                    if operation.waiting_for_backup.load(Ordering::Acquire) {
                        row.insert("waitingForLock", true);
                        row.insert(
                            "locks",
                            doc! {"ReplicationStateTransition":"w", "Global":"w"},
                        );
                        row.insert(
                            "lockStats",
                            doc! {
                                "ReplicationStateTransition":{"acquireCount":{"w":1_i64}},
                                "Global":{"acquireCount":{"w":1_i64},"acquireWaitCount":{"w":1_i64}}
                            },
                        );
                    }
                    row.insert(
                        "numInterruptChecks",
                        operation
                            .checks
                            .load(Ordering::Relaxed)
                            .min(i64::MAX as u64) as i64,
                    );
                }
                Ok(row)
            })
            .collect()
    }
}

pub(crate) struct Connection {
    registry: Arc<Registry>,
    id: i64,
}

impl Connection {
    /// Give a direct caller the same cursor and storage counters as a TCP
    /// connection. Keep the registry across calls on this context. There
    /// is no listener address or shutdown authority on this path.
    pub fn begin_embedded(
        slot: &mut Option<Self>,
        command: &Document,
        id: i64,
    ) -> Result<Option<Scope>> {
        if CURRENT.with(|current| current.borrow().is_some()) {
            return Ok(None);
        }
        if slot.as_ref().is_none_or(|connection| connection.id != id) {
            let registry = Registry::new("embedded".into());
            *slot = Some(registry.connect(id, None)?);
        }
        slot.as_ref().unwrap().begin(command).map(Some)
    }

    pub fn metrics(&self) -> &crate::server_admin::Metrics {
        &self.registry.metrics
    }

    pub fn completed(&self, command: &Document, reply: &Document) {
        CURRENT.with(|slot| {
            if let Some(current) = slot.borrow().as_ref() {
                let waited = current.active.backup_wait_micros.load(Ordering::Relaxed);
                self.metrics().completed(
                    command,
                    reply,
                    current.active.started.elapsed(),
                    waited,
                    current.active.source.get().map(String::as_str),
                );
            }
        });
    }

    pub fn stopping(&self) -> bool {
        self.registry
            .shutdown
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    pub fn begin(&self, command: &Document) -> Result<Scope> {
        self.begin_wire(command, None, false)
    }

    pub(crate) fn process(&self) -> bson::oid::ObjectId {
        self.registry.process
    }

    pub(crate) fn begin_wire(
        &self,
        command: &Document,
        socket: Option<Arc<std::net::TcpStream>>,
        exhaust: bool,
    ) -> Result<Scope> {
        let active = self.activate(command, exhaust)?;
        Ok(self.enter(active, socket))
    }

    fn activate(&self, command: &Document, exhaust: bool) -> Result<Arc<Active>> {
        let command = Arc::new(diagnostic_command(command));
        let mut state = self.registry.state.lock().map_err(|_| poisoned())?;
        if self.stopping() {
            return Err(Error::new(
                11600,
                "InterruptedAtShutdown",
                "interrupted at shutdown",
            ));
        }
        if state
            .connections
            .get(&self.id)
            .is_none_or(|client| client.operation.is_some())
        {
            return Err(Error::new(
                1,
                "InternalError",
                "connection is absent or already running",
            ));
        }
        let id = loop {
            state.next_operation = state.next_operation.wrapping_add(1);
            let next = state.next_operation;
            if next != 0
                && !state
                    .connections
                    .values()
                    .any(|client| client.operation.as_ref().is_some_and(|op| op.id == next))
            {
                break next;
            }
        };
        let active = Arc::new(Active {
            id,
            exhaust,
            started: Instant::now(),
            command,
            source: OnceLock::new(),
            interrupted: Arc::new(AtomicI32::new(0)),
            checks: AtomicU64::new(0),
            waiting_for_backup: AtomicBool::new(false),
            backup_wait_micros: AtomicU64::new(0),
            session: Mutex::new(None),
            cursor: Mutex::new(None),
            deadline: OnceLock::new(),
            phase: Mutex::new(None),
        });
        let client = state.connections.get_mut(&self.id).unwrap();
        // Until the per-operation account refresh completes, the new
        // request must not appear under an earlier authenticated owner.
        client.owner = None;
        client.operation = Some(Arc::clone(&active));
        Ok(active)
    }

    fn enter(&self, active: Arc<Active>, socket: Option<Arc<std::net::TcpStream>>) -> Scope {
        let current = Current {
            registry: Arc::clone(&self.registry),
            connection: self.id,
            active,
            socket,
            #[cfg(target_os = "linux")]
            output_sender: None,
        };
        Scope {
            previous: CURRENT.with(|slot| slot.replace(Some(current))),
            owned_connection: None,
            _thread: PhantomData,
        }
    }

    pub fn remember_client(&self, metadata: &Document) -> Result<()> {
        let metadata = Arc::new(metadata.clone());
        let mut state = self.registry.state.lock().map_err(|_| poisoned())?;
        if let Some(client) = state.connections.get_mut(&self.id) {
            client.metadata.get_or_insert(metadata);
        }
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut state) = self.registry.state.lock() {
            if state
                .connections
                .remove(&self.id)
                .is_some_and(|client| client.background.is_some())
            {
                return;
            }
        }
        if self.registry.shutdown.is_some() {
            self.registry.logs.connection(self.id, false);
        }
    }
}

struct Current {
    registry: Arc<Registry>,
    connection: i64,
    active: Arc<Active>,
    socket: Option<Arc<std::net::TcpStream>>,
    #[cfg(target_os = "linux")]
    output_sender: Option<std::os::unix::net::UnixStream>,
}
thread_local! { static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) }; }

pub(crate) struct Scope {
    previous: Option<Current>,
    owned_connection: Option<Connection>,
    _thread: PhantomData<Rc<()>>,
}

impl Scope {
    /// Direct library calls have no socket owner. Give them an isolated runtime
    /// while preserving the listener's scope for ordinary network dispatch.
    pub fn ensure(command: &Document, connection_id: i64) -> Result<Option<Self>> {
        if CURRENT.with(|slot| slot.borrow().is_some()) {
            return Ok(None);
        }
        let connection = Registry::new("embedded".into()).connect(connection_id, None)?;
        let mut scope = connection.begin(command)?;
        scope.owned_connection = Some(connection);
        Ok(Some(scope))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|slot| {
            if let Some(current) = slot.replace(self.previous.take()) {
                if let Ok(mut state) = current.registry.state.lock() {
                    if let Some(client) = state.connections.get_mut(&current.connection) {
                        if client
                            .operation
                            .as_ref()
                            .is_some_and(|op| op.id == current.active.id)
                        {
                            client.operation = None;
                        }
                    }
                }
            }
        });
    }
}

pub(crate) fn registry() -> Result<Arc<Registry>> {
    CURRENT
        .with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|current| Arc::clone(&current.registry))
        })
        .ok_or_else(|| Error::new(1, "InternalError", "missing operation scope"))
}

pub(crate) fn set_owner(owner: Option<crate::authorization::access::Owner>) {
    CURRENT.with_borrow(|current| {
        if let Some(current) = current {
            if let Ok(mut state) = current.registry.state.lock() {
                if let Some(client) = state.connections.get_mut(&current.connection) {
                    client.owner = owner;
                }
            }
        }
    });
}

pub(crate) fn profile_client(row: &mut Document) {
    CURRENT.with(|slot| {
        let current = slot.borrow();
        let Some(current) = current.as_ref() else {
            return;
        };
        let Ok(state) = current.registry.state.lock() else {
            return;
        };
        let Some(client) = state.connections.get(&current.connection) else {
            return;
        };
        if let Some(address) = client
            .address
            .as_ref()
            .and_then(|v| v.parse::<std::net::SocketAddr>().ok())
        {
            row.insert("client", address.ip().to_canonical().to_string());
        }
        if let Some(app) = client
            .metadata
            .as_ref()
            .and_then(|v| v.get_document("application").ok())
            .and_then(|v| v.get_str("name").ok())
        {
            row.insert("appName", app);
        }
    });
}

pub(crate) fn client_address() -> Result<String> {
    CURRENT.with(|slot| {
        let current = slot.borrow();
        let current = current
            .as_ref()
            .ok_or_else(|| Error::new(1, "InternalError", "missing operation scope"))?;
        let state = current.registry.state.lock().map_err(|_| poisoned())?;
        state
            .connections
            .get(&current.connection)
            .and_then(|client| client.address.clone())
            .ok_or_else(|| {
                Error::new(
                    1,
                    "InternalError",
                    "current connection has no remote address",
                )
            })
    })
}

pub(crate) fn current_id() -> Option<i32> {
    CURRENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|current| current.active.id as i32)
    })
}

/// Expose a blocked write while its worker has released the catalog gate.
pub(crate) struct BackupWait(Option<Arc<Active>>, Instant);

impl BackupWait {
    pub fn enter() -> Self {
        Self(
            CURRENT.with(|slot| {
                slot.borrow().as_ref().map(|current| {
                    current
                        .active
                        .waiting_for_backup
                        .store(true, Ordering::Release);
                    Arc::clone(&current.active)
                })
            }),
            Instant::now(),
        )
    }
}

impl Drop for BackupWait {
    fn drop(&mut self) {
        if let Some(active) = &self.0 {
            active.backup_wait_micros.fetch_add(
                self.1.elapsed().as_micros().min(u64::MAX as u128) as u64,
                Ordering::Relaxed,
            );
            active.waiting_for_backup.store(false, Ordering::Release);
        }
    }
}

pub(crate) fn current_token() -> Option<Arc<AtomicI32>> {
    CURRENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|current| Arc::clone(&current.active.interrupted))
    })
}

fn active_sensitive(command: &Document) -> bool {
    matches!(
        command.keys().next().and_then(bson::FieldName::as_str),
        Some("createUser" | "updateUser" | "authenticate" | "saslStart" | "saslContinue")
    ) || command.contains_key("speculativeAuthenticate")
}

fn diagnostic_command(command: &Document) -> Document {
    if !active_sensitive(command) {
        return command.clone();
    }
    // Never retain a copy of a password or a SASL message in the registry.
    let mut redacted = Document::new();
    if let Some(name) = command.keys().next() {
        redacted.insert(name, "###");
    }
    if let Ok(db) = command.get_str("$db") {
        redacted.insert("$db", db);
    }
    if command.contains_key("speculativeAuthenticate") {
        redacted.insert("speculativeAuthenticate", "###");
    }
    redacted
}

pub(crate) fn current_command() -> Option<Arc<Document>> {
    CURRENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|current| Arc::clone(&current.active.command))
    })
}

/// Retain the source selected for the top-level command. A lookup or
/// subpipeline on another collection must not redirect its counters.
pub(crate) fn resolved_source(db: &str, requested: &str, physical: &str) {
    if requested == physical {
        return;
    }
    CURRENT.with(|slot| {
        let current = slot.borrow();
        let Some(active) = current.as_ref().map(|current| &current.active) else {
            return;
        };
        if active.command.get_str("$db") != Ok(db) || active.source.get().is_some() {
            return;
        }
        let cmd = active
            .command
            .get_document("explain")
            .unwrap_or(&active.command);
        if cmd.values().next().and_then(Bson::as_str) == Some(requested) {
            let _ = active.source.set(format!("{db}.{physical}"));
        }
    });
}

// A latency snapshot in the first batch observes the aggregate itself.
// In getMore the initial request has already been recorded.
pub(crate) fn running_aggregate_micros() -> Option<i64> {
    CURRENT.with(|slot| {
        let current = slot.borrow();
        let active = &current.as_ref()?.active;
        (active.command.keys().next()?.as_str() == Some("aggregate"))
            .then(|| active.started.elapsed().as_micros().min(i64::MAX as u128) as i64)
    })
}

pub(crate) struct PhaseScope {
    active: Option<Arc<Active>>,
    previous: Option<Arc<Phase>>,
    _thread: PhantomData<Rc<()>>,
}

impl PhaseScope {
    pub fn enter(
        kind: &'static str,
        database: &str,
        collection: &str,
        mut command: Document,
    ) -> Result<Self> {
        let active = CURRENT.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|current| Arc::clone(&current.active))
        });
        let previous = if let Some(active) = &active {
            if let Some(comment) = active.command.get("comment") {
                command.insert("comment", comment.clone());
            }
            active
                .phase
                .lock()
                .map_err(|_| poisoned())?
                .replace(Arc::new(Phase {
                    kind,
                    namespace: format!("{database}.{collection}"),
                    command,
                }))
        } else {
            None
        };
        Ok(Self {
            active,
            previous,
            _thread: PhantomData,
        })
    }
}

impl Drop for PhaseScope {
    fn drop(&mut self) {
        if let Some(active) = &self.active {
            if let Ok(mut phase) = active.phase.lock() {
                *phase = self.previous.take();
            }
        }
    }
}

/// Close of the forwarding socket cancels pending output on the primary,
/// including writes blocked behind a backup lock. Keep the descriptor
/// private to this operation to avoid affecting the next worker request.
#[cfg(target_os = "linux")]
pub(crate) fn observe_output_sender(
    stream: &std::os::unix::net::UnixStream,
) -> std::io::Result<()> {
    CURRENT.with(|slot| {
        let mut slot = slot.borrow_mut();
        let operation = slot.as_mut().ok_or(std::io::ErrorKind::NotConnected)?;
        operation.output_sender = Some(stream.try_clone()?);
        Ok(())
    })
}

fn client_disconnect() -> Error {
    Error::new(
        279,
        "ClientDisconnect",
        "operation was interrupted because a client disconnected",
    )
}

pub(crate) fn check_wait() -> Result<()> {
    crate::session_cache::check_interrupt()?;
    if disconnected() {
        return Err(client_disconnect());
    }
    Ok(())
}

pub(crate) fn disconnected() -> bool {
    CURRENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|s| s.socket.as_deref())
            .is_some_and(socket_closed)
    })
}

/// Poll the control descriptor without consuming bytes or changing socket
/// options shared with the TLS reader.
fn socket_closed(socket: &impl std::os::fd::AsFd) -> bool {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    let flags = PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = flags | PollFlags::RDHUP;
    let mut fds = [PollFd::new(socket, flags)];
    matches!(poll(&mut fds, Some(&Timespec::default())), Ok(1))
        && fds[0].revents().intersects(flags)
}

pub(crate) fn checked_interrupt() -> Result<()> {
    CURRENT.with(|slot| {
        if let Some(current) = slot.borrow().as_ref() {
            current.active.checks.fetch_add(1, Ordering::Relaxed);
            #[cfg(target_os = "linux")]
            if current.output_sender.as_ref().is_some_and(socket_closed) {
                return Err(client_disconnect());
            }
            if current
                .active
                .deadline
                .get()
                .is_some_and(|deadline| Instant::now() >= *deadline)
            {
                return Err(Error::new(
                    50,
                    "MaxTimeMSExpired",
                    "operation exceeded time limit",
                ));
            }
        }
        Ok(())
    })
}

pub(crate) fn set_deadline(deadline: Option<Instant>) {
    CURRENT.with(|slot| {
        if let (Some(current), Some(deadline)) = (slot.borrow().as_ref(), deadline) {
            let _ = current.active.deadline.set(deadline);
        }
    });
}

pub(crate) fn remaining_time() -> Option<std::time::Duration> {
    CURRENT.with(|slot| {
        slot.borrow().as_ref().and_then(|current| {
            current
                .active
                .deadline
                .get()
                .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        })
    })
}

pub(crate) fn attach_cursor(
    id: i64,
    diagnostic: &crate::cursor_diagnostic::Diagnostic,
) -> Result<()> {
    CURRENT.with(|slot| {
        if let Some(current) = slot.borrow().as_ref() {
            let mut cursor = diagnostic.document(id);
            cursor.insert("operationUsingCursorId", current.active.id as i32);
            *current.active.cursor.lock().map_err(|_| poisoned())? = Some(cursor);
        }
        Ok(())
    })
}

pub(crate) fn truncate(row: &mut Document) -> Result<()> {
    fn command(value: &mut Document) -> Result<()> {
        if crate::codec::encode(value)?.len() <= 1000 {
            return Ok(());
        }
        let mut abbreviated = value.clone();
        let comment = abbreviated.remove("comment");
        let mut bytes = Vec::new();
        crate::bson_diagnostic::document(&mut bytes, &abbreviated)?;
        if bytes.len() > 1000 {
            bytes.truncate(997);
            bytes.extend_from_slice(b"...");
        }
        let text = match String::from_utf8(bytes) {
            Ok(text) => bson::Bson::String(text),
            Err(error) => bson::Bson::RawString(error.into_bytes()),
        };
        *value = doc! {"$truncated":text};
        if let Some(comment) = comment {
            value.insert("comment", comment);
        }
        Ok(())
    }
    if let Ok(value) = row.get_document_mut("command") {
        command(value)?;
    }
    if let Ok(cursor) = row.get_document_mut("cursor") {
        if let Ok(value) = cursor.get_document_mut("originatingCommand") {
            command(value)?;
        }
    }
    Ok(())
}

pub(crate) fn attach_session(id: &crate::session::Id) -> Result<()> {
    CURRENT.with(|slot| {
        if let Some(current) = slot.borrow().as_ref() {
            *current.active.session.lock().map_err(|_| poisoned())? = Some(id.to_document());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_secrets_are_removed_before_operation_registration() {
        let registry = Registry::new("test:1".into());
        let client = registry.connect(1, None).unwrap();
        for command in [
            doc! {"createUser":"example","pwd":"sensitive","$db":"test"},
            doc! {"updateUser":"example","pwd":"sensitive","$db":"test"},
            doc! {"saslStart":1,"payload":"sensitive","$db":"test"},
            doc! {"saslContinue":1,"payload":"sensitive","$db":"test"},
            doc! {"authenticate":1,"payload":"sensitive","$db":"test"},
            doc! {"hello":1,"speculativeAuthenticate":{"payload":"sensitive"},"$db":"test"},
        ] {
            let _scope = client.begin(&command).unwrap();
            let active = current_command().unwrap();
            let rows = registry.snapshot(false).unwrap();
            assert_eq!(rows[0].get_bool("redacted"), Ok(true));
            assert_eq!(rows[0].get_document("command").unwrap(), active.as_ref());
            assert!(!format!("{rows:?}").contains("sensitive"));
        }
    }

    #[test]
    fn operation_ids_and_cancellation_do_not_leak_between_requests() {
        let registry = Registry::new("test:1".into());
        let client = registry.connect(7, Some("test:2".into())).unwrap();
        assert!(registry.snapshot(false).unwrap().is_empty());
        let first = client.begin(&doc! {"find":"rows", "$db":"test"}).unwrap();
        let token = current_token().unwrap();
        let rows = registry.snapshot(false).unwrap();
        let id = rows[0].get_i32("opid").unwrap() as u32;
        assert_eq!(rows[0].get_str("ns").unwrap(), "test.rows");
        registry.interrupt(id).unwrap();
        assert_eq!(token.load(Ordering::Acquire), 11601);
        drop(first);
        assert!(registry.snapshot(false).unwrap().is_empty());
        let second = client.begin(&doc! {"ping":1,"$db":"admin"}).unwrap();
        registry.interrupt(id).unwrap();
        assert_eq!(current_token().unwrap().load(Ordering::Acquire), 0);
        drop(second);
        assert_eq!(registry.snapshot(true).unwrap().len(), 1);
        drop(client);
        assert!(registry.snapshot(true).unwrap().is_empty());
    }

    #[test]
    fn operation_phases_restore_parent_and_keep_original_command() {
        let registry = Registry::new("test:1".into());
        let client = registry.connect(1, None).unwrap();
        let command = doc! {"bulkWrite":1,"comment":{"tag":1},"$db":"admin"};
        let _scope = client.begin(&command).unwrap();
        let id = registry.snapshot(false).unwrap()[0]
            .get_i32("opid")
            .unwrap();
        let phase = PhaseScope::enter("bulkWrite", "one", "rows", doc! {"update":0}).unwrap();
        assert_eq!(*current_command().unwrap(), command);
        {
            let _nested = PhaseScope::enter("update", "two", "rows", doc! {"q":{}}).unwrap();
            let row = registry.snapshot(false).unwrap().remove(0);
            assert_eq!(row.get_str("ns"), Ok("two.rows"));
            assert_eq!(
                row.get_document("command").unwrap(),
                &doc! {"q":{},"comment":{"tag":1}}
            );
        }
        let row = registry.snapshot(false).unwrap().remove(0);
        assert_eq!(row.get_str("op"), Ok("bulkWrite"));
        assert_eq!(row.get_str("ns"), Ok("one.rows"));
        registry.interrupt(id as u32).unwrap();
        drop(phase);
        let row = registry.snapshot(false).unwrap().remove(0);
        assert_eq!(row.get_document("command").unwrap(), &command);
        assert_eq!(row.get_bool("killPending"), Ok(true));
    }

    #[test]
    fn operation_deadline_expires_only_its_own_scope() {
        let registry = Registry::new("test:1".into());
        let client = registry.connect(1, None).unwrap();
        let scope = client.begin(&doc! {"aggregate":1,"$db":"admin"}).unwrap();
        set_deadline(Some(Instant::now()));
        assert_eq!(remaining_time(), Some(std::time::Duration::ZERO));
        assert_eq!(checked_interrupt().unwrap_err().code, 50);
        drop(scope);
        let _next = client.begin(&doc! {"ping":1,"$db":"admin"}).unwrap();
        assert_eq!(remaining_time(), None);
        checked_interrupt().unwrap();
    }
}
