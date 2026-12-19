use mako_kv::{runtime::RuntimeBackend, Backend, Bound, SqlScope};
use mako_runtime::{manager, node, rpc::Network};
use mako_sharding::{types::TxnId, wire as control};
use mako_sql::{Connection, Database, StepResult};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(feature = "test-hooks")]
pub const AUX_NAMESPACE: [u8; 16] = [12; 16];
pub const NAMESPACE: [u8; 16] = [11; 16];
const TIMEOUT: Duration = Duration::from_secs(45);

pub fn wait(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < end, "distributed SQL progress deadline");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn query(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut statement = conn.prepare(sql).unwrap();
    let mut rows = Vec::new();
    loop {
        match statement
            .step()
            .unwrap_or_else(|e| panic!("{sql}: {e:?}; {:?}", conn.last_storage_error()))
        {
            StepResult::Row => rows.push(values(statement.row().unwrap())),
            StepResult::Done => return rows,
            other => panic!(
                "{sql}: unexpected SQL step: {other:?}; storage={:?}; transaction={:?}",
                conn.last_storage_error(),
                conn.get_tx_state()
            ),
        }
    }
}
fn values(row: &turso_core::connection::Row) -> Vec<Value> {
    row.get_values()
        .map(|v| match v {
            mako_sql::Value::Null => Value::Null,
            mako_sql::Value::Numeric(mako_sql::Numeric::Integer(v)) => json!(v),
            mako_sql::Value::Numeric(mako_sql::Numeric::Float(v)) => json!(f64::from(*v)),
            mako_sql::Value::Text(v) => {
                json!(v.as_str().expect("JSON fixture projection requires UTF-8"))
            }
            mako_sql::Value::Blob(v) => json!(v.as_slice()),
            mako_sql::Value::ZeroBlob(length) => {
                let mut materialized = mako_sql::Value::ZeroBlob(*length);
                materialized
                    .materialize_zero_blob()
                    .expect("test BLOB allocation");
                json!(materialized.as_blob().as_slice())
            }
        })
        .collect()
}

#[cfg(feature = "test-hooks")]
struct Observed {
    runtime: Arc<RuntimeBackend>,
    ids: std::sync::Mutex<Vec<mako_kv::TransactionId>>,
}
#[cfg(feature = "test-hooks")]
impl Observed {
    fn capture(
        &self,
        result: mako_kv::Result<Box<dyn mako_kv::Session>>,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        result.inspect(|s| self.ids.lock().unwrap().push(s.id()))
    }
}
#[cfg(feature = "test-hooks")]
impl Backend for Observed {
    fn ready(&self) -> bool {
        self.runtime.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.capture(self.runtime.begin())
    }
    fn begin_sql(&self, table: u64) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.capture(self.runtime.begin_sql(table))
    }
    fn begin_sql_scoped(&self, scope: SqlScope) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.capture(self.runtime.begin_sql_scoped(scope))
    }
    fn read_sql_metadata(
        &self,
        scope: mako_kv::SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.runtime
            .read_sql_metadata(scope, key)
            .inspect(|read| self.ids.lock().unwrap().push(read.transaction))
            .inspect_err(|error| {
                if let Some(id) = error.transaction_id() {
                    self.ids.lock().unwrap().push(id);
                }
            })
    }
    fn resolve(&self, id: mako_kv::TransactionId) -> mako_kv::Result<mako_kv::Outcome> {
        self.runtime.resolve(id)
    }
}

