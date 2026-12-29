//! Static, embedded database groups. Only the process owner chooses a journal.
//! A database is a storage and transaction boundary, independent of user IDs.
use super::*;
use crate::log::{
    group::{self, Application},
    ownership::{corrupt, data_error, journal_error, require_data_start},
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
    Creating(Vec<u8>),
    Sealed(group::DatabaseIds),
    Existing(group::DatabaseIds),
}

const PENDING: &str = "GROUP.creating";
const TEMP: &str = "GROUP.next";

#[cfg(any(feature = "test-hooks", feature = "adoption-test-hooks"))]
use sto_rocksdb::adoption_crash_point as cut;
#[cfg(not(any(feature = "test-hooks", feature = "adoption-test-hooks")))]
fn cut(_: &str) {}

// A dangling manifest or temporary link must never look like absence and
// grant permission to replace it. Preserve errors from the directory lookup.
fn publication_len(path: &Path) -> Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(meta.len())),
        Ok(_) => Err(corrupt("foreign group publication path")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(journal_error(e)),
    }
}

// First publish the catalog and placements, then replace that intent with
// the complete, pinned manifest before removing even one member's marker.
// A partial temporary file never grants permission to resume.
fn write_pending(root: &Path, bytes: &[u8], seal: bool) -> Result<()> {
    let temporary = root.join(TEMP);
    if publication_len(&temporary)?.is_some() {
        fs::remove_file(&temporary).map_err(journal_error)?;
    }
    let mut file = File::create_new(&temporary).map_err(journal_error)?;
    cut(if seal {
        "seal-created"
    } else {
        "intent-created"
    });
    file.write_all(bytes).map_err(journal_error)?;
    cut(if seal {
        "seal-written"
    } else {
        "intent-written"
    });
    file.sync_all().map_err(journal_error)?;
    cut(if seal { "seal-file" } else { "intent-file" });
    fs::rename(temporary, root.join(PENDING)).map_err(journal_error)?;
    cut(if seal {
        "seal-renamed"
    } else {
        "intent-renamed"
    });
    File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(journal_error)?;
    cut(if seal { "sealed" } else { "intent" });
    Ok(())
}

pub(crate) struct Publication {
    root: PathBuf,
    prefix: Option<Vec<u8>>,
}

