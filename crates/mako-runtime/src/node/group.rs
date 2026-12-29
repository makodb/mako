//! Static, embedded database groups. Only the process owner chooses a journal.
//! A database is a storage and transaction boundary, independent of user IDs.
use super::*;
use crate::log::{
    group::{self, Application},
    ownership::{corrupt, data_error, journal_error},
    Log, Mode,
};
use raft_host::{JournalPlacement, NewGroup};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    time::Duration,
};
pub use sto_rocksdb::Placement as StoragePlacement;
#[cfg(feature = "s3-sim")]
pub use sto_rocksdb::Simulator;

pub struct Member {
    pub id: u64,
    pub config: Config,
    pub placement: StoragePlacement,
}

pub struct RunningGroup {
    handles: BTreeMap<u64, Handle>,
    _lease: File,
}

fn invalid(error: impl ToString) -> Error {
    Error::new(ErrorCode::Invalid, error.to_string())
}

impl Member {
    fn path(&self) -> Result<(&Path, bool)> {
        match &self.config.engine {
            EngineConfig::RocksDb {
                directory,
                masstree,
            } => Ok((directory, *masstree)),
            _ => Err(invalid("database group requires RocksDB working images")),
        }
    }

    pub(crate) fn open(
        self,
        network: Arc<Network>,
        journal: &JournalPlacement,
        mut inspected: Option<Arc<sto_rocksdb::Database>>,
    ) -> Result<Application> {
        let (path, accelerated) = self.path()?;
        let config = &self.config;
        let schema = config.schema()?;
        let tables = config.native_tables()?;
        let database = if accelerated {
            #[cfg(feature = "masstree-engine")]
            {
                mako_storage_masstree::database().map_err(engine)?
            }
            #[cfg(not(feature = "masstree-engine"))]
            return Err(invalid("Masstree engine unavailable"));
        } else if let Some(db) = inspected.take() {
            mako_storage_rocksdb::wrap_database(db).map_err(engine)?
        } else {
            mako_storage_rocksdb::database_with_placement(
                path,
                0,
                true,
                &tables,
                self.placement.clone(),
            )
            .map_err(engine)?
        };
        let log = Log::<Mode>::with_placement(Duration::from_secs(10), journal)?;
        let store = Store::with_engine(0, false, log.clone(), database)?;
        // LocalTransport dispatches to the store's own participant service.
        // No per-database RPC listener is needed in an embedded group.
        *store.endpoint.write() = Some(config.listen.clone());
        {
            let mut worker = store.database.worker().map_err(engine)?;
            for spec in &config.tables {
                let key = TableKey {
                    table: spec.id,
                    warehouse: 0,
                };
                store.open(&mut worker, key, schema.log_id(key)?)?;
            }
        }
        let persistent = match (store.database.persistent(), inspected) {
            (Some(application), _) => application,
            (None, Some(db)) => mako_storage_rocksdb::wrap_backing(db),
            (None, None) => mako_storage_rocksdb::backing_with_placement(
                path,
                0,
                true,
                &tables,
                self.placement.clone(),
            )
            .map_err(engine)?,
        };
        Ok(Application {
            log,
            handle: Handle {
                store,
                schema,
                network,
            },
            persistent,
        })
    }
}

struct Plan {
    root: PathBuf,
    mode: Mode,
    journal: JournalPlacement,
    catalog: group::Catalog,
    allocated: Option<NewGroup>,
    members: BTreeMap<u64, Member>,
    lease: File,
    marker: Marker,
}

// GROUP binds the shared catalog, local placements and native journal
// identity. Pin one 32-byte database ID per sorted member as well, so even
// an offline repair with only dirty generations has an independent witness.
enum Marker {
    Create(Vec<u8>),
    Existing(group::DatabaseIds),
}

