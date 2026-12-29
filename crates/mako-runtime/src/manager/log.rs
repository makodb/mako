//! Manager metadata is replayed from the common RocksDB local/Raft journal.
//! Metadata and registry commands share this state machine; there is no user-row engine.
use super::*;
use bincode::Options;
use mako_sharding::{
    durable_kv::{CommitResult, ReadResult, WriteOp},
    runtime_durability::MetadataKv,
    types::Status,
};
use parking_lot::Mutex;
use raft_host::{HostError, OrderedEntry, Position, ProposalStatus, StateMachine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, sync::Arc};

#[derive(Clone, Serialize, Deserialize)]
struct Image {
    identity: Vec<u8>,
    position: Position,
    revision: u64,
    last_write: Position,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
    registry: registry::Registry,
    // Only a live CAS winner may issue a first promotion attempt. Two leaders
    // can propose identical registry bytes. Never recover a right to dispatch.
    #[serde(skip)]
    registry_write: Position,
}
#[derive(Clone, Serialize, Deserialize)]
struct Batch {
    revision: u64,
    rows: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}
#[derive(Serialize, Deserialize)]
enum Command {
    Metadata(Batch),
    Registry {
        expected: u64,
        registry: registry::Registry,
    },
}
struct Machine {
    state: Mutex<Image>,
    identity: Vec<u8>,
}
impl Machine {
    fn checkpoint_image(
        &self,
        path: &Path,
        position: Position,
    ) -> std::result::Result<Image, HostError> {
        let bytes = fs::read(path.join("manager.bin"))?;
        if bytes.len() < 32 {
            return Err(HostError::Corruption("short manager checkpoint".into()));
        }
        let (digest, body) = bytes.split_at(32);
        if Sha256::digest(body).as_slice() != digest {
            return Err(HostError::Corruption("manager checkpoint checksum".into()));
        }
        // A checkpoint contains the accumulated catalog and receipt history;
        // its size is independent of the per-RPC/per-command size limit.
        let image: Image = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(body.len() as u64)
            .reject_trailing_bytes()
            .deserialize(body)
            .map_err(|e| HostError::Corruption(e.to_string()))?;
        if image.identity != self.identity || image.position != position {
            return Err(HostError::Corruption(
                "manager checkpoint identity/position mismatch".into(),
            ));
        }
        Ok(image)
    }
}
impl StateMachine for Machine {
    fn apply_ordered(
        &self,
        position: Position,
        entry: OrderedEntry<'_>,
    ) -> std::result::Result<(), HostError> {
        // Decoding and applying metadata below is entirely in memory.
        self.apply(position, entry.data())
            .map_err(HostError::Corruption)
    }

    fn restore_checkpoint(
        &self,
        path: &Path,
        position: Position,
    ) -> std::result::Result<(), HostError> {
        let image = self.checkpoint_image(path, position)?;
        *self.state.lock() = image;
        Ok(())
    }

