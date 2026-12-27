//! Affine coordinator lanes. Only owned commands and results cross threads.
use crate::{
    backend::{Backend, Session},
    *,
};
use mako_kv::{Backend as KvBackend, runtime::RuntimeBackend};
use mako_runtime::{
    migration::{Kind, TableSpec},
    node::{Config, EngineConfig, PersistenceConfig},
    wire as w,
};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);

impl DB {
    /// Open an embedded data shard using the separate manager's catalog and
    /// topology. Returns after listener startup; call wait_ready after starting
    /// the other configured data shards. The manager never owns these rows.
    pub fn open_shard<P: AsRef<Path>>(
        options: &Options,
        path: P,
        owner: u32,
        listen: String,
        manager: mako_runtime::manager::Connection,
    ) -> Result<Self> {
        if options.replication.is_some() {
            return Err(Error::invalid(
                "managed shards use manager replica configuration",
            ));
        }
        let path = path.as_ref();
        let control = mako_runtime::node::native_data_control_path(path);
        let managed = control.join("CURRENT").is_file();
        let pending = control.join("ADOPTING").is_file();
        let exists = managed || path.join("CURRENT").is_file();
        if options.error_if_exists && exists {
            return Err(Error::invalid("database already exists"));
        }
        if !exists && !pending && !options.create {
            return Err(Error::invalid("database missing; enable create_if_missing"));
        }
        if managed && !pending && !control.join("node/log/FORMAT").is_file() {
            return Err(Error::invalid("Mako transaction log missing"));
        }
        Self::open_config(Config {
            manager: Some(manager),
            owner,
            nodes: 1,
            listen,
            engine: EngineConfig::RocksDb {
                directory: path.to_path_buf(),
                masstree: options.masstree,
            },
            tables: Vec::new(),
            workers: options.max_transactions,
            gateway_workers: 1,
            queue_capacity: 64,
            warehouses_per_shard: 0,
            peers: BTreeMap::new(),
            migration: true,
            initial: Vec::new(),
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: control.join("node"),
                create: !managed || pending,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::new(),
        })
    }

