//! SQL applications using shared KV replicas and Mako-owned recovery.
use mako_kv::{runtime::RuntimeBackend, Backend, ReplicaPeer, TransactionId};
use mako_sql::{Connection, Database};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use turso_core::{LimboError, StepResult};

const TIMEOUT: Duration = Duration::from_secs(60);

struct Observed {
    runtime: Arc<RuntimeBackend>,
    captures: Mutex<Vec<TransactionId>>,
}
impl Observed {
    fn capture(
        &self,
        result: mako_kv::Result<Box<dyn mako_kv::Session>>,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        result.inspect(|session| {
            self.captures.lock().unwrap().push(session.id());
        })
    }
}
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
    fn begin_sql_scoped(
        &self,
        scope: mako_kv::SqlScope,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.capture(self.runtime.begin_sql_scoped(scope))
    }
    fn read_sql_metadata(
        &self,
        scope: mako_kv::SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.runtime
            .read_sql_metadata(scope, key)
            .inspect(|read| self.captures.lock().unwrap().push(read.transaction))
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<mako_kv::Outcome> {
        self.runtime.resolve(id)
    }
}

fn values(row: &turso_core::connection::Row) -> Vec<Value> {
    row.get_values()
        .map(|value| match value {
            turso_core::Value::Null => Value::Null,
            turso_core::Value::Numeric(turso_core::Numeric::Integer(v)) => json!(v),
            turso_core::Value::Numeric(turso_core::Numeric::Float(v)) => json!(f64::from(*v)),
            turso_core::Value::Text(v) => {
                json!(v.as_str().expect("JSON fixture projection requires UTF-8"))
            }
            turso_core::Value::Blob(v) => json!(v.as_slice()),
            turso_core::Value::ZeroBlob(length) => {
                let mut materialized = turso_core::Value::ZeroBlob(*length);
                materialized
                    .materialize_zero_blob()
                    .expect("test BLOB allocation");
                json!(materialized.as_blob().as_slice())
            }
        })
        .collect()
}

fn sql_reply(conn: &Connection, result: Result<Vec<Vec<Value>>, LimboError>) -> Value {
    let storage = conn.last_storage_error();
    match result {
        Ok(rows) => {
            json!({"ok":true,"rows":rows,"auto":conn.get_auto_commit(),"state":format!("{:?}",conn.get_tx_state())})
        }
        Err(error) => {
            json!({"ok":false,"error":error.to_string(),"code":error.sqlite_extended_result_code(),
            "storage":storage.as_ref().map(|e|format!("{:?}",e.kind())),
            "id":storage.and_then(|e|e.transaction_id()),"auto":conn.get_auto_commit()})
        }
    }
}