    fn applied_position(&self) -> std::result::Result<Position, String> {
        Ok(self.state.lock().position)
    }
    fn apply(&self, position: Position, command: Option<&[u8]>) -> std::result::Result<(), String> {
        let mut state = self.state.lock();
        if position.index != state.position.index + 1 {
            return Err("manager log position gap".into());
        }
        if let Some(bytes) = command {
            let command: Command = crate::wire::decode(bytes).map_err(|e| format!("{e:?}"))?;
            let batch = match command {
                Command::Metadata(batch) => batch,
                Command::Registry { expected, registry } => {
                    if state.registry.version == expected
                        && registry.version
                            == expected.checked_add(1).ok_or("registry exhausted")?
                    {
                        state.registry = registry;
                        state.registry_write = position;
                    }
                    state.position = position;
                    return Ok(());
                }
            };
            // An old writer can lose its reply and be replaced. Its late entry
            // must not overwrite a newer actor's metadata revision.
            if batch.revision == state.revision {
                let next = state
                    .revision
                    .checked_add(1)
                    .ok_or("manager revision exhausted")?;
                for (key, value) in batch.rows {
                    match value {
                        Some(v) => {
                            state.rows.insert(key, v);
                        }
                        None => {
                            state.rows.remove(&key);
                        }
                    }
                }
                state.revision = next;
                state.last_write = position;
            }
        }
        state.position = position;
        Ok(())
    }
    fn create_checkpoint(
        &self,
        path: &Path,
        position: Position,
    ) -> std::result::Result<(), String> {
        let state = self.state.lock();
        if state.position != position {
            return Err("manager checkpoint cut mismatch".into());
        }
        let body = bincode::serialize(&*state).map_err(|e| e.to_string())?;
        drop(state);
        fs::create_dir_all(path).map_err(|e| e.to_string())?;
        let mut file = fs::File::create(path.join("manager.bin")).map_err(|e| e.to_string())?;
        file.write_all(&Sha256::digest(&body))
            .and_then(|()| file.write_all(&body))
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        fs::File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())
    }
    fn validate_checkpoint(
        &self,
        path: &Path,
        position: Position,
    ) -> std::result::Result<(), String> {
        self.checkpoint_image(path, position)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn publish_checkpoint(
        &self,
        path: &Path,
        position: Position,
    ) -> std::result::Result<(), String> {
        self.restore_checkpoint(path, position)
            .map_err(|e| e.to_string())
    }
}
enum Host {
    Local(raft_host::LocalHost),
    Raft(raft_host::Host),
}
pub(super) struct Log {
    host: Host,
    machine: Arc<Machine>,
}
impl Log {
    pub fn set_promotion_limits(&self, limits: crate::replication::PromotionLimits) -> Result<()> {
        match &self.host {
            Host::Raft(host) => host.set_promotion_limits(limits.into()).map_err(host_error),
            Host::Local(_) => Err(invalid("manager has no Raft group")),
        }
    }