impl Plan {
    fn acquire(members: Vec<Member>, journal: StoragePlacement, offline: bool) -> Result<Self> {
        let first = &members
            .first()
            .ok_or_else(|| invalid("empty database group"))?
            .config;
        let mode = first.log_mode()?;
        let (root, create, group_id, node) = match (&first.persistence, &first.replication) {
            (Some(c), None) if c.sync_writes => (c.directory.clone(), c.create, None, None),
            (None, Some(c)) if c.sync_writes => {
                (c.directory.clone(), c.create, Some(c.group), Some(c.id))
            }
            _ => return Err(invalid("database group requires one synchronous log")),
        };
        if offline && create {
            return Err(invalid("offline group repair requires an existing journal"));
        }
        let journal = match journal {
            StoragePlacement::Local => JournalPlacement::Local,
            #[cfg(feature = "s3-sim")]
            StoragePlacement::Simulation(s) => journal_placement(first, Some(s))?,
        };
        let settings = encode(&(&first.persistence, &first.replication))?;
        let mut schemas = BTreeMap::new();
        let mut locations = BTreeMap::new();
        let mut sorted = BTreeMap::new();
        for mut member in members {
            let config = &member.config;
            let id = member.id;
            let (path, accelerated) = member.path()?;
            if id == 0
                || sorted.contains_key(&id)
                || config.owner != 0
                || config.nodes != 1
                || config.migration
                || config.manager.is_some()
                || !config.peers.is_empty()
                || !config.replica_groups.is_empty()
                || config.volatile
                || config.tables.iter().any(|t| t.warehouse)
                || (accelerated && !cfg!(feature = "masstree-engine"))
                || path != root.join("databases").join(id.to_string())
                || encode(&(&config.persistence, &config.replication))? != settings
            {
                return Err(invalid(
                    "invalid database ID, engine, path or group configuration",
                ));
            }
            config.native_tables()?;
            schemas.insert(id, config.storage_identity()?);
            let location = match &mut member.placement {
                StoragePlacement::Local => String::new(),
                #[cfg(feature = "s3-sim")]
                StoragePlacement::Simulation(s) => {
                    *s = simulation_scope(config, s.clone())?
                        .child(&format!("database-{id}"))
                        .map_err(invalid)?;
                    s.identity()
                }
            };
            locations.insert(id, location);
            sorted.insert(id, member);
        }
        if create {
            fs::create_dir_all(&root).map_err(journal_error)?;
        }
        let lease = File::open(&root).map_err(journal_error)?;
        lease.try_lock().map_err(|e| journal_error(e.into()))?;
        let manifest = root.join("GROUP");
        // A learner knows the group ID, never the founder's startup label.
        // Bind the catalog to this same ID before initializing any member.
        let founder = match &mode {
            Mode::Local(_) => true,
            Mode::Raft(c) => c.peers.len() == 1 && c.peers[0].id == c.node,
        };
        let allocated = (create && founder)
            .then(NewGroup::allocate)
            .transpose()
            .map_err(journal_error)?;
        let (group, manifest_len) = if create {
            let id = allocated
                .as_ref()
                .map(NewGroup::id)
                .or(group_id)
                .filter(|id| *id != 0)
                .ok_or_else(|| invalid("missing assigned group ID"))?;
            (id, None)
        } else {
            let mut saved = [0; 8];
            let info = fs::metadata(&manifest).map_err(journal_error)?;
            if !info.is_file() || info.len() < saved.len() as u64 {
                return Err(corrupt("invalid database group manifest length"));
            }
            File::open(&manifest)
                .map_err(journal_error)?
                .read_exact(&mut saved)
                .map_err(journal_error)?;
            (u64::from_be_bytes(saved), Some(info.len()))
        };
        // Physical locations and replica identity are local to this directory.
        let catalog = group::Catalog {
            group,
            digest: Sha256::digest(encode(&(b"MAKO-GROUP-01", group, schemas))?).into(),
        };
        let mut marker = group.to_be_bytes().to_vec();
        marker.extend(encode(&(
            b"MAKO-GROUP-01",
            catalog.digest,
            node,
            locations,
        ))?);
        let marker = if create {
            if fs::read_dir(&root)
                .map_err(journal_error)?
                .next()
                .transpose()
                .map_err(journal_error)?
                .is_some()
            {
                return Err(invalid(
                    "bootstrap requires an empty database group directory",
                ));
            }
            Marker::Create(marker)
        } else {
            marker.extend_from_slice(&group::journal_identity(&root)?);
            let expected_len = marker.len() + 32 * sorted.len();
            if manifest_len != Some(expected_len as u64) {
                return Err(corrupt("invalid database group manifest length"));
            }
            let bytes = fs::read(&manifest).map_err(journal_error)?;
            if bytes.len() != expected_len || !bytes.starts_with(&marker) {
                return Err(corrupt(
                    "database group catalog, placement or journal identity mismatch",
                ));
            }
            for member in sorted.values() {
                if !fs::metadata(native_data_control_path(member.path()?.0).join("CURRENT"))
                    .map_err(journal_error)?
                    .is_file()
                {
                    return Err(invalid("missing database in group"));
                }
            }
            let ids = bytes[marker.len()..]
                .chunks_exact(32)
                .map(|id| id.try_into().unwrap());
            Marker::Existing(sorted.keys().copied().zip(ids).collect())
        };
        journal
            .preflight(&root.join("log"), create, true)
            .map_err(journal_error)?;
        if create {
            fs::create_dir(root.join("databases")).map_err(journal_error)?;
        }
        Ok(Self {
            root,
            mode,
            journal,
            catalog,
            allocated,
            members: sorted,
            lease,
            marker,
        })
    }
}