#[test]
fn replicated_sql_child() {
    let Ok(root) = std::env::var("MAKO_SQL_REPLICA_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let id: u16 = std::env::var("MAKO_SQL_REPLICA_ID")
        .unwrap()
        .parse()
        .unwrap();
    let ports: Vec<u16> =
        serde_json::from_str(&std::env::var("MAKO_SQL_REPLICA_PORTS").unwrap()).unwrap();
    let create = std::env::var("MAKO_SQL_REPLICA_CREATE").unwrap() == "true";
    if create {
        std::fs::create_dir_all(&root).unwrap();
    } else {
        assert!(root.is_dir());
    }
    let masstree = match std::env::var("MAKO_KV_HISTORY_ENGINE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
        Ok("masstree") => true,
        other => panic!("invalid engine: {other:?}"),
    };
    let peers: Vec<_> = (0..ports.len() / 2)
        .map(|i| ReplicaPeer {
            id: i as u16 + 1,
            raft_address: format!("127.0.0.1:{}", ports[i * 2]),
            transaction_address: format!("127.0.0.1:{}", ports[i * 2 + 1]),
        })
        .collect();
    let local = &peers[usize::from(id - 1)];
    let config = serde_json::from_value(json!({
        "owner":0,"nodes":1,"listen":local.transaction_address,"workers":4,
        "tables":[{"id":1,"name":"sql","kind":"governed","warehouse":false,"initial_owner":0,"access":"sql"}],
        "engine":{"kind":"rocksdb","directory":root.join("data"),"masstree":masstree},
        "replication":{"group":87002,"id":id,"listen":local.raft_address,"directory":root.join("log"),
            "peers":peers.iter().take(3).map(|p|json!({"id":p.id,"address":p.raft_address})).collect::<Vec<_>>(),
            "create":create,"sync_writes":true},
        "replica_groups":{"0":{"group":87002,"endpoints":peers.iter().map(|p|p.transaction_address.clone()).collect::<Vec<_>>()}}
    })).unwrap();
    let backend = Arc::new(
        RuntimeBackend::open_config_checked_with_peers(config, peers, |_| Ok(())).unwrap(),
    );
    let observed = Arc::new(Observed {
        runtime: backend.clone(),
        captures: Mutex::new(Vec::new()),
    });
    let db = Database::new(observed.clone(), 1, [9; 16]);
    let mut connection: Option<Connection> = None;
    let mut opening_ids: Vec<TransactionId> = Vec::new();
    let mut held: Option<turso_core::Statement> = None;
    println!("REPLY {}", json!({"opened":true}));
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["command"].as_str().unwrap();
        if command == "stop" {
            break;
        }
        let reply = match command {
            "captures" => {
                json!({"ok":true,"ids":observed.captures.lock().unwrap().clone(),"opening_ids":opening_ids})
            }
            #[cfg(feature = "test-hooks")]
            "isolate" => {
                match backend.test_set_replica_isolated(request["active"].as_bool().unwrap()) {
                    Ok(()) => json!({"ok":true}),
                    Err(e) => json!({"ok":false,"error":e.to_string()}),
                }
            }
            "remove" | "add" | "promote" => {
                let id = u16::try_from(request["id"].as_u64().unwrap()).unwrap();
                let result = backend.change_membership(
                    request["term"].as_u64().unwrap(),
                    request["index"].as_u64().unwrap(),
                    match command {
                        "add" => mako_kv::MembershipChange::AddLearner(id),
                        "promote" => mako_kv::MembershipChange::Promote(id),
                        _ => mako_kv::MembershipChange::Remove(id),
                    },
                    Duration::from_millis(request["timeout_ms"].as_u64().unwrap_or(5000)),
                );
                let incomplete = result
                    .as_ref()
                    .is_err_and(|e| e.kind() == mako_kv::ErrorKind::Incomplete);
                let busy = result
                    .as_ref()
                    .is_err_and(|e| e.kind() == mako_kv::ErrorKind::Busy);
                json!({"ok":result.is_ok(),"busy":busy,"incomplete":incomplete,"error":result.err().map(|e|e.to_string())})
            }
            "status" | "authority" => {
                let result = if command == "status" {
                    backend.replica_status()
                } else {
                    backend
                        .check_authority(Duration::from_millis(500))
                        .and_then(|status| {
                            backend.wait_ready(Duration::from_secs(2)).map(|()| status)
                        })
                };
                match result {
                    Ok(s) => {
                        json!({"ok":true,"healthy":s.healthy,"serving":s.serving,"leader":s.leader_id,
                        "term":s.term,"commit":s.committed_index,"applied":s.applied_index,
                        "membership":s.membership_index,"voters":s.voters,"learners":s.learners,"removed":s.removed})
                    }
                    Err(e) => json!({"ok":false,"error":e.to_string()}),
                }
            }
            "initialize" => match db.initialize() {
                Ok(()) => json!({"ok":true}),
                Err(e) => {
                    json!({"ok":false,"error":e.to_string(),"id":e.storage.and_then(|e|e.transaction_id())})
                }
            },
            "connect" => {
                held.take();
                connection.take();
                observed.captures.lock().unwrap().clear();
                opening_ids.clear();
                match db.connect() {
                    Ok(conn) => {
                        opening_ids = observed.captures.lock().unwrap().clone();
                        connection = Some(conn);
                        json!({"ok":true})
                    }
                    Err(e) => json!({"ok":false,"error":e.to_string()}),
                }
            }
            "close" => {
                held.take();
                connection.take();
                json!({"ok":true})
            }
            "resolve" => match db.resolve(serde_json::from_value(request["id"].clone()).unwrap()) {
                Ok(outcome) => json!({"ok":true,"outcome":format!("{outcome:?}")}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            },
            "execute" => {
                let conn = connection.as_ref().unwrap();
                sql_reply(
                    conn,
                    conn.execute(request["sql"].as_str().unwrap())
                        .map(|()| Vec::new()),
                )
            }
            "query" | "drain" => {
                let conn = connection.as_ref().unwrap();
                let mut rows = Vec::new();
                let result = (|| {
                    let mut s = if command == "drain" {
                        held.take().expect("suspended query")
                    } else {
                        conn.prepare(request["sql"].as_str().unwrap())?
                    };
                    s.run_with_row_callback(|row| {
                        rows.push(values(row));
                        Ok(())
                    })?;
                    Ok(())
                })();
                match result {
                    Ok(()) => sql_reply(conn, Ok(rows)),
                    Err(error) => {
                        let mut reply = sql_reply(conn, Err(error));
                        reply["rows_before_error"] = json!(rows);
                        reply
                    }
                }
            }
            "hold" => {
                assert!(held.is_none());
                let conn = connection.as_ref().unwrap();
                let result = (|| {
                    let mut s = conn.prepare(request["sql"].as_str().unwrap())?;
                    assert!(matches!(s.step()?, StepResult::Row));
                    let rows = vec![values(s.row().unwrap())];
                    held = Some(s);
                    Ok(rows)
                })();
                sql_reply(conn, result)
            }
            "finish" | "finish_fault" => {
                #[cfg(feature = "test-hooks")]
                if command == "finish_fault" {
                    mako_kv::runtime::drop_next_commit_reply();
                }
                #[cfg(not(feature = "test-hooks"))]
                assert_eq!(command, "finish");
                let conn = connection.as_ref().unwrap();
                let result = held.as_mut().unwrap().step().map(|step| {
                    assert!(matches!(step, StepResult::Done));
                    Vec::new()
                });
                let reply = sql_reply(conn, result);
                held.take();
                reply
            }
            other => panic!("unknown test command: {other}"),
        };
        println!("REPLY {reply}");
        std::io::stdout().flush().unwrap();
    }
}

struct Application {
    log_path: PathBuf,
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Application {
    fn start(root: &Path, id: usize, ports: &[u16], create: bool) -> Self {
        let log_path = root.join(format!(
            "replica-{id}-{}.stderr",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "replicated_sql_child", "--nocapture"])
            .env("MAKO_SQL_REPLICA_ROOT", root.join(format!("db-{id}")))
            .env("MAKO_SQL_REPLICA_ID", id.to_string())
            .env("MAKO_SQL_REPLICA_CREATE", create.to_string())
            .env(
                "MAKO_SQL_REPLICA_PORTS",
                serde_json::to_string(ports).unwrap(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    break;
                };
                if let Some(reply) = line.strip_prefix("REPLY ") {
                    if send.send(reply.to_owned()).is_err() {
                        break;
                    }
                }
            }
        });
        let mut app = Self {
            log_path,
            child,
            input,
            output,
            reader: Some(reader),
        };
        assert_eq!(app.receive()["opened"], true, "logs: {}", root.display());
        app
    }
    fn receive(&mut self) -> Value {
        let line = self.output.recv_timeout(TIMEOUT).unwrap_or_else(|e| {
            panic!(
                "application {}: {e}; exit {:?}; stderr {}",
                self.child.id(),
                self.child.try_wait(),
                std::fs::read_to_string(&self.log_path).unwrap_or_default()
            )
        });
        serde_json::from_str(&line).unwrap()
    }
    fn request(&mut self, request: Value) -> Value {
        let mut history = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path.with_extension("commands"))
            .unwrap();
        writeln!(history, "{request}").unwrap();
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        let reply = self.receive();
        writeln!(history, "REPLY {reply}").unwrap();
        reply
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn leader(apps: &mut [Option<Application>]) -> usize {
    let end = Instant::now() + TIMEOUT;
    loop {
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request(json!({"command":"status"}));
                assert_eq!(status["healthy"], true, "{status}");
                if status["serving"] == true
                    && app.request(json!({"command":"authority"}))["ok"] == true
                {
                    return i;
                }
            }
        }
        assert!(Instant::now() < end, "leader election deadline");
        thread::sleep(Duration::from_millis(40));
    }
}