    pub fn start(config: &Config) -> Result<Arc<Self>> {
        let identity =
            crate::wire::encode(&(b"MAKO-MANAGER-2", &config.cluster, &config.manifest))?;
        let initial_state: [u8; 32] = Sha256::digest(&identity).into();
        let machine = Arc::new(Machine {
            state: Mutex::new(Image {
                identity: identity.clone(),
                position: Position::default(),
                revision: 0,
                last_write: Position::default(),
                rows: BTreeMap::new(),
                registry: registry::Registry::bootstrap(&config.manifest)?,
                registry_write: Position::default(),
            }),
            identity,
        });
        let host = if let Some(replica) = &config.replication {
            Host::Raft(
                raft_host::Host::start(
                    raft_host::Config {
                        promotion: replica.promotion.into(),
                        group: replica.group,
                        initial_state,
                        node: replica.id,
                        // The manager may bind a different interface. Compare
                        // the journal with the configured voter advertisement.
                        endpoint: replica
                            .peers
                            .iter()
                            .find(|p| p.id == replica.id)
                            .ok_or_else(|| invalid("manager replica missing from bootstrap"))?
                            .endpoint
                            .clone(),
                        peers: replica
                            .peers
                            .iter()
                            .map(|p| raft_host::Peer {
                                id: p.id,
                                address: p.address.clone(),
                                endpoint: p.endpoint.clone(),
                            })
                            .collect(),
                        listen: replica.listen.clone(),
                        directory: config.directory.join("log"),
                        create: config.create,
                        ..Default::default()
                    },
                    machine.clone(),
                )
                .map_err(host_error)?,
            )
        } else {
            Host::Local(
                raft_host::LocalHost::start(
                    raft_host::LocalConfig {
                        group: 0x4d414e41474552,
                        initial_state,
                        directory: config.directory.join("log"),
                        create: config.create,
                        sync_writes: true,
                    },
                    machine.clone(),
                )
                .map_err(host_error)?,
            )
        };
        Ok(Arc::new(Self { host, machine }))
    }
    pub fn failure(&self) -> Option<String> {
        match &self.host {
            Host::Local(host) => host.status().failure,
            Host::Raft(host) => host.status().failure,
        }
    }
    pub fn inspect(
        &self,
        config: &Config,
        started: std::time::Instant,
        ready: bool,
    ) -> inspection::Status {
        let status = match &self.host {
            Host::Local(h) => h.status(),
            Host::Raft(h) => h.status(),
        };
        let state = self.machine.state.lock();
        inspection::Status {
            api_version: 1,
            version: env!("CARGO_PKG_VERSION").into(),
            cluster: config.cluster.clone(),
            mode: if config.replication.is_some() {
                "raft"
            } else {
                "local"
            }
            .into(),
            replica_id: config.replication.as_ref().map(|r| r.id),
            group: config.replication.as_ref().map(|_| status.group),
            leader: status.leader,
            is_leader: status.is_leader,
            term: status.term,
            ready: ready && status.is_leader && status.healthy(),
            healthy: status.healthy(),
            contact_age_ms: status.contact_age_ms,
            stalled: status.stalled,
            uptime_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            committed_index: status.committed.index,
            applied_index: status.applied.index,
            metadata_revision: state.revision,
            registry_version: state.registry.version,
            shards: state.registry.shards.len() as u32,
            pending_requests: state
                .registry
                .receipts
                .values()
                .filter(|r| r.pending())
                .count() as u64,
            failure: status.failure,
        }
    }
    pub fn registry(&self) -> Result<registry::Registry> {
        self.authority().map_err(crate::storage::shard_error)?;
        Ok(self.machine.state.lock().registry.clone())
    }
    pub fn save_registry(&self, expected: u64, registry: registry::Registry) -> Result<()> {
        let term = self.authority().map_err(crate::storage::shard_error)?;
        let bytes = crate::wire::encode(&Command::Registry {
            expected,
            registry: registry.clone(),
        })?;
        let proposal = match &self.host {
            Host::Local(h) => h.propose(term, bytes),
            Host::Raft(h) => h.propose(term, bytes),
        }
        .map_err(|e| Error::new(ErrorCode::Unknown, format!("registry proposal: {e:?}")))?;
        let applied = proposal.wait(Duration::from_secs(10)) == ProposalStatus::Applied;
        let state = self.machine.state.lock();
        if !applied || state.registry_write != proposal.position || state.registry != registry {
            return Err(Error::new(
                ErrorCode::Unknown,
                "registry update must be reconciled",
            ));
        }
        Ok(())
    }
    pub fn authority(&self) -> std::result::Result<u64, Status> {
        let status = match &self.host {
            Host::Local(h) => h.status(),
            Host::Raft(h) => h.status(),
        };
        if !status.is_leader || !status.healthy() {
            return Err(Status::Retry);
        }
        if let Host::Raft(host) = &self.host {
            host.read_barrier(status.term, Duration::from_secs(3))
                .map_err(|_| Status::Retry)?;
        }
        Ok(status.term)
    }
    pub fn metadata(
        self: &Arc<Self>,
        term: u64,
    ) -> std::result::Result<Box<dyn MetadataKv>, Status> {
        if self.authority()? != term {
            return Err(Status::Retry);
        }
        let revision = self.machine.state.lock().revision;
        Ok(Box::new(Kv {
            log: self.clone(),
            term,
            revision,
            failed: false,
        }))
    }
    #[cfg(feature = "test-hooks")]
    pub fn isolate(&self, active: bool) {
        if let Host::Raft(host) = &self.host {
            host.set_isolated(active);
        }
    }
    pub fn checkpoint(&self) -> Result<()> {
        match &self.host {
            Host::Local(h) => h.checkpoint(),
            Host::Raft(h) => h.checkpoint(),
        }
        .map(|_| ())
        .map_err(host_error)
    }
    pub fn shutdown(&self) {
        match &self.host {
            Host::Local(h) => h.shutdown(),
            Host::Raft(h) => h.shutdown(),
        }
    }
}
fn host_error(e: raft_host::HostError) -> Error {
    let code = match e {
        HostError::Corruption(_) => ErrorCode::Corruption,
        HostError::Busy(_) => ErrorCode::Busy,
        HostError::Storage(_) => ErrorCode::Fatal,
        _ => ErrorCode::Transport,
    };
    Error::new(code, format!("manager log: {e}"))
}
struct Kv {
    log: Arc<Log>,
    term: u64,
    revision: u64,
    failed: bool,
}
impl MetadataKv for Kv {
    fn read(&mut self, key: &[u8]) -> ReadResult {
        if self.failed || self.log.authority() != Ok(self.term) {
            return ReadResult::Io;
        }
        let state = self.log.machine.state.lock();
        if state.revision != self.revision {
            return ReadResult::Io;
        }
        state
            .rows
            .get(key)
            .map_or(ReadResult::Absent, |v| ReadResult::Found(v.clone()))
    }
    fn submit(&mut self, ops: Vec<WriteOp>) -> CommitResult {
        if self.failed || self.log.authority() != Ok(self.term) {
            return CommitResult::NotCommitted;
        }
        let batch = Batch {
            revision: self.revision,
            rows: ops.into_iter().map(|o| (o.key, o.value)).collect(),
        };
        let Ok(bytes) = crate::wire::encode(&Command::Metadata(batch.clone())) else {
            return CommitResult::NotCommitted;
        };
        if bytes.len() > crate::wire::MAX_CONTROL_BYTES {
            return CommitResult::NotCommitted;
        }
        let proposal = match &self.log.host {
            Host::Local(h) => h.propose(self.term, bytes),
            Host::Raft(h) => h.propose(self.term, bytes),
        };
        let result = match proposal {
            Ok(p) if p.wait(Duration::from_secs(10)) == ProposalStatus::Applied => {
                let state = self.log.machine.state.lock();
                if state.revision == self.revision + 1
                    && state.last_write == p.position
                    && batch
                        .rows
                        .iter()
                        .all(|(k, v)| state.rows.get(k) == v.as_ref())
                {
                    self.revision = state.revision;
                    CommitResult::Committed
                } else {
                    CommitResult::Unknown
                }
            }
            Err(
                raft_host::AdmissionError::NotLeader { .. } | raft_host::AdmissionError::TooLarge,
            ) => CommitResult::NotCommitted,
            _ => CommitResult::Unknown,
        };
        if !matches!(result, CommitResult::Committed) {
            self.failed = true;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(path: &Path) -> Config {
        Config {
            cluster: "metadata-test".into(),
            listen: "127.0.0.1:0".into(),
            directory: path.to_path_buf(),
            create: true,
            manifest: Manifest {
                workers: 1,
                nodes: 1,
                tables: Vec::new(),
                warehouses_per_shard: 0,
                peers: BTreeMap::from([(0, "127.0.0.1:41001".into())]),
                replica_groups: BTreeMap::new(),
                durable_shards: true,
            },
            replication: None,
        }
    }

    #[test]
    fn local_manager_resumes_its_own_founder_before_serving_metadata() {
        use std::{os::unix::process::ExitStatusExt, process::Command};
        const ROOT: &str = "MAKO_MANAGER_BOOTSTRAP_TEST";
        let open = |root: &Path| {
            let mut cfg = config(root);
            cfg.create = !root.join("log").exists();
            Log::start(&cfg).unwrap()
        };
        if let Some(path) = std::env::var_os(ROOT) {
            let _log = open(Path::new(&path));
            panic!("missed manager bootstrap stop");
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let stop = |point| {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "manager::log::tests::local_manager_resumes_its_own_founder_before_serving_metadata", "--nocapture"])
                .env(ROOT, root)
                .env("RAFT_HOST_CRASH_POINT", point)
                .output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{stderr}");
            assert!(stderr.contains(&format!("crash point {point}")), "{stderr}");
        };
        let allocation = root.join(".log.allocating");
        stop("bootstrap.allocated");
        let saved = fs::read(&allocation).unwrap();
        let group = u64::from_be_bytes(saved[..8].try_into().unwrap());
        assert_ne!(group, 0);
        for point in [
            "bootstrap.allocation-removed",
            "bootstrap.before-first",
            "bootstrap.first",
        ] {
            stop(point);
            assert!(!allocation.exists());
        }
        for expected in [1, 2] {
            let log = open(root);
            let Host::Local(host) = &log.host else {
                panic!("expected local manager")
            };
            let status = host.status();
            assert_eq!((status.group, status.committed.index), (group, expected));
            let mut metadata = log.metadata(1).unwrap();
            if expected == 1 {
                assert!(matches!(
                    metadata.submit(vec![WriteOp {
                        key: b"k".to_vec(),
                        value: Some(b"v".to_vec()),
                    }]),
                    CommitResult::Committed
                ));
            } else {
                assert!(matches!(metadata.read(b"k"), ReadResult::Found(v) if v == b"v"));
            }
            log.shutdown();
        }
    }

    #[test]
    fn manager_reports_the_journal_group_and_requires_an_id_for_a_quorum() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = config(root.path());
        cfg.manifest.tables.push(TableSpec {
            id: 1,
            name: "default".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        });
        let sockets = [(); 4].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let [app, raft, other_app, other_raft] =
            sockets.map(|socket| socket.local_addr().unwrap().to_string());
        cfg.listen = app.clone();
        cfg.replication = Some(Replication {
            promotion: Default::default(),
            group: 731,
            id: 1,
            listen: raft.clone(),
            peers: vec![ReplicaPeer {
                id: 1,
                address: raft,
                endpoint: app,
            }],
        });
        let inspect = |cfg: &Config| {
            cfg.validate().unwrap();
            let log = Log::start(cfg).unwrap();
            let status = log.inspect(cfg, std::time::Instant::now(), false);
            log.shutdown();
            status.group.unwrap()
        };
        let assigned = inspect(&cfg);
        assert_ne!(assigned, 0);
        assert_ne!(assigned, 731);
        cfg.create = false;
        assert_eq!(inspect(&cfg), assigned);

        cfg.create = true;
        let replica = cfg.replication.as_mut().unwrap();
        replica.peers.push(ReplicaPeer {
            id: 2,
            address: other_raft,
            endpoint: other_app,
        });
        cfg.validate().unwrap();
        cfg.replication.as_mut().unwrap().group = 0;
        assert_eq!(cfg.validate().unwrap_err().code, ErrorCode::Invalid);
    }

