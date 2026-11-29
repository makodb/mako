#![allow(dead_code)] // Shared process fixture; suites select different lifecycle operations.
use mako_runtime::{
    manager::{Config, Connection, Manifest},
    node::Config as NodeConfig,
    rpc::Network,
};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
pub struct Manager {
    pub config: Config,
    pub connection: Connection,
    child: Child,
    _directory: Directory,
}
impl Manager {
    pub fn for_node(node: &NodeConfig) -> Self {
        Self::start(Manifest {
            workers: node.workers,
            nodes: node.nodes,
            tables: node.tables.clone(),
            warehouses_per_shard: node.warehouses_per_shard,
            peers: node.peers.clone(),
            replica_groups: node.replica_groups.clone(),
            durable_shards: !node.volatile,
        })
    }
    pub fn start(manifest: Manifest) -> Self {
        let directory = Directory::new();
        let address = listener().local_addr().unwrap().to_string();
        let config = Config {
            cluster: format!("fixture-{}", std::process::id()),
            listen: address.clone(),
            directory: directory.path().join("manager"),
            create: true,
            manifest,
            replication: None,
        };
        let child = spawn(&config, &[]);
        Self {
            connection: Connection {
                cluster: config.cluster.clone(),
                endpoints: vec![address],
            },
            config,
            child,
            _directory: directory,
        }
    }
    pub fn call(&self, operation: u32, payload: &[u8]) -> Vec<u8> {
        self.connection
            .call(&Network::default(), operation, payload)
            .unwrap()
    }
    pub fn crash(&mut self) {
        self.child.kill().unwrap();
        assert!(!self.child.wait().unwrap().success());
    }
    pub fn restart(&mut self) {
        self.config.create = false;
        self.child = spawn(&self.config, &[]);
    }
    pub fn restart_with_env(&mut self, env: &[(&str, &str)]) {
        self.config.create = false;
        self.child = spawn(&self.config, env);
    }
    pub fn terminate(&mut self) {
        assert!(self.child.try_wait().unwrap().is_none());
        // SAFETY: this fixture owns a live child and only signals that child.
        assert_eq!(
            unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
        self.wait_stopped();
    }
    pub fn stop(&mut self) {
        self.child.stdin.take();
        self.wait_stopped();
    }
    fn wait_stopped(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "manager shutdown deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub fn spawn(config: &Config, env: &[(&str, &str)]) -> Child {
    spawn_until(config, env, "MAKO_MANAGER_READY ")
}
pub fn spawn_listening(config: &Config) -> Child {
    spawn_listening_with_env(config, &[])
}
pub fn spawn_listening_with_env(config: &Config, env: &[(&str, &str)]) -> Child {
    spawn_until(config, env, "MAKO_MANAGER_LISTEN ")
}
fn spawn_until(config: &Config, env: &[(&str, &str)], marker: &'static str) -> Child {
    let file = config.directory.with_extension("json");
    std::fs::write(&file, serde_json::to_vec(config).unwrap()).unwrap();
    // Cross-package fixtures do not receive Cargo's compile-time bin variable.
    // Fresh-process runners supply the actual artifact, including nightly's
    // per-package output layout and sanitizer instrumentation.
    let executable = std::env::var_os("CARGO_BIN_EXE_mako_manager")
        .map(std::path::PathBuf::from)
        .or_else(|| option_env!("CARGO_BIN_EXE_mako_manager").map(std::path::PathBuf::from))
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("mako_manager")
        });
    let mut child = Command::new(executable)
        .args(["--config", file.to_str().unwrap(), "--exit-on-stdin-close"])
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let output = child.stdout.take().unwrap();
    let (send, ready) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if line.starts_with(marker) {
                let _ = send.send(());
            }
        }
    });
    if ready.recv_timeout(Duration::from_secs(30)).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("manager readiness deadline");
    }
    child
}

pub fn listener() -> std::net::TcpListener {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(42000);
    loop {
        let port = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(port < 64000);
        if let Ok(socket) = std::net::TcpListener::bind(("127.0.0.1", port)) {
            return socket;
        }
    }
}

struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mako-manager-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("preserving failed manager fixture at {}", self.0.display());
            return;
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