pub fn child() {
    let Ok(file) = std::env::var("MAKO_SQL_DISTRIBUTED_CONFIG") else {
        return;
    };
    let bytes = std::fs::read(file).unwrap();
    let role = std::env::var("MAKO_SQL_DISTRIBUTED_ROLE").unwrap();
    if role == "manager" {
        let manager =
            manager::RunningManager::start(serde_json::from_slice(&bytes).unwrap()).unwrap();
        wait(|| manager.ready());
        println!("REPLY {}", json!({"ready":true}));
        std::io::stdout().flush().unwrap();
        std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
        drop(manager);
        return;
    }
    let backend =
        Arc::new(RuntimeBackend::open_config(serde_json::from_slice(&bytes).unwrap()).unwrap());
    // A new follower can report Raft progress before it can serve SQL.
    if role != "follower" {
        backend.wait_ready(TIMEOUT).unwrap();
    }

    #[cfg(feature = "test-hooks")]
    let observed = Arc::new(Observed {
        runtime: backend.clone(),
        ids: std::sync::Mutex::new(Vec::new()),
    });
    #[cfg(feature = "test-hooks")]
    let db = Database::new(observed.clone(), 1, NAMESPACE);
    #[cfg(not(feature = "test-hooks"))]
    let db = Database::new(backend.clone(), 1, NAMESPACE);
    #[cfg(feature = "test-hooks")]
    let mut pending_commit: Option<(
        mako_runtime::client::completion_pause::Pause,
        std::thread::JoinHandle<Result<(), mako_sql::LimboError>>,
    )> = None;

    let mut conn = None;
    println!("REPLY {}", json!({"ready":true}));
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = match request["command"].as_str().unwrap() {
            "replica_status" => {
                let mut status = backend.replica_status().unwrap();
                status.voters.sort_unstable();
                json!({"ok":status.healthy,"leader":status.leader_id,"commit":status.committed_index,
                    "applied":status.applied_index,"voters":status.voters,"membership":status.membership_index,
                    "term":status.term,"serving":status.serving,"learners":status.learners})
            }
            "connect" => {
                #[cfg(feature = "test-hooks")]
                if request["lose_commit_reply"] == true {
                    mako_kv::runtime::drop_next_commit_reply();
                }
                #[cfg(feature = "test-hooks")]
                let db = if request["with_aux"] == true {
                    db.clone()
                        .with_catalog("aux", &Database::new(observed.clone(), 1, AUX_NAMESPACE))
                        .unwrap()
                } else {
                    db.clone()
                };
                let reply = match db.connect() {
                    Ok(connection) => {
                        conn = Some(connection);
                        json!({"ok":true,"connected":true})
                    }
                    Err(error) => json!({"ok":false,"error":error.sql.to_string(),
                        "storage":error.storage.as_ref().map(|e|format!("{:?}",e.kind())),
                        "id":error.storage.and_then(|e|e.transaction_id()),
                        "connected":conn.is_some(),"rows_before_error":[]}),
                };
                #[cfg(feature = "test-hooks")]
                let reply = {
                    let mut reply = reply;
                    let ids = observed.ids.lock().unwrap();
                    reply["captures"] = json!(ids.len());
                    reply["captured_ids"] = json!(*ids);
                    reply
                };
                reply
            }
            #[cfg(feature = "test-hooks")]
            "connection_state" => {
                let ids = observed.ids.lock().unwrap();
                json!({"ok":true,"connected":conn.is_some(),
                    "captures":ids.len(),"captured_ids":*ids})
            }
            "close" => {
                conn.take();
                json!({"ok":true})
            }
            "query" => {
                json!({"ok":true,"rows":query(conn.as_ref().unwrap(),request["sql"].as_str().unwrap())})
            }
            #[cfg(feature = "test-hooks")]
            "query_result" => {
                let connection = conn.as_ref().unwrap();
                let mut rows = Vec::new();
                let result = connection
                    .prepare(request["sql"].as_str().unwrap())
                    .and_then(|mut statement| {
                        statement.run_with_row_callback(|row| {
                            rows.push(values(row));
                            Ok(())
                        })
                    });
                let mut reply = match result {
                    Ok(()) => json!({"ok":true,"rows":rows}),
                    Err(error) => {
                        let storage = connection.last_storage_error();
                        json!({"ok":false,"error":error.to_string(),
                            "storage":storage.as_ref().map(|e|format!("{:?}",e.kind())),
                            "id":storage.and_then(|e|e.transaction_id()),"rows_before_error":rows})
                    }
                };
                reply["captures"] = json!(observed.ids.lock().unwrap().len());
                reply
            }
            "execute" => {
                let c = conn.as_ref().unwrap();
                match c.execute(request["sql"].as_str().unwrap()) {
                    Ok(()) => json!({"ok":true}),
                    Err(e) => {
                        json!({"ok":false,"error":e.to_string(),"code":e.sqlite_extended_result_code(),"id":c.last_storage_error().and_then(|e|e.transaction_id())})
                    }
                }
            }

            "resolve" => match db.resolve(serde_json::from_value(request["id"].clone()).unwrap()) {
                Ok(outcome) => json!({"ok":true,"outcome":format!("{outcome:?}")}),
                Err(error) => json!({"ok":false,"error":error.to_string(),
                    "kind":format!("{:?}",error.kind()),"id":error.transaction_id()}),
            },
            #[cfg(feature = "test-hooks")]
            "participant" => {
                let id = serde_json::from_value(request["id"].clone()).unwrap();
                match observed.runtime.test_transaction_entry(id) {
                    Ok(Some(entry)) => {
                        let participant = entry.participant.unwrap();
                        json!({"ok":true, "id":entry.transaction.id,
                            "prepared":participant.rows.is_some(),
                            "outcome":participant.outcome.map(|o|format!("{o:?}"))})
                    }
                    Ok(None) => json!({"ok":false,"kind":"Missing"}),
                    Err(error) => {
                        json!({"ok":false,"kind":format!("{:?}",error.kind()),"error":error.to_string()})
                    }
                }
            }
            #[cfg(feature = "test-hooks")]
            "route" => {
                let key: Vec<u8> = serde_json::from_value(request["key"].clone()).unwrap();
                let runtime = mako_sharding::runtime::runtime();
                let route = runtime.route(1, &key).unwrap();
                let captured = runtime
                    .node(1)
                    .unwrap()
                    .admission_view()
                    .unwrap()
                    .route(1, &key)
                    .unwrap();
                json!({"ok":true,"owner":route.grant.owner,
                    "ownership":route.grant.ownership_version,"snapshot":route.snapshot_version,
                    "admitted_owner":captured.grant.owner,"admitted_ownership":captured.grant.ownership_version,
                    "admitted_snapshot":captured.snapshot_version})
            }
            #[cfg(feature = "test-hooks")]
            "commit_after_owner" => {
                assert!(pending_commit.is_none());
                // The crash history selects rollback policy so this observer
                // sees the actual writer. WAL connection-bound sessions can
                // begin through their lease without calling Backend::begin.
                let id = *observed.ids.lock().unwrap().last().unwrap();
                let owner = u32::try_from(request["owner"].as_u64().unwrap()).unwrap();
                let pause = mako_runtime::client::completion_pause::arm(id, owner).unwrap();
                let connection = conn.take().unwrap();
                let worker = std::thread::spawn(move || connection.execute("COMMIT"));
                pause.wait(Duration::from_secs(10)).unwrap();
                let entry = observed
                    .runtime
                    .test_transaction_entry(id)
                    .unwrap()
                    .unwrap();
                let participant = entry.participant.as_ref().unwrap();
                let reply = json!({"ok":true,"id":id,
                    "decision":entry.decision.map(|o|format!("{o:?}")),
                    "members":entry.transaction.members.iter().map(|m|m.owner).collect::<Vec<_>>(),
                    "prepared":participant.rows.is_some(),
                    "participant_outcome":participant.outcome.map(|o|format!("{o:?}"))});
                pending_commit = Some((pause, worker));
                reply
            }
            other => panic!("unknown distributed command {other}"),
        };
        println!("REPLY {reply}");
        std::io::stdout().flush().unwrap();
    }

    #[cfg(feature = "test-hooks")]
    if let Some((pause, worker)) = pending_commit {
        pause.resume();
        worker.join().unwrap().unwrap();
    }
}