    #[cfg(feature = "rocksdb-engine")]
    #[test]
    fn pending_replica_change_survives_a_requested_singleton_move() {
        use crate::{node::RunningNode, replication::ReplicaChange};
        use registry::{Action, Change, Promotion, Receipt};
        const CHILD: &str = "MAKO_MOVING_SHARD";
        fn until(mut done: impl FnMut() -> bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while !done() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "waiting for managed shard"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // Migration retains a closed owner's fences until process exit.
        if let Ok(json) = std::env::var(CHILD) {
            let config: NodeConfig = serde_json::from_str(&json).unwrap();
            let client = config.manager.clone().unwrap();
            let node = RunningNode::start(config).unwrap();
            until(|| node.ready() && client.replication(0).is_ok());
            let before = client.replication(0).unwrap();
            fs::write(
                std::env::var_os("MAKO_MOVE_REPORT").unwrap(),
                serde_json::to_vec(&before).unwrap(),
            )
            .unwrap();
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let sockets = [(); 6].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let [control, endpoint, first, saved, other, raft] =
            sockets.map(|socket| socket.local_addr().unwrap().to_string());
        let mut cfg = config(&root.path().join("manager"));
        cfg.listen = control;
        cfg.manifest.tables.push(TableSpec {
            id: 1,
            name: "default".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        });
        cfg.manifest.peers.insert(0, endpoint.clone());
        cfg.manifest.replica_groups.insert(
            0,
            ReplicaSet {
                group: 800,
                endpoints: vec![endpoint.clone()],
            },
        );
        let client = Connection {
            cluster: cfg.cluster.clone(),
            endpoints: vec![cfg.listen.clone()],
        };
        let manager = RunningManager::start(cfg).unwrap();
        until(|| manager.ready());
        let config = |address: &str, create: bool| {
            serde_json::from_value::<NodeConfig>(serde_json::json!({
                "manager":client, "listen":endpoint, "owner":0, "nodes":1, "tables":[],
                "engine":{"kind":"rocksdb","directory":root.path().join("data")},
                "replication":{"group":800, "id":1, "listen":address, "create":create,
                    "peers":[{"id":1, "address":address, "endpoint":endpoint}],
                    "directory":root.path().join("shard")}
            }))
            .unwrap()
        };
        let report = root.path().join("report");
        for (address, create) in [(&first, true), (&saved, false)] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "manager::log::tests::pending_replica_change_survives_a_requested_singleton_move", "--nocapture"])
                .env(CHILD, serde_json::to_string(&config(address, create)).unwrap())
                .env("MAKO_MOVE_REPORT", &report)
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        // A normal move succeeds. The saved address now differs from the bootstrap.
        let before: crate::replication::Report =
            serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
        assert_eq!(before.voters[0].address, saved);

        // Reproduce a stop after the manager saves the intent and reserves the
        // endpoint, before the shard receives the first membership request.
        let change = ReplicaChange::AddLearner {
            id: 2,
            raft,
            endpoint: other.clone(),
        };
        before.validate_change(&change).unwrap();
        let mut next = manager.log.registry().unwrap();
        let expected_version = next.version;
        let request = Change {
            client: 7,
            sequence: 1,
            expected_version,
            action: Action::Replica {
                id: 0,
                expected_index: before.index,
                change: change.clone(),
            },
        };
        next.version += 1;
        next.shards
            .get_mut(&0)
            .unwrap()
            .replicas
            .as_mut()
            .unwrap()
            .endpoints
            .push(other);
        next.receipts.insert(
            (7, 1),
            Receipt {
                request: request.clone(),
                version: next.version,
                complete: false,
                promotion: Promotion::None,
                quorum: None,
            },
        );
        next.validate(1).unwrap();
        manager.log.save_registry(expected_version, next).unwrap();
        let error = RunningNode::start(config(&first, false))
            .err()
            .expect("move stranded the pending add");
        assert_eq!(error.code, ErrorCode::Busy, "{error:?}");
        assert!(error.message.contains("replica change"), "{error:?}");
        assert!(client.change(&request).unwrap().pending());

        let _node = RunningNode::start(config(&saved, false)).unwrap();
        until(|| {
            client
                .change(&request)
                .is_ok_and(|receipt| receipt.complete)
        });
        let after = client.replication(0).unwrap();
        assert_eq!(after.voters, before.voters);
        assert!(after.contains_change(&change));
        assert_eq!(client.change(&request).unwrap().request, request);
    }

