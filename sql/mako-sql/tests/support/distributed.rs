use mako_kv::{runtime::RuntimeBackend, Backend, Bound, SqlScope};
use mako_runtime::{manager, node, rpc::Network};
use mako_sharding::{types::TxnId, wire as control};
use mako_sql::{Connection, Database, StepResult};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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
            other => panic!("unexpected SQL step: {other:?}"),
        }
    }
}
fn values(row: &turso_core::connection::Row) -> Vec<Value> {
    row.get_values()
        .map(|v| match v {
            mako_sql::Value::Null => Value::Null,
            mako_sql::Value::Numeric(mako_sql::Numeric::Integer(v)) => json!(v),
            mako_sql::Value::Numeric(mako_sql::Numeric::Float(v)) => json!(f64::from(*v)),
            mako_sql::Value::Text(v) => json!(v.as_str()),
            mako_sql::Value::Blob(v) => json!(v.as_slice()),
        })
        .collect()
}

pub fn child() {
    let Ok(file) = std::env::var("MAKO_SQL_DISTRIBUTED_CONFIG") else {
        return;
    };
    let bytes = std::fs::read(file).unwrap();
    if std::env::var("MAKO_SQL_DISTRIBUTED_ROLE").unwrap() == "manager" {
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
    backend.wait_ready(TIMEOUT).unwrap();
    let db = Database::new(backend, 1, NAMESPACE);
    let mut conn = None;
    println!("REPLY {}", json!({"ready":true}));
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = match request["command"].as_str().unwrap() {
            "connect" => {
                conn = Some(db.connect().unwrap());
                json!({"ok":true})
            }
            "close" => {
                conn.take();
                json!({"ok":true})
            }
            "query" => {
                json!({"ok":true,"rows":query(conn.as_ref().unwrap(),request["sql"].as_str().unwrap())})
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
            other => panic!("unknown distributed command {other}"),
        };
        println!("REPLY {reply}");
        std::io::stdout().flush().unwrap();
    }
}

pub struct Process {
    child: Child,
    input: Option<ChildStdin>,
    output: mpsc::Receiver<Value>,
    commands: std::fs::File,
}
impl Process {
    fn spawn(root: &Path, name: &str, role: &str, config: Value) -> Self {
        let file = root.join(format!("{name}.json"));
        std::fs::write(&file, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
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
}
impl Drop for Process {
    fn drop(&mut self) {
        self.input.take();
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
        if std::thread::panicking() {
            eprintln!("preserving distributed SQL fixture {}", self.0.display());
        } else {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

pub struct Cluster {
    pub backend: Arc<RuntimeBackend>,
    pub peer: Process,
    _manager: Process,
    manager: manager::Connection,
    _directory: Directory,
    sequence: u64,
}
impl Cluster {
    pub fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mako-sql-distributed-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let sockets: Vec<_> = (41000..64000)
            .filter_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
            .take(3)
            .collect();
        assert_eq!(sockets.len(), 3);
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
        let manager_config = json!({"cluster":manager.cluster,"listen":addresses[2],"directory":root.join("manager"),"create":true,
            "manifest":{"workers":4,"nodes":2,"tables":tables,"warehouses_per_shard":0,"peers":peers,"durable_shards":true}});
        drop(sockets);
        let mut manager_process = Process::spawn(&root, "manager", "manager", manager_config);
        manager_process.ready();
        let masstree = match std::env::var("MAKO_KV_HISTORY_ENGINE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
            Ok("masstree") => true,
            other => panic!("invalid SQL engine: {other:?}"),
        };
        let config = |owner: u32| {
            json!({"owner":owner,"nodes":2,"listen":peers[&owner],"workers":4,"gateway_workers":1,"queue_capacity":64,
            "tables":tables,"engine":{"kind":"rocksdb","directory":root.join(format!("node-{owner}/data")),"masstree":masstree},
            "persistence":{"directory":root.join(format!("node-{owner}")),"create":true,"sync_writes":true},
            "manager":manager,"peers":peers,"migration":true})
        };
        let mut peer = Process::spawn(&root, "node-1", "node", config(1));
        let node: node::Config = serde_json::from_value(config(0)).unwrap();
        let backend = Arc::new(RuntimeBackend::open_config(node).unwrap());
        backend.wait_ready(TIMEOUT).unwrap();
        peer.ready();
        Self {
            backend,
            peer,
            _manager: manager_process,
            manager,
            _directory: Directory(root),
            sequence: 0,
        }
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