pub struct Process {
    child: Child,
    stopped: bool,
    input: Option<ChildStdin>,
    output: mpsc::Receiver<Value>,
    commands: std::fs::File,
}
impl Process {
    fn spawn(root: &Path, name: &str, role: &str, config: Value, pause: Option<&str>) -> Self {
        let file = root.join(format!("{name}.json"));
        std::fs::write(&file, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        if let Some(point) = pause {
            command
                .env("MAKO_TEST_SKIP_PRECOPY", "1")
                .env("MAKO_TEST_MIGRATION_PAUSE", point)
                .env("MAKO_TEST_MIGRATION_MARKER", root.join("migration-pause"));
        }
        let mut child = command
            .args(["distributed_sql_child", "--exact", "--nocapture"])
            .env("MAKO_SQL_DISTRIBUTED_CONFIG", file)
            .env("MAKO_SQL_DISTRIBUTED_ROLE", role)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(root.join(format!("{name}.stderr"))).unwrap())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let mut log = std::fs::File::create(root.join(format!("{name}.stdout"))).unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                writeln!(log, "{line}").unwrap();
                if let Some(value) = line.strip_prefix("REPLY ") {
                    if send.send(serde_json::from_str(value).unwrap()).is_err() {
                        break;
                    }
                }
            }
        });
        Self {
            child,
            stopped: false,
            input,
            output: receive,
            commands: std::fs::File::create(root.join(format!("{name}.commands"))).unwrap(),
        }
    }
    fn ready(&mut self) {
        assert_eq!(
            self.output.recv_timeout(TIMEOUT).unwrap(),
            json!({"ready":true})
        );
    }

    #[cfg(feature = "test-hooks")]
    pub fn crash(&mut self) {
        assert!(!self.stopped);
        self.child.kill().unwrap();
        assert!(!self.child.wait().unwrap().success());
        self.stopped = true;
        self.input.take();
    }
    pub fn call(&mut self, request: Value) -> Value {
        writeln!(self.commands, "REQUEST {request}").unwrap();
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let reply = self.output.recv_timeout(TIMEOUT).unwrap();
        writeln!(self.commands, "REPLY {reply}").unwrap();
        reply
    }
    pub fn ok(&mut self, request: Value) -> Value {
        let reply = self.call(request);
        assert_eq!(reply["ok"], true, "{reply}");
        reply
    }
    #[cfg(feature = "test-hooks")]
    pub fn resolve(&mut self, id: mako_kv::TransactionId, expected: mako_kv::Outcome) {
        let end = Instant::now() + TIMEOUT;
        loop {
            let reply = self.call(json!({"command":"resolve","id":id}));
            if reply["ok"] == true {
                assert_eq!(reply["outcome"], format!("{expected:?}"), "{reply}");
                return;
            }
            if !reply["id"].is_null() {
                assert_eq!(reply["id"], json!(id), "{reply}");
            }
            assert!(
                matches!(
                    reply["kind"].as_str(),
                    Some("Busy" | "TryAgain" | "UnknownCommit")
                ),
                "{reply}"
            );
            assert!(
                Instant::now() < end,
                "original outcome resolution deadline: {reply}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.input.take();
        if self.stopped {
            return;
        }
        if !std::thread::panicking() {
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end {
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert!(status.success(), "distributed child exit: {status}");
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking()
            || std::env::var_os("MAKO_SQL_KEEP_DISTRIBUTED_FIXTURES").is_some()
        {
            eprintln!("preserving distributed SQL fixture {}", self.0.display());
        } else {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

pub struct Cluster {
    pub backend: Arc<RuntimeBackend>,
    pub peer: Process,
    index_learners: Vec<Value>,
    _manager: Process,
    manager: manager::Connection,
    _directory: Directory,
    _port_guards: Vec<UdpSocket>,
    sequence: u64,
    #[cfg(feature = "test-hooks")]
    peer_generation: u32,
}
impl Cluster {
    pub fn new() -> Self {
        Self::with_migration_pause(None)
    }

    #[cfg(feature = "test-hooks")]
    pub fn wait_for_migration_pause(&self, point: &str) {
        let marker = self._directory.0.join("migration-pause");
        wait(|| std::fs::read_to_string(&marker).is_ok_and(|value| value == point));
    }

    pub fn with_migration_pause(pause: Option<&str>) -> Self {
        Self::start(pause, false)
    }

    pub fn replicated() -> Self {
        Self::start(None, true)
    }

    fn start(pause: Option<&str>, replicated: bool) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mako-sql-distributed-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        // Another distributed fixture must not claim the same endpoints
        // between the TCP probe and startup, or while a peer is down. Hold
        // a separate UDP bind for each port through the entire history.
        // Exclude ephemeral ports so outbound TCP cannot reuse them either.
        let ephemeral: Vec<u16> = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .expect("read Linux ephemeral port range")
            .split_whitespace()
            .map(|value| value.parse().expect("ephemeral port number"))
            .collect();
        assert!(ephemeral.len() == 2 && ephemeral[0] <= ephemeral[1]);
        // Two transaction endpoints and the manager, plus both bootstrap
        // Raft endpoints and transaction/Raft endpoints for up to three learners.
        let ports = if replicated { 11 } else { 3 };
        let (guards, sockets): (Vec<_>, Vec<_>) = (10240..=65535)
            .filter(|port| !(ephemeral[0]..=ephemeral[1]).contains(port))
            .filter_map(|p| {
                let guard = UdpSocket::bind(("127.0.0.1", p)).ok()?;
                let socket = TcpListener::bind(("127.0.0.1", p)).ok()?;
                Some((guard, socket))
            })
            .take(ports)
            .unzip();
        assert_eq!(sockets.len(), ports, "free non-ephemeral distributed ports");
        let addresses: Vec<_> = sockets
            .iter()
            .map(|s| s.local_addr().unwrap().to_string())
            .collect();
        let peers: BTreeMap<_, _> = (0..2).map(|i| (i, addresses[i as usize].clone())).collect();
        let manager = manager::Connection {
            cluster: format!("sql-{stamp}"),
            endpoints: vec![addresses[2].clone()],
        };
        let tables = json!([{"id":1,"name":"sql","kind":"governed","warehouse":false,"initial_owner":0,"access":"sql"}]);
        let groups: BTreeMap<_, _> = peers
            .iter()
            .filter(|_| replicated)
            .map(|(&owner, endpoint)| (owner, json!({"group":87010+owner,"endpoints":[endpoint]})))
            .collect();
        let manager_config = json!({"cluster":manager.cluster,"listen":addresses[2],"directory":root.join("manager"),"create":true,
            "manifest":{"workers":4,"nodes":2,"tables":tables,"warehouses_per_shard":0,"peers":peers,"replica_groups":groups,"durable_shards":true}});
        drop(sockets);
        let mut manager_process = Process::spawn(&root, "manager", "manager", manager_config, None);
        manager_process.ready();
        let masstree = match std::env::var("MAKO_KV_HISTORY_ENGINE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
            Ok("masstree") => true,
            other => panic!("invalid SQL engine: {other:?}"),
        };
        let config = |owner: u32| {
            let mut config = json!({"owner":owner,"nodes":2,"listen":peers[&owner],"workers":4,"gateway_workers":1,"queue_capacity":64,
                "tables":tables,"engine":{"kind":"rocksdb","directory":root.join(format!("node-{owner}/data")),"masstree":masstree},
                "manager":manager,"peers":peers,"migration":true});
            if replicated {
                let raft = &addresses[3 + owner as usize];
                config["replica_groups"] = json!(groups);
                config["replication"] = json!({"group":groups[&owner]["group"],"id":1,"listen":raft,
                    "peers":[{"id":1,"address":raft}],"directory":root.join(format!("node-{owner}/log")),
                    "create":true,"sync_writes":true});
            } else {
                config["persistence"] = json!({"directory":root.join(format!("node-{owner}")),"create":true,"sync_writes":true});
            }
            config
        };
        let mut index_learners = Vec::new();
        if replicated {
            for id in (2..=4).rev() {
                let mut learner = config(1);
                let dir = root.join(format!("index-replica-{id}"));
                learner["listen"] = json!(addresses[2 * id + 1]);
                learner["engine"]["directory"] = json!(dir.join("data"));
                let replica = &mut learner["replication"];
                replica["listen"] = json!(addresses[2 * id + 2]);
                replica["id"] = json!(id);
                replica["directory"] = json!(dir.join("log"));
                index_learners.push(learner);
            }
        }
        let mut peer = Process::spawn(&root, "node-1", "node", config(1), pause);
        let node: node::Config = serde_json::from_value(config(0)).unwrap();
        let backend = Arc::new(RuntimeBackend::open_config(node).unwrap());
        backend.wait_ready(TIMEOUT).unwrap();
        peer.ready();
        Self {
            backend,
            peer,
            index_learners,
            _manager: manager_process,
            manager,
            _directory: Directory(root),
            _port_guards: guards,
            sequence: 0,
            #[cfg(feature = "test-hooks")]
            peer_generation: 0,
        }
    }

    #[cfg(feature = "test-hooks")]
    pub fn restart_peer(&mut self) {
        assert!(self.peer.stopped);
        self.peer_generation += 1;
        let mut config: Value =
            serde_json::from_slice(&std::fs::read(self._directory.0.join("node-1.json")).unwrap())
                .unwrap();
        config["persistence"]["create"] = json!(false);
        let mut peer = Process::spawn(
            &self._directory.0,
            &format!("node-1-restart-{}", self.peer_generation),
            "node",
            config,
            None,
        );
        peer.ready();
        self.peer = peer;
    }
    #[cfg(feature = "test-hooks")]
    pub fn observed_database(&self) -> (Database, impl Fn() -> mako_kv::TransactionId) {
        let (db, captures) = self.observed_history();
        (db, move || *captures().last().unwrap())
    }
    #[cfg(feature = "test-hooks")]
    pub fn observed_history(&self) -> (Database, impl Fn() -> Vec<mako_kv::TransactionId>) {
        let (backend, captures) = self.observed_backend();
        (Database::new(backend, 1, NAMESPACE), captures)
    }
    #[cfg(feature = "test-hooks")]
    pub fn observed_backend(&self) -> (Arc<dyn Backend>, impl Fn() -> Vec<mako_kv::TransactionId>) {
        let observed = Arc::new(Observed {
            runtime: self.backend.clone(),
            ids: std::sync::Mutex::new(Vec::new()),
        });
        (observed.clone(), move || {
            observed.ids.lock().unwrap().clone()
        })
    }

    pub fn promote_index_replica(&mut self) -> Process {
        self.promote_index_with(|_| ()).0
    }

    // The manager can durably accept the intent before the learner starts.
    // Keep the same request, including its version, across any leader change.
    pub fn promote_index_with<T>(
        &mut self,
        pending: impl FnOnce(&mut Process) -> T,
    ) -> (Process, T) {
        use mako_runtime::{
            manager::registry::{Action, Change, Receipt},
            replication::{ReplicaChange, Report},
        };
        let config = self.index_learners.pop().unwrap();
        let id = u16::try_from(config["replication"]["id"].as_u64().unwrap()).unwrap();
        let sequence = 2 * u64::from(id - 1);
        let submit = |sequence, action| {
            let before = self.manager.replication(1).unwrap();
            let request = Change {
                client: 87004,
                sequence,
                expected_version: self.manager.registry().unwrap().version,
                action: Action::Replica {
                    id: 1,
                    expected_index: before.index,
                    change: action,
                },
            };
            let accepted = self.manager.change(&request).unwrap();
            assert!(!accepted.complete);
            assert_eq!(accepted.request, request);
            (before, accepted)
        };
        let finish = |(before, accepted): (Report, Receipt)| {
            let request = &accepted.request;
            let sequence = request.sequence;
            wait(|| self.manager.change(request).unwrap().complete);
            let finished = self.manager.change(request).unwrap();
            assert_eq!(&finished.request, request);
            assert!(finished.complete);
            let after = self.manager.replication(1).unwrap();
            assert_eq!(after.group, before.group);
            assert!(after.index > before.index);
            std::fs::write(
                self._directory.0.join(format!("membership-{sequence}.json")),
                serde_json::to_vec_pretty(
                    &json!({"before":before,"request":request,"accepted":accepted,"finished":finished,"after":after}),
                ).unwrap(),
            ).unwrap();
            after
        };
        let table_group = self.manager.replication(0).unwrap();
        let added = finish(submit(
            sequence - 1,
            ReplicaChange::AddLearner {
                id,
                raft: config["replication"]["listen"].as_str().unwrap().into(),
                endpoint: config["listen"].as_str().unwrap().into(),
            },
        ));
        assert_ne!(added.group, table_group.group);
        assert_eq!(added.voters.len(), usize::from(id - 1));
        assert_eq!(added.learners.len(), 1);
        assert_eq!(added.learners[0].id, id);
        let intent = submit(sequence, ReplicaChange::Promote(id));
        let result = pending(&mut self.peer);
        let still_pending = self.manager.change(&intent.1.request).unwrap();
        assert_eq!(still_pending, intent.1);
        assert_eq!(self.manager.replication(1).unwrap(), added);
        let mut learner = Process::spawn(
            &self._directory.0,
            &format!("index-replica-{id}"),
            "follower",
            config,
            None,
        );
        learner.ready();
        let promoted = finish(intent);
        assert!(promoted.learners.is_empty());
        assert_eq!(promoted.voters.len(), usize::from(id));
        assert!(promoted.voters.contains(&added.learners[0]));
        assert!(added.voters.iter().all(|v| promoted.voters.contains(v)));
        assert_eq!(self.manager.replication(0).unwrap(), table_group);
        (learner, result)
    }

    pub fn verify_index_replica(&mut self, voter: &mut Process) {
        let leader = self.peer.ok(json!({"command":"replica_status"}));
        assert_eq!(leader["leader"], 1);
        assert_eq!(leader["voters"], json!([1, 2]));
        let target = leader["commit"].as_u64().unwrap();
        assert!(target > leader["membership"].as_u64().unwrap());
        wait(|| {
            let status = voter.ok(json!({"command":"replica_status"}));
            if status["applied"].as_u64().unwrap() < target {
                return false;
            }
            assert_eq!(status["voters"], leader["voters"]);
            assert_eq!(status["membership"], leader["membership"]);
            assert_eq!(status["leader"], 1);
            true
        });
    }

    pub fn database(&self) -> Database {
        Database::new(self.backend.clone(), 1, NAMESPACE)
    }
    fn admin(&self, operation: u32, payload: Vec<u8>) -> (u64, u32) {
        control::decode_outcome(
            &self
                .manager
                .call(&Network::default(), operation, &payload)
                .unwrap(),
        )
        .unwrap()
    }
    pub fn begin_move(&mut self, lo: Vec<u8>, hi: Vec<u8>, source: u32, destination: u32) -> TxnId {
        self.sequence += 1;
        let nonce = TxnId {
            client: 991,
            sequence: self.sequence,
        };
        let begin = control::Begin {
            nonce,
            table_name: b"sql".to_vec(),
            lo,
            hi: Some(hi),
            source,
            destination,
        };
        let (_, outcome) = self.admin(control::ADMIN_BEGIN, control::encode_begin(&begin).unwrap());
        assert_eq!(outcome, 0);
        nonce
    }
    pub fn outcome(&self, nonce: TxnId) -> u32 {
        self.admin(control::ADMIN_POLL, control::encode_nonce(nonce).unwrap())
            .1
    }
    pub fn finish_move(&self, nonce: TxnId) {
        wait(|| {
            let outcome = self.outcome(nonce);
            assert!(outcome <= 1, "migration aborted");
            outcome == 1
        });
    }
    pub fn move_range(&mut self, lo: Vec<u8>, hi: Vec<u8>, source: u32, destination: u32) {
        let nonce = self.begin_move(lo, hi, source, destination);
        self.finish_move(nonce);
    }
    pub fn keys(&self, lo: Vec<u8>, hi: Vec<u8>) -> Vec<Vec<u8>> {
        let prefix = mako_sql_storage::Database::new(NAMESPACE).scope_prefix();
        let mut tx = self
            .backend
            .begin_sql_scoped(SqlScope::new(1, prefix).unwrap())
            .unwrap();
        tx.capture_read_view().unwrap();
        let rows = tx
            .scan(1, Bound::Included(lo), Bound::Excluded(hi), false, 4096)
            .unwrap();
        assert!(rows.len() < 4096, "fixture exceeds key observation limit");
        tx.commit().unwrap();
        rows.into_iter().map(|r| r.key).collect()
    }
}

pub fn tree_prefix(tree: u64) -> Vec<u8> {
    let mut prefix = mako_sql_storage::Database::new(NAMESPACE).scope_prefix();
    prefix.push(2);
    prefix.extend(tree.to_be_bytes());
    prefix
}
pub fn owner(key: &[u8]) -> u32 {
    mako_sharding::runtime::runtime()
        .route(1, key)
        .unwrap()
        .grant
        .owner
}
pub fn root(conn: &Connection, name: &str) -> u64 {
    query(
        conn,
        &format!("SELECT rootpage FROM sqlite_schema WHERE name='{name}'"),
    )[0][0]
        .as_u64()
        .unwrap()
}
pub fn frozen(key: &[u8], source: u32) -> bool {
    let runtime = mako_sharding::runtime::runtime();
    let grant = runtime.route(1, key).unwrap();
    runtime
        .node(source)
        .unwrap()
        .admission_view()
        .unwrap()
        .point(1, key, grant)
        == mako_sharding::types::Status::Retry
}