    #[test]
    fn replaced_metadata_writer_cannot_overwrite_a_newer_revision() {
        let root = tempfile::tempdir().unwrap();
        let log = Log::start(&config(root.path())).unwrap();
        let mut old = log.metadata(1).unwrap();
        let mut new = log.metadata(1).unwrap();
        assert!(matches!(
            new.submit(vec![WriteOp {
                key: b"head".to_vec(),
                value: Some(b"saved decision".to_vec())
            }]),
            CommitResult::Committed
        ));
        assert!(matches!(old.read(b"head"), ReadResult::Io));
        assert!(matches!(
            old.submit(vec![WriteOp {
                key: b"head".to_vec(),
                value: Some(b"stale decision".to_vec())
            }]),
            CommitResult::Unknown
        ));
        assert!(matches!(old.submit(Vec::new()), CommitResult::NotCommitted));
        let mut recovered = log.metadata(1).unwrap();
        assert!(matches!(recovered.read(b"head"),ReadResult::Found(v) if v==b"saved decision"));
        log.shutdown();
    }
    #[test]
    fn registry_cas_is_durable_and_does_not_invalidate_metadata_revision() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = config(root.path());
        let log = Log::start(&cfg).unwrap();
        let mut kv = log.metadata(1).unwrap();
        let mut registry = log.registry().unwrap();
        registry.version = 1;
        registry.shards.get_mut(&0).unwrap().phase = registry::core::DRAINING;
        log.save_registry(0, registry.clone()).unwrap();
        // Identical bytes do not give a second dispatcher ownership of the CAS.
        assert!(log.save_registry(0, registry.clone()).is_err());
        assert!(matches!(
            kv.submit(vec![WriteOp {
                key: b"route".to_vec(),
                value: Some(b"same writer".to_vec())
            }]),
            CommitResult::Committed
        ));
        let mut stale = registry.clone();
        stale.shards.get_mut(&0).unwrap().phase = registry::core::ACTIVE;
        assert!(log.save_registry(0, stale).is_err());
        assert_eq!(log.registry().unwrap(), registry);
        log.checkpoint().unwrap();
        drop(kv);
        log.shutdown();
        drop(log);
        cfg.create = false;
        let recovered = Log::start(&cfg).unwrap();
        assert_eq!(recovered.registry().unwrap(), registry);
        assert!(
            matches!(recovered.metadata(1).unwrap().read(b"route"),ReadResult::Found(value) if value==b"same writer")
        );
        recovered.shutdown();
    }
    #[test]
    fn manager_checkpoint_can_exceed_one_control_payload() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = config(root.path());
        let log = Log::start(&cfg).unwrap();
        let value = vec![7; 1024 * 1024];
        let mut kv = log.metadata(1).unwrap();
        for key in 0..5u8 {
            assert!(matches!(
                kv.submit(vec![WriteOp {
                    key: vec![key],
                    value: Some(value.clone()),
                }]),
                CommitResult::Committed
            ));
        }
        assert!(
            bincode::serialize(&*log.machine.state.lock())
                .unwrap()
                .len()
                > crate::wire::MAX_CONTROL_BYTES
        );
        log.checkpoint().unwrap();
        drop(kv);
        log.shutdown();
        drop(log);
        cfg.create = false;
        let restored = Log::start(&cfg).unwrap();
        let mut kv = restored.metadata(1).unwrap();
        for key in 0..5u8 {
            assert!(matches!(kv.read(&[key]), ReadResult::Found(v) if v == value));
        }
        drop(kv);
        restored.shutdown();
    }
    #[test]
    fn manager_checkpoint_rejects_wrong_identity_and_corruption() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = config(&root.path().join("node"));
        let log = Log::start(&cfg).unwrap();
        let mut kv = log.metadata(1).unwrap();
        assert!(matches!(
            kv.submit(vec![WriteOp {
                key: b"head".to_vec(),
                value: Some(b"saved".to_vec())
            }]),
            CommitResult::Committed
        ));
        let image = root.path().join("image");
        let position = log.machine.applied_position().unwrap();
        log.machine.create_checkpoint(&image, position).unwrap();
        log.machine.validate_checkpoint(&image, position).unwrap();
        let foreign = Machine {
            state: Mutex::new(log.machine.state.lock().clone()),
            identity: b"foreign".to_vec(),
        };
        assert!(foreign.validate_checkpoint(&image, position).is_err());
        let error = foreign.restore_checkpoint(&image, position).unwrap_err();
        assert_eq!(host_error(error).code, ErrorCode::Corruption);
        let file = image.join("manager.bin");
        let mut bytes = fs::read(&file).unwrap();
        bytes[0] ^= 1;
        fs::write(&file, bytes).unwrap();
        assert!(matches!(log.machine.restore_checkpoint(&image, position),
            Err(HostError::Corruption(reason)) if reason.contains("checksum")));
        fs::write(image.join("manager.bin"), b"damaged").unwrap();
        assert!(log.machine.validate_checkpoint(&image, position).is_err());
        assert!(matches!(log.machine.restore_checkpoint(&image, position),
            Err(HostError::Corruption(reason)) if reason.contains("short")));
        fs::remove_file(&file).unwrap();
        assert!(matches!(
            log.machine.restore_checkpoint(&image, position),
            Err(HostError::Corruption(_))
        ));
        fs::create_dir(&file).unwrap();
        assert!(matches!(
            log.machine.restore_checkpoint(&image, position),
            Err(HostError::Storage(_))
        ));
        let next = Position {
            index: position.index + 1,
            ..position
        };
        assert!(matches!(
            log.machine
                .apply_ordered(next, OrderedEntry::local(Some(&[255]))),
            Err(HostError::Corruption(_))
        ));
        assert_eq!(log.machine.applied_position().unwrap(), position);
        log.checkpoint().unwrap();
        drop(kv);
        log.shutdown();
        drop(log);
        cfg.create = false;
        let restored = Log::start(&cfg).unwrap();
        let mut kv = restored.metadata(1).unwrap();
        assert!(matches!(kv.read(b"head"),ReadResult::Found(v) if v==b"saved"));
        drop(kv);
        restored.shutdown();
        drop(restored);
        cfg.cluster = "foreign-cluster".into();
        assert!(Log::start(&cfg).is_err());
    }
}
