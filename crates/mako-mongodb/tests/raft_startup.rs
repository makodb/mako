//! Exercise the CLI, including publication of the replica identity before
//! either of its two databases. Each stop discards all native handles.
use std::fs;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};
use tempfile::{NamedTempFile, TempDir};

struct Server {
    child: Child,
    log: NamedTempFile,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        self.child.wait().unwrap();
    }
}

impl Server {
    fn output(&self) -> String {
        fs::read_to_string(self.log.path()).unwrap()
    }

    fn exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{}",
                self.output()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn ready(&mut self) {
        let start = Instant::now();
        while !self.output().contains("MAKO_MONGODB_LISTEN=") {
            assert_eq!(self.child.try_wait().unwrap(), None, "{}", self.output());
            assert!(
                start.elapsed() < Duration::from_secs(65),
                "{}",
                self.output()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Pair {
    db: [TempDir; 2],
    listen: [String; 2],
    peers: String,
}

impl Pair {
    fn new() -> Self {
        let sockets: [_; 4] = std::array::from_fn(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        let [a, b, c, d] = sockets
            .each_ref()
            .map(|s| s.local_addr().unwrap().to_string());
        Self {
            db: std::array::from_fn(|_| tempfile::tempdir().unwrap()),
            peers: format!("{a}@{b},{c}@{d}"),
            listen: [a, c],
        }
    }

    fn start(&self, node: usize, bootstrap: bool, cut: Option<(&str, &str)>) -> Server {
        let log = NamedTempFile::new().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mako-mongodb"));
        cmd.arg("--dbpath")
            .arg(self.db[node].path())
            .args([
                "--bind",
                &self.listen[node],
                "--replSet",
                "rs",
                "--makoRaftPeers",
                &self.peers,
            ])
            .stdout(log.as_file().try_clone().unwrap())
            .stderr(log.as_file().try_clone().unwrap());
        if bootstrap {
            cmd.args(["--makoRaftBootstrap", "31"]);
        }
        if let Some((key, value)) = cut {
            cmd.env(key, value);
        }
        Server {
            child: cmd.spawn().unwrap(),
            log,
        }
    }

    fn stop(&self, bootstrap: bool, point: &str) {
        let mut node = self.start(0, bootstrap, Some(("STO_ROCKS_ADOPTION_CRASH", point)));
        assert_eq!(node.exit().code(), Some(86), "{point}: {}", node.output());
    }

    fn data_publications(&self) {
        for (i, cut) in [
            "controller",
            "marker-created",
            "marker-written",
            "marker-file",
            "marker-renamed",
            "generation",
            "native",
            "data-id",
            "selector-created",
            "selector-written",
            "selector-file",
            "selector-renamed",
            "link-temp",
            "link-renamed",
        ]
        .into_iter()
        .enumerate()
        {
            self.stop(i % 2 == 0, cut);
        }
    }

    fn finish(&self) {
        let path = self.db[0].path();
        for first in [true, false] {
            let mut a = self.start(0, false, None);
            let mut b = self.start(1, first, None);
            a.ready();
            b.ready();
            assert!(path.join("MAKO_REPLICA").is_file());
            assert!(!path.join("MAKO_REPLICA.creating").exists());
        }
        let mut repeat = self.start(0, true, None);
        assert_eq!(repeat.exit().code(), Some(1), "{}", repeat.output());
        assert!(
            repeat.output().contains("empty dbpath"),
            "{}",
            repeat.output()
        );
        for name in ["member-local", "member-local.mako"] {
            fs::rename(path.join(name), path.join(format!("saved-{name}"))).unwrap();
        }
        let mut lost = self.start(0, false, None);
        assert_eq!(lost.exit().code(), Some(1), "{}", lost.output());
        assert!(
            lost.output().contains("missing member-local"),
            "{}",
            lost.output()
        );
        assert!(!path.join("member-local.mako").exists());
    }
}

#[test]
fn replica_enrollment_from_the_first_identity_write() {
    let pair = Pair::new();
    for point in ["created", "written", "synced", "renamed"] {
        pair.stop(true, &format!("mongo-identity-{point}"));
    }
    // A multi-voter enrollment cannot own a founder allocation. Diagnose
    // that conflict before creating either of its local stores.
    let root = pair.db[0].path();
    let allocation = root.join(".raft.allocating");
    fs::write(&allocation, [42; 40]).unwrap();
    let mut refused = pair.start(0, false, None);
    assert_eq!(refused.exit().code(), Some(1), "{}", refused.output());
    assert!(
        refused.output().contains("pending founder allocation"),
        "{}",
        refused.output()
    );
    assert!(!root.join("member-local.mako").exists());
    assert!(!root.join("documents.mako").exists());
    fs::remove_file(allocation).unwrap();
    pair.stop(false, "controller-created");
    pair.stop(true, "controller-locked");
    pair.data_publications();
    pair.stop(false, "mongo-private-table");
    pair.stop(true, "before-remove");
    pair.stop(false, "removed");
    pair.stop(true, "mongo-private-ready");
    let path = pair.db[0].path();
    let creating = fs::read(path.join("MAKO_REPLICA.creating")).unwrap();
    pair.finish();
    assert_eq!(fs::read(path.join("MAKO_REPLICA")).unwrap(), creating);
}

#[test]
fn replica_enrollment_after_initializing_the_private_store() {
    let pair = Pair::new();
    pair.stop(true, "mongo-private-ready");
    pair.data_publications();
    for (key, point, signal) in [
        ("MAKO_RAFT_CRASH", "bootstrap.header", 9),
        ("MAKO_RAFT_CRASH", "bootstrap.staged", 9),
        ("MAKO_RAFT_CRASH", "bootstrap.renamed", 9),
        ("RAFT_HOST_CRASH_POINT", "bootstrap.empty", 6),
    ] {
        let mut node = pair.start(0, false, Some((key, point)));
        assert_eq!(
            node.exit().signal(),
            Some(signal),
            "{point}: {}",
            node.output()
        );
        assert!(node.output().contains(point));
    }
    pair.stop(false, "journal-pinned");
    pair.stop(true, "before-remove");
    pair.stop(false, "removed");
    pair.finish();
}

#[test]
fn interrupted_final_replica_rename_keeps_the_member_and_its_configuration() {
    let mut pair = Pair::new();
    let mut other = pair.start(1, true, None);
    pair.stop(true, "mongo-before-finish");
    let path = pair.db[0].path();
    let expected = fs::read(path.join("MAKO_REPLICA.creating")).unwrap();
    let private = fs::read(path.join("member-local.mako/CREATED")).unwrap();
    let data = fs::read(path.join("documents.mako/CREATED")).unwrap();
    // Omit the bootstrap flag and try a different mapping. A pending
    // enrollment may have logged data already.
    let peers = pair.peers.clone();
    pair.peers = peers.split(',').rev().collect::<Vec<_>>().join(",");
    let mut refused = pair.start(0, false, None);
    assert_eq!(refused.exit().code(), Some(1), "{}", refused.output());
    assert!(
        refused.output().contains("peer mapping changed"),
        "{}",
        refused.output()
    );
    pair.peers = peers;
    pair.stop(false, "mongo-finished");
    assert_eq!(fs::read(path.join("MAKO_REPLICA")).unwrap(), expected);
    let mut node = pair.start(0, false, None);
    node.ready();
    other.ready();
    assert_eq!(
        fs::read(path.join("member-local.mako/CREATED")).unwrap(),
        private
    );
    assert_eq!(fs::read(path.join("documents.mako/CREATED")).unwrap(), data);
}