    pub fn open_default<P: AsRef<Path>>(path: P) -> Result<Self> {
        let mut options = Options::default();
        options.create_if_missing(true);
        Self::open(&options, path)
    }
    pub fn open<P: AsRef<Path>>(options: &Options, path: P) -> Result<Self> {
        Self::open_cf(options, path, [DEFAULT_COLUMN_FAMILY_NAME])
    }
    pub fn open_cf<P, I, N>(options: &Options, path: P, families: I) -> Result<Self>
    where
        P: AsRef<Path>,
        I: IntoIterator<Item = N>,
        N: AsRef<str>,
    {
        if let Some(replication) = &options.replication {
            replication.validate()?;
        }
        let path = path.as_ref();
        let sidecar = mako_runtime::node::native_data_control_path(path);
        let managed = sidecar.join("CURRENT").is_file();
        let exists = path.join("CURRENT").is_file() || managed;
        let pending = sidecar.join("ADOPTING").is_file();
        let node_directory = sidecar.join("node");
        if managed && !pending && !node_directory.join("log/FORMAT").is_file() {
            return Err(Error::invalid(
                "Mako transaction log missing; restore data and log together",
            ));
        }
        if exists && options.error_if_exists {
            return Err(Error::invalid("database already exists"));
        }
        if !exists && !pending && !options.create {
            return Err(Error::invalid(
                "database is missing; enable create_if_missing",
            ));
        }
        if !exists
            && !pending
            && path.exists()
            && std::fs::read_dir(path).map_err(io_error)?.next().is_some()
        {
            return Err(Error::invalid(
                "nonempty directory is not a Mako RocksDB database",
            ));
        }
        let mut names = BTreeSet::new();
        for name in families {
            let name = name.as_ref();
            if name.is_empty() || name.contains('\0') || !names.insert(name.to_owned()) {
                return Err(Error::invalid("invalid or duplicate column family name"));
            }
        }
        names.remove(DEFAULT_COLUMN_FAMILY_NAME);
        let names = std::iter::once(DEFAULT_COLUMN_FAMILY_NAME.to_owned()).chain(names);
        let tables = names
            .enumerate()
            .map(|(i, name)| TableSpec {
                access: Default::default(),
                id: i as u64 + 1,
                name,
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            })
            .collect();
        let mut config = Config {
            manager: None,
            engine: EngineConfig::RocksDb {
                directory: path.to_path_buf(),
                masstree: options.masstree,
            },
            owner: 0,
            nodes: 1,
            listen: "127.0.0.1:0".into(),
            tables,
            workers: options.max_transactions,
            gateway_workers: 1,
            queue_capacity: 64,
            warehouses_per_shard: 0,
            peers: BTreeMap::new(),
            migration: false,
            initial: Vec::new(),
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: node_directory.clone(),
                create: !managed || pending,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::new(),
        };
        if let Some(replication) = &options.replication {
            let peer = replication
                .peers
                .iter()
                .find(|p| p.id == replication.replica_id)
                .expect("validated local replica");
            config.listen = peer.transaction_address.clone();
            config.persistence = None;
            config.replication = Some(mako_runtime::node::ReplicaConfig {
                group: replication.group_id,
                id: replication.replica_id,
                listen: peer.raft_address.clone(),
                directory: node_directory,
                peers: replication
                    .peers
                    .iter()
                    .filter(|p| replication.initial_voters.contains(&p.id))
                    .map(|p| mako_runtime::node::ReplicaPeer {
                        id: p.id,
                        address: p.raft_address.clone(),
                    })
                    .collect(),
                create: !managed || pending,
                sync_writes: true,
            });
            config.replica_groups.insert(
                0,
                w::ReplicaSet {
                    group: replication.group_id,
                    endpoints: replication
                        .peers
                        .iter()
                        .map(|p| p.transaction_address.clone())
                        .collect(),
                },
            );
        }
        let db = Self::open_config_with_peers(
            config,
            options
                .replication
                .as_ref()
                .map_or_else(Vec::new, |r| r.peers.clone()),
        )?;
        if options.replication.is_none() {
            db.wait_ready(TIMEOUT)?;
        }
        Ok(db)
    }
    /// Wait for storage and migration readiness. Manager membership separately
    /// controls admission; a Joining or Draining shard cannot start transactions.
    /// Followers remain open and replicate even if this deadline expires.
    /// Do not retry unknown bodies.
    pub fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::invalid("readiness deadline overflow"))?;
        while !self.ready() {
            if Instant::now() >= deadline {
                return Err(Error::new(ErrorKind::TryAgain, "coordinator is not ready"));
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
    /// Start one distributed shard. Every raw schema table is a column family.
    /// All shards use the same schema and worker count; peers supply routing.
    /// Returns after listener startup, without waiting for a Raft quorum.
    /// The returned DB owns listeners, workers and orderly shutdown.
    pub fn open_config(config: Config) -> Result<Self> {
        Self::open_config_with_peers(config, Vec::new())
    }
    fn open_config_with_peers(config: Config, replica_peers: Vec<ReplicaPeer>) -> Result<Self> {
        let backend =
            RuntimeBackend::open_config_checked_with_peers(config, replica_peers, |config| {
                if !config.tables.iter().any(|t| {
                    t.name == DEFAULT_COLUMN_FAMILY_NAME
                        && t.access == mako_runtime::migration::TableAccess::Raw
                }) {
                    return Err(Error::invalid(
                        "RocksDB API requires a default column family",
                    ));
                }
                Ok(())
            })?;
        Self::from_runtime_backend(Arc::new(backend))
    }

    /// Attach the Rocks facade to an existing KV runtime. All handles share
    /// coordinator lanes, durable decisions, and node lifetime with KV clients.
    pub fn from_runtime_backend(backend: Arc<RuntimeBackend>) -> Result<Self> {
        Self::from_backend(Arc::new(Native(backend)))
    }
}

struct Native(Arc<RuntimeBackend>);
impl Backend for Native {
    fn replica_status(&self) -> Result<ReplicaStatus> {
        self.0.replica_status()
    }
    fn check_authority(&self, timeout: Duration) -> Result<ReplicaStatus> {
        self.0.check_authority(timeout)
    }
    fn change_membership(
        &self,
        term: u64,
        index: u64,
        change: MembershipChange,
        timeout: Duration,
    ) -> Result<ReplicaStatus> {
        self.0.change_membership(term, index, change, timeout)
    }
    fn property_int_value(&self, name: &str) -> Result<Option<u64>> {
        self.0.property_int_value(name)
    }
    fn snapshot(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        self.0.read_snapshot()
    }

    fn ready(&self) -> bool {
        self.0.ready()
    }
    fn column_families(&self) -> Vec<(String, u64)> {
        self.0
            .tables()
            .map(|(name, id)| (name.to_owned(), id))
            .collect()
    }
    fn validate_write(&self, _: &WriteOptions) -> Result<()> {
        Ok(()) // All configured logs sync.
    }
    fn begin(&self) -> Result<Box<dyn Session>> {
        self.0.begin()
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        self.0.resolve(id)
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::new(ErrorKind::IOError, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_commit_reply_fences_stream_and_resolves_saved_decision() {
        let root =
            std::env::temp_dir().join(format!("rocks-api-lost-reply-{}", std::process::id()));
        let mut options = Options::default();
        options.create_if_missing(true);
        options.set_max_transactions(1);
        let db = DB::open(&options, &root).unwrap();
        let tx = db.transaction();
        tx.put(b"committed", b"once").unwrap();
        let id = tx.transaction_id().unwrap();
        mako_kv::runtime::drop_next_commit_reply();
        let error = tx.commit().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownCommit);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(db.pending_transactions(), [id]);
        assert_eq!(db.get(b"committed").unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        assert!(db.pending_transactions().is_empty());
        assert_eq!(db.get(b"committed").unwrap(), Some(b"once".to_vec()));
        drop(db);
        let db = DB::open(&Options::default(), &root).unwrap();
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
