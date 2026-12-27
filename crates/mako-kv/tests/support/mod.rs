use mako_kv::runtime::RuntimeBackend;
use mako_runtime::{
    migration::{Kind, TableSpec},
    node::{Config, EngineConfig, PersistenceConfig},
};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Cluster {
    // Drop the embedded runtime and child before their data directory.
    pub backend: RuntimeBackend,
    peer: Peer,
    _directory: Directory,
}
impl Cluster {
    #[allow(dead_code)]
    pub fn reopen_config(&self) -> Config {
        let mut config = config(&self._directory.0, 0, &self.peer.config.peers);
        config.tables = self.peer.config.tables.clone();
        config.persistence.as_mut().unwrap().create = false;
        config
    }
    #[allow(dead_code)]
    pub fn endpoint(&self) -> String {
        self.peer.config.peers[&0].clone()
    }
    #[allow(dead_code)]
    pub fn reopen(self) -> Self {
        let config = self.reopen_config();
        let Self {
            backend,
            mut peer,
            _directory,
        } = self;
        drop(backend);
        peer.restart();
        let backend = RuntimeBackend::open_config(config).unwrap();
        backend.wait_ready(Duration::from_secs(30)).unwrap();
        Self {
            backend,
            peer,
            _directory,
        }
    }
    pub fn release_backend(self) -> impl Sized {
        let Self {
            backend,
            peer,
            _directory,
        } = self;
        drop(backend);
        (peer, _directory)
    }
    #[cfg(feature = "test-hooks")]
    pub fn stop_peer(&mut self) {
        self.peer.stop();
    }
    pub fn restart_peer(&mut self) {
        self.peer.restart();
    }
    pub fn new() -> Self {
        Self::configured(false)
    }
    #[allow(dead_code)] // Used by the SQL leaf workspace, which shares this fixture.
    pub fn new_sql() -> Self {
        Self::configured(true)
    }
    #[allow(dead_code)]
    pub fn new_sql_tables() -> Self {
        Self::configured_tables(2)
    }
    fn configured(sql: bool) -> Self {
        Self::configured_tables(usize::from(sql))
    }
    fn configured_tables(sql_tables: usize) -> Self {
        let directory = Directory::new();
        let peers = addresses();
        let configure = |owner| {
            let mut config = config(&directory.0, owner, &peers);
            for table in config.tables.iter_mut().take(sql_tables) {
                table.access = mako_runtime::migration::TableAccess::Sql;
            }
            if sql_tables == 1 { config.tables[1].name = "default".into(); }
            config
        };
        let mut peer = Peer::spawn(configure(1), &directory.0);
        let backend = RuntimeBackend::open_config(configure(0)).unwrap();
        backend.wait_ready(Duration::from_secs(30)).unwrap();
        peer.wait_ready();
        Self {
            backend,
            peer,
            _directory: directory,
        }
    }
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("mako-kv-history-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("preserving failed KV history at {}", self.0.display());
        } else {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn addresses() -> BTreeMap<u32, String> {
    let mut sockets = Vec::new();
    // Independent worktrees can reserve disjoint test port ranges. Both child
    // and embedded nodes use the resulting exact endpoint map.
    let range = match std::env::var("MAKO_KV_HISTORY_PORT_START") {
        Ok(start) => {
            let start: u16 = start.parse().expect("numeric history port start");
            assert!(start >= 1024);
            start..start.checked_add(1000).expect("history port range")
        }
        Err(std::env::VarError::NotPresent) => 41000..64000,
        Err(error) => panic!("invalid history port start: {error}"),
    };
    for port in range {
        if let Ok(socket) = std::net::TcpListener::bind(("127.0.0.1", port)) {
            sockets.push(socket);
            if sockets.len() == 2 {
                break;
            }
        }
    }
    assert_eq!(sockets.len(), 2, "two available listener ports");
    sockets
        .iter()
        .enumerate()
        .map(|(owner, socket)| (owner as u32, socket.local_addr().unwrap().to_string()))
        .collect()
}
fn config(root: &Path, owner: u32, peers: &BTreeMap<u32, String>) -> Config {
    let directory = root.join(format!("node-{owner}"));
    let masstree = match std::env::var("MAKO_KV_HISTORY_ENGINE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
        Ok("masstree") => true,
        value => panic!("invalid MAKO_KV_HISTORY_ENGINE: {value:?}"),
    };
    Config {
        manager: None,
        owner,
        nodes: 2,
        listen: peers[&owner].clone(),
        engine: EngineConfig::RocksDb {
            directory: directory.join("data"),
            masstree,
        },
        tables: (0..2)
            .map(|owner| TableSpec {
                access: Default::default(),
                id: owner as u64 + 1,
                name: format!("records-{owner}"),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: owner,
            })
            .collect(),
        workers: 4,
        gateway_workers: 1,
        queue_capacity: 64,
        warehouses_per_shard: 0,
        peers: peers.clone(),
        migration: false,
        initial: vec![],
        replication: None,
        persistence: Some(PersistenceConfig {
            directory,
            create: true,
            sync_writes: true,
        }),
        volatile: false,
        replica_groups: BTreeMap::new(),
    }
}

struct Peer {
    child: Child,
    ready: PathBuf,
    config: Config,
    root: PathBuf,
    generation: u32,
    stopped: bool,
}
impl Peer {
    fn spawn(config: Config, root: &Path) -> Self {
        Self::spawn_generation(config, root, 0)
    }
    fn spawn_generation(config: Config, root: &Path, generation: u32) -> Self {
        let file = root.join(format!("peer-{generation}.json"));
        let ready = root.join(format!("peer-{generation}.ready"));
        std::fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = std::fs::File::create(root.join(format!("peer-{generation}.log"))).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["child_node", "--exact", "--nocapture"])
            .env("MAKO_KV_HISTORY_CONFIG", file)
            .env("MAKO_KV_HISTORY_READY", &ready)
            .stdin(Stdio::piped())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        Self {
            child,
            ready,
            config,
            root: root.to_owned(),
            generation,
            stopped: false,
        }
    }
    fn restart(&mut self) {
        self.stop();
        let mut config = self.config.clone();
        config.persistence.as_mut().unwrap().create = false;
        let mut next = Self::spawn_generation(config, &self.root, self.generation + 1);
        next.wait_ready();
        *self = next;
    }
    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        self.stopped = true;
    }
    fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.ready.exists() {
            assert!(
                self.child.try_wait().unwrap().is_none(),
                "peer exited before readiness"
            );
            assert!(Instant::now() < deadline, "peer readiness deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        if self.stopped {
            return;
        }
        if std::thread::panicking() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            return;
        }
        self.child.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "peer exit: {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("peer shutdown deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub fn child_node() {
    let Ok(file) = std::env::var("MAKO_KV_HISTORY_CONFIG") else {
        return;
    };
    let config: Config = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let backend = RuntimeBackend::open_config(config).unwrap();
    backend.wait_ready(Duration::from_secs(30)).unwrap();
    std::fs::write(std::env::var("MAKO_KV_HISTORY_READY").unwrap(), b"ready").unwrap();
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
    drop(backend);
}