struct Replicas {
    apps: Vec<Option<Application>>,
    root: PathBuf,
    ports: Vec<u16>,
    _port_guards: Vec<UdpSocket>,
}
impl Replicas {
    fn new() -> Self {
        Self::with_directory(3)
    }
    // The initial voter set stays fixed even when the endpoint directory
    // reserves a fourth slot for a future learner.
    fn with_directory(peers: usize) -> Self {
        let root = std::env::temp_dir().join(format!(
            "mako-sql-replicated-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        // These histories kill and restart the same endpoints. While a peer
        // is down, an outgoing connection can claim an ephemeral local port.
        // Keep fixture listeners outside the kernel's actual ephemeral range.
        let ephemeral: Vec<u16> = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .expect("read Linux ephemeral port range")
            .split_whitespace()
            .map(|value| value.parse().expect("ephemeral port number"))
            .collect();
        assert!(ephemeral.len() == 2 && ephemeral[0] <= ephemeral[1]);
        // Keep the same UDP reservations as the distributed fixture while
        // TCP listeners are down during bootstrap, removal and restart.
        let (guards, sockets): (Vec<_>, Vec<_>) = (41000..64000)
            .filter(|port| !(ephemeral[0]..=ephemeral[1]).contains(port))
            .filter_map(|port| {
                let guard = UdpSocket::bind(("127.0.0.1", port)).ok()?;
                let socket = TcpListener::bind(("127.0.0.1", port)).ok()?;
                Some((guard, socket))
            })
            .take(2 * peers)
            .unzip();
        assert_eq!(sockets.len(), 2 * peers, "free non-ephemeral replica ports");
        let ports: Vec<_> = sockets
            .iter()
            .map(|s| s.local_addr().unwrap().port())
            .collect();
        std::fs::write(
            root.join("ports.json"),
            serde_json::to_vec(&json!({"ephemeral":ephemeral,"listeners":ports})).unwrap(),
        )
        .unwrap();
        drop(sockets);
        let mut fixture = Self {
            apps: vec![None, None, None],
            root,
            ports,
            _port_guards: guards,
        };
        for i in 0..3 {
            fixture.apps[i] = Some(Application::start(
                &fixture.root,
                i + 1,
                &fixture.ports,
                true,
            ));
        }
        fixture
    }
    fn seed(&mut self) -> usize {
        let first = leader(&mut self.apps);
        let app = self.apps[first].as_mut().unwrap();
        ok(app, json!({"command":"initialize"}));
        ok(app, json!({"command":"connect"}));
        execute(app,"CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT); CREATE UNIQUE INDEX unique_v ON t(v); INSERT INTO t VALUES(1,'seed');");
        first
    }
    fn replace(&mut self, first: usize) -> usize {
        drop(self.apps[first].take());
        let next = leader(&mut self.apps);
        assert_ne!(first, next);
        next
    }
    fn restart_quorum(
        &mut self,
        restart: &[usize],
        durable: u64,
        membership: u64,
        voters: &[usize],
        removed: &[usize],
    ) -> usize {
        // Restart from the unchanged bootstrap configuration. The log is the
        // authority for the membership that must be recovered.
        for app in &mut self.apps {
            drop(app.take());
        }
        for &i in restart {
            self.apps[i] = Some(Application::start(&self.root, i + 1, &self.ports, false));
        }
        let next = leader(&mut self.apps);
        for &i in restart {
            let status = wait_applied(self.apps[i].as_mut().unwrap(), durable);
            assert_eq!(status["membership"], membership);
            check_members(&status, voters, &[], removed);
        }
        next
    }
}

fn wait_applied(app: &mut Application, durable: u64) -> Value {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = ok(app, json!({"command":"status"}));
        assert_eq!(status["healthy"], true, "{status}");
        if status["applied"].as_u64().unwrap() >= durable {
            return status;
        }
        assert!(Instant::now() < deadline, "replica catch-up: {status}");
        thread::sleep(Duration::from_millis(40));
    }
}

impl Drop for Replicas {
    fn drop(&mut self) {
        self.apps.clear();
        if std::thread::panicking() || std::env::var_os("MAKO_SQL_KEEP_REPLICA_FIXTURES").is_some()
        {
            eprintln!("preserving SQL replica history at {}", self.root.display());
        } else {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
fn ok(app: &mut Application, command: Value) -> Value {
    let reply = app.request(command);
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}
fn execute(app: &mut Application, sql: &str) -> Value {
    ok(app, json!({"command":"execute","sql":sql}))
}
fn rows(app: &mut Application, sql: &str, expected: Value) {
    assert_eq!(
        ok(app, json!({"command":"query","sql":sql}))["rows"],
        expected,
        "{sql}"
    );
}

fn apply_membership(app: &mut Application, before: &Value, command: &str, id: usize) -> Value {
    let deadline = Instant::now() + TIMEOUT;
    let request = json!({"command":command,"id":id,
        "term":before["term"],"index":before["membership"]});
    let mut reply = app.request(request.clone());
    loop {
        let status = ok(app, json!({"command":"status"}));
        assert_eq!(status["term"], before["term"], "{status}");
        let index = status["membership"].as_u64().unwrap();
        if index > before["membership"].as_u64().unwrap()
            && status["applied"].as_u64().unwrap() >= index
        {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "membership change {reply}: {status}"
        );
        thread::sleep(Duration::from_millis(40));
        // The leader may still be waiting for the learner to acknowledge
        // its log in this term. Retry only a refused promotion, with the
        // original fence. Never resubmit an uncertain proposal.
        if command == "promote"
            && reply["busy"] == true
            && status["membership"] == before["membership"]
        {
            reply = app.request(request.clone());
        }
    }
}

fn check_members(status: &Value, voters: &[usize], learners: &[usize], removed: &[usize]) {
    let mut actual = status["voters"].as_array().unwrap().clone();
    actual.sort_by_key(|v| v.as_u64().unwrap());
    assert_eq!(Value::Array(actual), json!(voters), "{status}");
    assert_eq!(status["learners"], json!(learners), "{status}");
    assert_eq!(status["removed"], json!(removed), "{status}");
}

enum MembershipScenario {
    RemoveFollower,
    PromoteLearner,
}

fn membership_during_sql(change: MembershipScenario, commit: bool) {
    let mut f = match change {
        MembershipScenario::RemoveFollower => Replicas::new(),
        MembershipScenario::PromoteLearner => Replicas::with_directory(4),
    };
    let first = f.seed();
    let app = f.apps[first].as_mut().unwrap();
    let before = ok(app, json!({"command":"authority"}));
    check_members(&before, &[1, 2, 3], &[], &[]);
    execute(
        app,
        "BEGIN; INSERT INTO t VALUES(2,'active'); CREATE TABLE marker(n); INSERT INTO marker VALUES(7)",
    );
    let scan = "SELECT id,v FROM t INDEXED BY unique_v ORDER BY v";
    let prefix = ok(app, json!({"command":"hold","sql":scan}));
    assert_eq!(prefix["rows"], json!([[2, "active"]]));
    assert_eq!(prefix["auto"], false);

    let (after, voters, removed, restart) = match change {
        MembershipScenario::RemoveFollower => {
            let retired = (first + 1) % 3;
            let peer = (first + 2) % 3;
            let voters = vec![first.min(peer) + 1, first.max(peer) + 1];
            let after = apply_membership(app, &before, "remove", retired + 1);
            check_members(&after, &voters, &[], &[retired + 1]);
            drop(f.apps[retired].take());
            (after, voters, vec![retired + 1], vec![first, peer])
        }
        MembershipScenario::PromoteLearner => {
            let learner = Application::start(&f.root, 4, &f.ports, true);
            let added = apply_membership(app, &before, "add", 4);
            check_members(&added, &[1, 2, 3], &[4], &[]);
            let after = apply_membership(app, &added, "promote", 4);
            check_members(&after, &[1, 2, 3, 4], &[], &[]);
            f.apps.push(Some(learner));
            // Leave the original leader offline after restart. Both other
            // original voters and the promoted replica are needed for quorum.
            let restart = (0..4).filter(|&i| i != first).collect();
            (after, vec![1, 2, 3, 4], vec![], restart)
        }
    };
    let membership = after["membership"].as_u64().unwrap();
    let app = f.apps[first].as_mut().unwrap();
    let suffix = ok(app, json!({"command":"drain"}));
    assert_eq!(suffix["rows"], json!([[1, "seed"]]));
    assert_eq!(suffix["auto"], false);
    let result = execute(app, if commit { "COMMIT" } else { "ROLLBACK" });
    assert_eq!(result["auto"], true);
    let durable = ok(app, json!({"command":"authority"}))["commit"]
        .as_u64()
        .unwrap();
    assert!(durable >= membership);

    let next = f.restart_quorum(&restart, durable, membership, &voters, &removed);
    let app = f.apps[next].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    if commit {
        rows(app, scan, json!([[2, "active"], [1, "seed"]]));
        rows(app, "SELECT n FROM marker", json!([[7]]));
    } else {
        rows(app, scan, json!([[1, "seed"]]));
        rows(
            app,
            "SELECT count(*) FROM sqlite_schema WHERE name='marker'",
            json!([[0]]),
        );
    }
    rows(app, "PRAGMA integrity_check", json!([["ok"]]));
    execute(app, "INSERT INTO t VALUES(3,'later')");
    rows(
        app,
        "SELECT id FROM t INDEXED BY unique_v WHERE v='later'",
        json!([[3]]),
    );
}

#[test]
fn sql_membership_change_during_scan_survives_commit_and_restart() {
    membership_during_sql(MembershipScenario::RemoveFollower, true);
}

#[test]
fn sql_membership_change_during_scan_survives_rollback_and_restart() {
    membership_during_sql(MembershipScenario::RemoveFollower, false);
}

#[test]
fn sql_learner_promotion_during_scan_survives_commit_and_restart() {
    membership_during_sql(MembershipScenario::PromoteLearner, true);
}

#[test]
fn sql_learner_promotion_during_scan_survives_rollback_and_restart() {
    membership_during_sql(MembershipScenario::PromoteLearner, false);
}

#[test]
fn sql_acknowledged_rows_indexes_and_catalog_survive_leader_replacement() {
    let mut f = Replicas::new();
    let first = f.seed();
    let app = f.apps[first].as_mut().unwrap();
    execute(app,"BEGIN; INSERT INTO t VALUES(2,'committed'); CREATE TABLE marker(v); INSERT INTO marker VALUES(7); PRAGMA schema_version=0; COMMIT;");
    let next = f.replace(first);
    let app = f.apps[next].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    rows(
        app,
        "SELECT id,v FROM t ORDER BY id",
        json!([[1, "seed"], [2, "committed"]]),
    );
    rows(
        app,
        "SELECT id FROM t INDEXED BY unique_v WHERE v='committed'",
        json!([[2]]),
    );
    rows(app, "SELECT v FROM marker", json!([[7]]));
    rows(app, "PRAGMA schema_version", json!([[0]]));
    rows(app, "PRAGMA integrity_check", json!([["ok"]]));
    let committed = ok(app, json!({"command":"status"}))["commit"]
        .as_u64()
        .unwrap();
    f.apps[first] = Some(Application::start(&f.root, first + 1, &f.ports, false));
    wait_applied(f.apps[first].as_mut().unwrap(), committed);
}

#[test]
fn sql_private_header_rows_and_schema_disappear_after_leader_death() {
    let mut f = Replicas::new();
    let first = f.seed();
    let app = f.apps[first].as_mut().unwrap();
    execute(app, "PRAGMA schema_version=17");
    let transition = ok(
        app,
        json!({"command":"hold","sql":"PRAGMA journal_mode=DELETE"}),
    );
    assert_eq!(transition["rows"], json!([["delete"]]));
    execute(
        app,
        "INSERT INTO t VALUES(2,'private'); CREATE TABLE private_schema(v); PRAGMA schema_version=91;",
    );
    let next = f.replace(first);
    let app = f.apps[next].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    rows(app, "PRAGMA journal_mode", json!([["wal"]]));
    rows(app, "PRAGMA schema_version", json!([[17]]));
    rows(
        app,
        "SELECT id,v FROM t INDEXED BY unique_v ORDER BY id",
        json!([[1, "seed"]]),
    );
    rows(
        app,
        "SELECT count(*) FROM sqlite_schema WHERE name='private_schema'",
        json!([[0]]),
    );
    execute(
        app,
        "BEGIN EXCLUSIVE; INSERT INTO t VALUES(2,'after'); COMMIT;",
    );
    rows(
        app,
        "SELECT id FROM t INDEXED BY unique_v WHERE v='after'",
        json!([[2]]),
    );
    rows(app, "PRAGMA journal_mode=DELETE", json!([["delete"]]));
    rows(app, "PRAGMA integrity_check", json!([["ok"]]));
}

#[cfg(feature = "test-hooks")]
fn stage_joined_write(app: &mut Application) {
    ok(
        app,
        json!({"command":"hold","sql":"PRAGMA journal_mode=DELETE"}),
    );
    execute(
        app,
        "INSERT INTO t VALUES(2,'once'); CREATE TABLE marker(v); INSERT INTO marker VALUES(7); PRAGMA schema_version=-1;",
    );
}

#[cfg(feature = "test-hooks")]
fn lose_commit_reply(app: &mut Application) -> Value {
    let unknown = app.request(json!({"command":"finish_fault"}));
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert_eq!(unknown["storage"], "UnknownCommit", "{unknown}");
    let original = unknown["id"].clone();
    assert!(!original.is_null());
    let refused =
        app.request(json!({"command":"execute","sql":"INSERT INTO t VALUES(3,'replayed')"}));
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["id"], original, "{refused}");
    original
}

#[cfg(feature = "test-hooks")]
fn verify_joined_commit(app: &mut Application, original: &Value) {
    for _ in 0..2 {
        assert_eq!(
            ok(app, json!({"command":"resolve","id":original}))["outcome"],
            "Commit"
        );
    }
    ok(app, json!({"command":"connect"}));
    rows(app, "PRAGMA journal_mode", json!([["delete"]]));
    rows(app, "PRAGMA integrity_check", json!([["ok"]]));
    rows(
        app,
        "SELECT id,v FROM t ORDER BY id",
        json!([[1, "seed"], [2, "once"]]),
    );
    rows(
        app,
        "SELECT id FROM t INDEXED BY unique_v WHERE v='once'",
        json!([[2]]),
    );
    rows(app, "SELECT v FROM marker", json!([[7]]));
    rows(app, "PRAGMA schema_version", json!([[-1]]));
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_lost_commit_resolves_original_header_rows_and_schema_after_failover() {
    let mut f = Replicas::new();
    let first = f.seed();
    let app = f.apps[first].as_mut().unwrap();
    stage_joined_write(app);
    let original = lose_commit_reply(app);
    let next = f.replace(first);
    let app = f.apps[next].as_mut().unwrap();
    verify_joined_commit(app, &original);
    execute(
        app,
        "BEGIN EXCLUSIVE; INSERT INTO t VALUES(3,'fresh'); COMMIT;",
    );
    assert_eq!(
        ok(app, json!({"command":"resolve","id":original}))["outcome"],
        "Commit"
    );
}

#[cfg(feature = "test-hooks")]
fn failover_during_promotion(lose_reply: bool) {
    let mut f = Replicas::with_directory(4);
    let first = f.seed();
    let app = f.apps[first].as_mut().unwrap();
    execute(app, "PRAGMA schema_version=17");
    stage_joined_write(app);
    let before = ok(app, json!({"command":"authority"}));
    let learner = Application::start(&f.root, 4, &f.ports, true);
    let added = apply_membership(app, &before, "add", 4);
    check_members(&added, &[1, 2, 3], &[4], &[]);
    let original = lose_reply.then(|| lose_commit_reply(app));
    let durable = ok(app, json!({"command":"authority"}))["commit"]
        .as_u64()
        .unwrap();
    f.apps.push(Some(learner));
    let survivors: Vec<_> = (0..4).filter(|&i| i != first).collect();
    for &i in &survivors {
        let status = wait_applied(f.apps[i].as_mut().unwrap(), durable);
        assert_eq!(status["membership"], added["membership"]);
        check_members(&status, &[1, 2, 3], &[4], &[]);
    }

    // Keep the leader and learner connected. The learner cannot supply
    // the vote required to commit its own promotion.
    for &i in &survivors[..2] {
        ok(
            f.apps[i].as_mut().unwrap(),
            json!({"command":"isolate","active":true}),
        );
    }
    let app = f.apps[first].as_mut().unwrap();
    let promote = json!({"command":"promote","id":4,"term":added["term"],
        "index":added["membership"],"timeout_ms":150});
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let reply = app.request(promote.clone());
        if reply["incomplete"] == true {
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(
                reply["error"]
                    .as_str()
                    .unwrap()
                    .contains("membership outcome uncertain"),
                "{reply}"
            );
            break;
        }
        // Only a definite refusal before admission permits another attempt.
        assert!(
            reply["busy"] == true
                && reply["error"]
                    .as_str()
                    .unwrap()
                    .contains("LearnerNotCaughtUp"),
            "{reply}"
        );
        assert!(Instant::now() < deadline, "learner catch-up: {reply}");
        thread::sleep(Duration::from_millis(40));
    }
    let pending = ok(app, json!({"command":"status"}));
    assert_eq!(pending["membership"], added["membership"]);
    check_members(&pending, &[1, 2, 3], &[4], &[]);
    drop(f.apps[first].take());
    for &i in &survivors[..2] {
        ok(
            f.apps[i].as_mut().unwrap(),
            json!({"command":"isolate","active":false}),
        );
    }
    let next = leader(&mut f.apps);
    assert_ne!(next, 3, "learner elected before promotion");
    let app = f.apps[next].as_mut().unwrap();
    let current = ok(app, json!({"command":"authority"}));
    assert!(current["term"].as_u64().unwrap() > added["term"].as_u64().unwrap());
    assert_eq!(current["membership"], added["membership"]);
    check_members(&current, &[1, 2, 3], &[4], &[]);
    let stale = app.request(promote);
    assert!(
        stale["busy"] == true && stale["error"].as_str().unwrap().contains("NotLeader"),
        "{stale}"
    );
    assert_eq!(
        ok(app, json!({"command":"status"}))["membership"],
        current["membership"]
    );

    if let Some(id) = &original {
        verify_joined_commit(app, id);
    } else {
        ok(app, json!({"command":"connect"}));
        rows(app, "PRAGMA journal_mode", json!([["wal"]]));
        rows(app, "PRAGMA schema_version", json!([[17]]));
        rows(
            app,
            "SELECT count(*) FROM sqlite_schema WHERE name='marker'",
            json!([[0]]),
        );
        rows(
            app,
            "SELECT id,v FROM t INDEXED BY unique_v ORDER BY v",
            json!([[1, "seed"]]),
        );
    }

    let promoted = apply_membership(app, &current, "promote", 4);
    check_members(&promoted, &[1, 2, 3, 4], &[], &[]);
    let membership = promoted["membership"].as_u64().unwrap();
    execute(app, "INSERT INTO t VALUES(3,'fresh')");
    let durable = ok(app, json!({"command":"authority"}))["commit"]
        .as_u64()
        .unwrap();
    assert!(durable > membership);
    let next = f.restart_quorum(&survivors, durable, membership, &[1, 2, 3, 4], &[]);
    let app = f.apps[next].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    let scan = "SELECT id,v FROM t INDEXED BY unique_v ORDER BY v";
    if let Some(id) = original {
        assert_eq!(
            ok(app, json!({"command":"resolve","id":id}))["outcome"],
            "Commit"
        );
        rows(app, scan, json!([[3, "fresh"], [2, "once"], [1, "seed"]]));
        rows(app, "SELECT v FROM marker", json!([[7]]));
        rows(app, "PRAGMA schema_version", json!([[-1]]));
        rows(app, "PRAGMA journal_mode", json!([["delete"]]));
    } else {
        rows(app, scan, json!([[3, "fresh"], [1, "seed"]]));
        execute(
            app,
            "INSERT INTO t VALUES(2,'once'); CREATE TABLE marker(v)",
        );
    }
    rows(app, "PRAGMA integrity_check", json!([["ok"]]));
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_pending_promotion_preserves_lost_commit_after_failover() {
    failover_during_promotion(true);
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_pending_promotion_discards_private_write_after_failover() {
    failover_during_promotion(false);
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_idle_wal_connection_keeps_original_fence_after_partition_and_catchup() {
    let mut f = Replicas::new();
    let first = f.seed();
    let captured = ok(
        f.apps[first].as_mut().unwrap(),
        json!({"command":"captures"}),
    );
    let before = captured["ids"].clone();
    let opening = captured["opening_ids"].as_array().unwrap();
    assert_eq!(opening.len(), 1, "connect certifies one format read");
    let ids = before.as_array().unwrap();
    assert_eq!(&ids[..opening.len()], opening.as_slice());
    // The opening metadata read completes before the lazy schema probe.
    // Only that later probe exports the connection membership being fenced.
    let original = ids[opening.len()].clone();
    assert_ne!(&original, &opening[0]);
    ok(
        f.apps[first].as_mut().unwrap(),
        json!({"command":"isolate","active":true}),
    );
    let next = leader(&mut f.apps);
    assert_ne!(first, next);
    let app = f.apps[next].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    execute(app, "INSERT INTO t VALUES(2,'new leader');");
    let target = ok(app, json!({"command":"status"}));
    let old = f.apps[first].as_mut().unwrap();
    let refused = old.request(json!({"command":"query","sql":"SELECT id FROM t"}));
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["rows_before_error"], json!([]), "{refused}");
    if refused["id"].is_null() {
        // The isolated node can still observe its old local term. Fresh
        // quorum admission refuses the read before allocating a transaction.
        assert_eq!(refused["code"], 5, "{refused}");
        assert_eq!(refused["storage"], "TryAgain", "{refused}");
        assert_eq!(refused["auto"], true, "{refused}");
    } else {
        assert_eq!(refused["id"], original, "{refused}");
    }
    assert_eq!(ok(old, json!({"command":"captures"}))["ids"], before);
    ok(old, json!({"command":"isolate","active":false}));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = ok(old, json!({"command":"status"}));
        assert_eq!(status["healthy"], true, "{status}");
        if status["term"].as_u64().unwrap() >= target["term"].as_u64().unwrap()
            && status["applied"].as_u64().unwrap() >= target["commit"].as_u64().unwrap()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "catch-up after healing: {status}"
        );
        thread::sleep(Duration::from_millis(40));
    }
    // Once the new term is observed, the old membership fails permanently.
    // Neither cached-mode queries nor data reads may replace its source.
    for sql in [
        "PRAGMA journal_mode",
        "SELECT id FROM t",
        "PRAGMA journal_mode",
    ] {
        let refused = old.request(json!({"command":"query","sql":sql}));
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["id"], original, "{refused}");
        assert_eq!(refused["rows_before_error"], json!([]), "{refused}");
    }
    assert_eq!(ok(old, json!({"command":"captures"}))["ids"], before);
    let serving = leader(&mut f.apps);
    let app = f.apps[serving].as_mut().unwrap();
    ok(app, json!({"command":"connect"}));
    rows(
        app,
        "SELECT id,v FROM t ORDER BY id",
        json!([[1, "seed"], [2, "new leader"]]),
    );
    rows(app, "PRAGMA journal_mode=DELETE", json!([["delete"]]));
}
#[cfg(feature = "test-hooks")]
#[test]
fn sql_temp_trigger_main_effects_resolve_once_after_lost_commit_and_failover() {
    for mode in ["MEMORY", "FILE"] {
        let mut f = Replicas::new();
        let first = f.seed();
        let app = f.apps[first].as_mut().unwrap();
        execute(app, &format!("PRAGMA temp_store={mode}; CREATE TEMP TABLE scratch(id INTEGER PRIMARY KEY,v TEXT); CREATE TEMP TRIGGER copy AFTER INSERT ON scratch BEGIN INSERT INTO t VALUES(NEW.id,NEW.v); END"));
        ok(
            app,
            json!({"command":"hold","sql":"PRAGMA journal_mode=DELETE"}),
        );
        execute(app,"INSERT INTO scratch VALUES(2,'once'); CREATE TABLE marker(v); INSERT INTO marker VALUES(7)");
        rows(app, "SELECT id,v FROM scratch", json!([[2, "once"]]));
        let unknown = app.request(json!({"command":"finish_fault"}));
        assert_eq!(unknown["ok"], false, "{mode}: {unknown}");
        assert_eq!(unknown["storage"], "UnknownCommit", "{mode}: {unknown}");
        let original = unknown["id"].clone();
        assert!(!original.is_null());
        let refused = app
            .request(json!({"command":"execute","sql":"INSERT INTO scratch VALUES(3,'replayed')"}));
        assert_eq!(refused["ok"], false, "{mode}: {refused}");
        assert_eq!(refused["id"], original, "{mode}: {refused}");
        let next = f.replace(first);
        let app = f.apps[next].as_mut().unwrap();
        for _ in 0..2 {
            assert_eq!(
                ok(app, json!({"command":"resolve","id":original}))["outcome"],
                "Commit"
            );
        }
        ok(app, json!({"command":"connect"}));
        rows(
            app,
            "SELECT id,v FROM t ORDER BY id",
            json!([[1, "seed"], [2, "once"]]),
        );
        rows(
            app,
            "SELECT id FROM t INDEXED BY unique_v WHERE v='once'",
            json!([[2]]),
        );
        rows(app, "SELECT v FROM marker", json!([[7]]));
        let missing = app.request(json!({"command":"query","sql":"SELECT * FROM scratch"}));
        assert_eq!(missing["ok"], false, "{mode}: {missing}");
        rows(
            app,
            "SELECT count(*) FROM temp.sqlite_schema WHERE type='trigger'",
            json!([[0]]),
        );
        execute(
            app,
            "BEGIN EXCLUSIVE; INSERT INTO t VALUES(3,'fresh'); COMMIT",
        );
        rows(app, "PRAGMA integrity_check", json!([["ok"]]));
        assert_eq!(
            ok(app, json!({"command":"resolve","id":original}))["outcome"],
            "Commit"
        );
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_first_page_size_materialization_shares_the_original_decision_after_leader_loss() {
    for commit in [false, true] {
        let mut f = Replicas::new();
        let first = leader(&mut f.apps);
        let app = f.apps[first].as_mut().unwrap();
        ok(app, json!({"command":"initialize"}));
        ok(app, json!({"command":"connect"}));
        execute(app, "PRAGMA page_size=8192");
        ok(
            app,
            json!({"command":"hold","sql":"PRAGMA journal_mode=DELETE"}),
        );
        execute(
            app,
            "CREATE TABLE t(k PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(7,'once')",
        );
        let original = if commit {
            let unknown = app.request(json!({"command":"finish_fault"}));
            assert_eq!(unknown["ok"], false, "{unknown}");
            assert_eq!(unknown["storage"], "UnknownCommit", "{unknown}");
            let original = unknown["id"].clone();
            assert!(!original.is_null());
            let refused = app.request(json!({"command":"query","sql":"PRAGMA page_size"}));
            assert_eq!(refused["ok"], false, "{refused}");
            assert_eq!(refused["id"], original, "{refused}");
            Some(original)
        } else {
            None
        };
        let next = f.replace(first);
        let app = f.apps[next].as_mut().unwrap();
        if let Some(original) = &original {
            assert_eq!(
                ok(app, json!({"command":"resolve","id":original}))["outcome"],
                "Commit"
            );
        }
        ok(app, json!({"command":"connect"}));
        rows(
            app,
            "PRAGMA page_size",
            json!([[if commit { 8192 } else { 4096 }]]),
        );
        rows(
            app,
            "PRAGMA journal_mode",
            json!([[if commit { "delete" } else { "wal" }]]),
        );
        if commit {
            rows(app, "SELECT k FROM t WHERE v='once'", json!([[7]]));
        } else {
            rows(app, "SELECT count(*) FROM sqlite_schema", json!([[0]]));
            execute(app, "PRAGMA page_size=16384; CREATE TABLE t(a)");
            rows(app, "PRAGMA page_size", json!([[16384]]));
        }
        if let Some(original) = &original {
            assert_eq!(
                ok(app, json!({"command":"resolve","id":original}))["outcome"],
                "Commit"
            );
        }
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_source_renames_recover_catalog_and_index_names_with_the_original_decision() {
    for commit in [false, true] {
        let mut f = Replicas::new();
        let first = leader(&mut f.apps);
        let app = f.apps[first].as_mut().unwrap();
        ok(app, json!({"command":"initialize"}));
        ok(app, json!({"command":"connect"}));
        execute(app, "CREATE TABLE Camel(k INTEGER PRIMARY KEY, a TEXT /* keep */ UNIQUE,b); INSERT INTO Camel VALUES(1,'seed',10)");
        ok(
            app,
            json!({"command":"hold","sql":"PRAGMA journal_mode=DELETE"}),
        );
        execute(app,"ALTER TABLE Camel RENAME TO MiXeD; ALTER TABLE MiXeD RENAME a TO Renamed; INSERT INTO MiXeD VALUES(2,'once',20)");
        let original = if commit {
            let unknown = app.request(json!({"command":"finish_fault"}));
            assert_eq!(unknown["ok"], false, "{unknown}");
            assert_eq!(unknown["storage"], "UnknownCommit", "{unknown}");
            let original = unknown["id"].clone();
            assert!(!original.is_null());
            let refused = app
                .request(json!({"command":"execute","sql":"ALTER TABLE MiXeD RENAME TO replayed"}));
            assert_eq!(refused["ok"], false, "{refused}");
            assert_eq!(refused["id"], original, "{refused}");
            Some(original)
        } else {
            None
        };
        let next = f.replace(first);
        let app = f.apps[next].as_mut().unwrap();
        if let Some(original) = &original {
            assert_eq!(
                ok(app, json!({"command":"resolve","id":original}))["outcome"],
                "Commit"
            );
        }
        ok(app, json!({"command":"connect"}));
        if commit {
            rows(
                app,
                "SELECT name,tbl_name FROM sqlite_schema WHERE type='index'",
                json!([["sqlite_autoindex_MiXeD_1", "MiXeD"]]),
            );
            rows(app,"SELECT sql FROM sqlite_schema WHERE type='table'",json!([["CREATE TABLE \"MiXeD\"(k INTEGER PRIMARY KEY, Renamed TEXT /* keep */ UNIQUE,b)"]]));
            rows(
                app,
                "SELECT k FROM MiXeD WHERE Renamed='once'",
                json!([[2]]),
            );
            rows(app, "SELECT count(*) FROM MiXeD", json!([[2]]));
        } else {
            rows(
                app,
                "SELECT name,tbl_name FROM sqlite_schema WHERE type='index'",
                json!([["sqlite_autoindex_Camel_1", "Camel"]]),
            );
            rows(
                app,
                "SELECT sql FROM sqlite_schema WHERE type='table'",
                json!([["CREATE TABLE Camel(k INTEGER PRIMARY KEY, a TEXT /* keep */ UNIQUE,b)"]]),
            );
            rows(app, "SELECT k FROM Camel WHERE a='seed'", json!([[1]]));
            rows(app, "SELECT count(*) FROM Camel", json!([[1]]));
        }
        rows(app, "PRAGMA integrity_check", json!([["ok"]]));
        if let Some(original) = &original {
            assert_eq!(
                ok(app, json!({"command":"resolve","id":original}))["outcome"],
                "Commit"
            );
        }
    }
}