impl RunningGroup {
    #[cfg(feature = "s3-sim")]
    pub fn rebuild_dirty(members: Vec<Member>, journal: StoragePlacement) -> Result<(u64, u64)> {
        let plan = Plan::acquire(members, journal, true)?;
        let Marker::Existing(ids) = plan.marker else {
            return Err(invalid("offline repair requires an existing group"));
        };
        group::rebuild_dirty(
            plan.mode,
            &plan.journal,
            plan.catalog,
            &plan.root,
            plan.members,
            ids,
        )
    }

    pub fn start(members: Vec<Member>, journal: StoragePlacement) -> Result<Self> {
        let Plan {
            root,
            mut mode,
            journal,
            catalog,
            allocated,
            members: sorted,
            lease,
            marker,
        } = Plan::acquire(members, journal, false)?;
        let mut inspected = BTreeMap::new();
        let checked = if let Marker::Existing(ids) = &marker {
            for (&id, member) in &sorted {
                let data = sto_rocksdb::recovery::Inspection::open(
                    member.path()?.0,
                    0,
                    true,
                    &member.placement,
                )
                .map_err(data_error)?;
                inspected.insert(id, data);
            }
            Some(group::inspect(
                &mut mode, &journal, catalog, ids, &inspected,
            )?)
        } else {
            None
        };
        let network = Arc::new(Network::default());
        let applications = sorted
            .into_iter()
            .map(|(id, member)| {
                let native = inspected
                    .remove(&id)
                    .map(|data| {
                        data.reopen(Some(&member.config.native_tables()?))
                            .map_err(data_error)
                    })
                    .transpose()?;
                Ok((id, member.open(network.clone(), &journal, native)?))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let ids = group::start(
            mode,
            &journal,
            catalog.digest,
            &applications,
            checked,
            allocated,
        )?;
        let running = Self {
            handles: applications
                .into_iter()
                .map(|(id, app)| (id, app.handle))
                .collect(),
            _lease: lease,
        };
        // Bind this physical journal before returning any handle. A different
        // journal with the same catalog must never be a source of recovery.
        if let Marker::Create(mut marker) = marker {
            marker.extend_from_slice(&group::journal_identity(&root)?);
            for id in ids.values() {
                marker.extend_from_slice(id);
            }
            let mut file = File::create_new(root.join("GROUP")).map_err(journal_error)?;
            file.write_all(&marker)
                .and_then(|()| file.sync_all())
                .and_then(|()| running._lease.sync_all())
                .map_err(journal_error)?;
        }
        Ok(running)
    }
    pub fn handle(&self, id: u64) -> Result<Handle> {
        self.handles
            .get(&id)
            .cloned()
            .ok_or_else(|| invalid("unknown database ID"))
    }
    pub fn ready(&self) -> bool {
        self.log().ready()
    }
    pub fn checkpoint(&self) -> Result<(u64, u64)> {
        self.log().checkpoint()
    }

    // Every binding observes the same host and the same failure flag.
    fn log(&self) -> &dyn CommitLog {
        self.handles
            .values()
            .next()
            .expect("nonempty group")
            .store
            .log
            .as_ref()
    }
}

impl Drop for RunningGroup {
    fn drop(&mut self) {
        for handle in self.handles.values() {
            handle.store.shutdown();
        }
        for handle in self.handles.values() {
            handle.store.log.shutdown();
        }
    }
}