impl Publication {
    pub(crate) fn seal(&mut self, ids: &group::DatabaseIds) -> Result<()> {
        if let Some(mut bytes) = self.prefix.take() {
            bytes.extend_from_slice(&group::journal_identity(&self.root)?);
            for id in ids.values() {
                bytes.extend_from_slice(id);
            }
            write_pending(&self.root, &bytes, true)?;
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<()> {
        fs::rename(self.root.join(PENDING), self.root.join("GROUP")).map_err(journal_error)?;
        cut("group-renamed");
        File::open(&self.root)
            .and_then(|f| f.sync_all())
            .map_err(journal_error)?;
        cut("group");
        Ok(())
    }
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
            cut("group-root");
        }
        let lease = File::open(&root).map_err(journal_error)?;
        lease.try_lock().map_err(|e| journal_error(e.into()))?;
        cut("group-lease");
        let manifest = root.join("GROUP");
        let intent = root.join(PENDING);
        let intent_len = publication_len(&intent)?;
        let manifest_len = publication_len(&manifest)?;
        let pending = intent_len.is_some();
        if pending && (manifest_len.is_some() || offline) {
            return Err(corrupt("incomplete or conflicting group bootstrap"));
        }
        if create && manifest_len.is_some() {
            return Err(invalid(
                "bootstrap requires an empty database group directory",
            ));
        }
        let log = root.join("log");
        let has_log = log.try_exists().map_err(journal_error)?;
        journal
            .preflight(&log, pending || create, true)
            .map_err(journal_error)?;
        // Also finish an interrupted intent/manifest rename before proceeding.
        lease.sync_all().map_err(journal_error)?;
        // A founder must reuse the group in its durable intent even when
        // no member database or journal has been published yet.
        let founder = match &mode {
            Mode::Local(_) => true,
            Mode::Raft(c) => c.peers.len() == 1 && c.peers[0].id == c.node,
        };
        let saved = intent_len.or(manifest_len);
        if !create && saved.is_none() {
            return Err(corrupt("missing database group manifest"));
        }
        if saved.is_some_and(|len| len < 8) {
            return Err(corrupt("invalid database group manifest length"));
        }
        let allocated = if founder && saved.is_none() {
            Some(NewGroup::allocate().map_err(journal_error)?)
        } else if founder && pending && !has_log {
            Some(NewGroup::from_intent(&root).map_err(journal_error)?)
        } else {
            None
        };
        let path = if pending { &intent } else { &manifest };
        let group = if let Some(allocation) = &allocated {
            allocation.id()
        } else if saved.is_some() {
            let mut bytes = [0; 8];
            File::open(path)
                .and_then(|mut f| f.read_exact(&mut bytes))
                .map_err(journal_error)?;
            u64::from_be_bytes(bytes)
        } else {
            group_id.ok_or_else(|| invalid("missing assigned group ID"))?
        };
        if group == 0 {
            return Err(corrupt("invalid database group ID"));
        }
        let catalog = group::Catalog {
            group,
            digest: Sha256::digest(encode(&(b"MAKO-GROUP-01", group, schemas))?).into(),
        };
        let mut prefix = group.to_be_bytes().to_vec();
        prefix.extend(encode(&(
            b"MAKO-GROUP-01",
            catalog.digest,
            node,
            locations,
        ))?);
        // Only the initial intent needs to pin the startup setting and voter
        // IDs. Once sealed, the journal header owns that evidence. Addresses
        // are deliberately absent so a restart can readdress after sealing.
        let full = prefix.len() + 32 * (1 + sorted.len());
        let marker = if saved.is_none() || (pending && saved == Some((prefix.len() + 32) as u64)) {
            let mut voters = match &mode {
                Mode::Local(_) => vec![1],
                Mode::Raft(c) => c.peers.iter().map(|p| p.id).collect(),
            };
            voters.sort_unstable();
            let mut marker = prefix.clone();
            marker.extend(Sha256::digest(encode(&(group_id, voters))?));
            if pending {
                if fs::read(path).map_err(journal_error)? != marker {
                    return Err(corrupt(
                        "database group catalog, founder or placement mismatch",
                    ));
                }
            } else {
                for entry in fs::read_dir(&root).map_err(journal_error)? {
                    if entry.map_err(journal_error)?.file_name() != TEMP {
                        return Err(invalid(
                            "bootstrap requires an empty database group directory",
                        ));
                    }
                }
                for ancestor in std::path::absolute(&root)
                    .map_err(journal_error)?
                    .ancestors()
                    .skip(1)
                {
                    File::open(ancestor)
                        .and_then(|f| f.sync_all())
                        .map_err(journal_error)?;
                    cut("group-parent");
                }
                cut("group-parents");
                write_pending(&root, &marker, false)?;
            }
            Marker::Creating(prefix)
        } else {
            if saved != Some(full as u64) {
                return Err(corrupt("invalid database group manifest length"));
            }
            if !has_log {
                return Err(corrupt("missing sealed database group journal"));
            }
            let bytes = fs::read(path).map_err(journal_error)?;
            prefix.extend_from_slice(&group::journal_identity(&root)?);
            if bytes.len() != full || !bytes.starts_with(&prefix) {
                return Err(corrupt(
                    "database group catalog, placement or journal identity mismatch",
                ));
            }
            let ids = bytes[prefix.len()..]
                .chunks_exact(32)
                .map(|id| id.try_into().unwrap());
            let ids = sorted.keys().copied().zip(ids).collect();
            if pending {
                Marker::Sealed(ids)
            } else {
                Marker::Existing(ids)
            }
        };
        if matches!(marker, Marker::Creating(_)) && !has_log {
            fs::create_dir_all(root.join("databases")).map_err(journal_error)?;
            lease.sync_all().map_err(journal_error)?;
            cut("databases");
        } else {
            for member in sorted.values() {
                if !fs::metadata(native_data_control_path(member.path()?.0).join("CURRENT"))
                    .map_err(journal_error)?
                    .is_file()
                {
                    return Err(corrupt("missing database in group"));
                }
            }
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
        let has_log = root.join("log").try_exists().map_err(journal_error)?;
        if !has_log && !matches!(marker, Marker::Creating(_)) {
            return Err(corrupt("missing database group journal"));
        }
        let mut inspected = BTreeMap::new();
        let mut observed = group::DatabaseIds::new();
        for (&id, member) in &sorted {
            let path = member.path()?.0;
            let control = native_data_control_path(path);
            if !has_log
                && !control
                    .join("CURRENT")
                    .try_exists()
                    .map_err(journal_error)?
            {
                require_data_start(&mode, &control)?;
                if path.try_exists().map_err(journal_error)? {
                    return Err(corrupt("unexpected unmanaged database in group bootstrap"));
                }
                sto_rocksdb::recovery::check_unpublished(
                    path,
                    0,
                    Some(&member.config.native_tables()?),
                    sto_rocksdb::BlockLayout::Default,
                )
                .map_err(data_error)?;
                continue;
            }
            let data = sto_rocksdb::recovery::Inspection::open(path, 0, true, &member.placement)
                .map_err(data_error)?;
            let pending = data
                .check_bootstrap(Some(&member.config.native_tables()?))
                .map_err(data_error)?;
            if matches!(marker, Marker::Existing(_)) && pending
                || matches!(marker, Marker::Creating(_)) && !pending
            {
                return Err(corrupt("database marker inconsistent with group bootstrap"));
            }
            let local = data.evidence.database_id().map_err(data_error)?;
            if !has_log {
                group::check_unbound(&mode, &data, catalog.digest, id, &local)?;
            }
            observed.insert(id, local);
            inspected.insert(id, data);
        }
        let (ids, publication) = match marker {
            Marker::Creating(prefix) => (
                observed,
                Some(Publication {
                    root,
                    prefix: Some(prefix),
                }),
            ),
            Marker::Sealed(ids) => (ids, Some(Publication { root, prefix: None })),
            Marker::Existing(ids) => (ids, None),
        };
        let checked = if has_log {
            Some(group::inspect(
                &mut mode,
                &journal,
                catalog,
                &ids,
                &inspected,
                publication.is_some(),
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
                let application = member.open(network.clone(), &journal, native)?;
                cut("member");
                Ok((id, application))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        group::start(
            mode,
            &journal,
            catalog.digest,
            &applications,
            checked,
            allocated,
            publication,
        )?;
        Ok(Self {
            handles: applications
                .into_iter()
                .map(|(id, app)| (id, app.handle))
                .collect(),
            _lease: lease,
        })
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
    pub fn set_promotion_limits(&self, limits: crate::replication::PromotionLimits) -> Result<()> {
        self.handles
            .values()
            .next()
            .expect("nonempty group")
            .set_promotion_limits(limits)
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
