//! Static, embedded database groups. Only the process owner chooses a journal.
//! A database is a storage and transaction boundary, independent of user IDs.
use super::*;
use crate::log::{
    group::{self, Application},
    ownership::{check_allocation, corrupt, data_error, founding, journal_error},
    Log, Mode,
};
use raft_host::{Bootstrap, Founding, JournalPlacement};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    time::Duration,
};
use sto_rocksdb::recovery::{self, Creation, Directory, Inspection};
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
    collector: Option<crate::log::history::Collector>,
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
                ..
            } => Ok((directory, *masstree)),
            _ => Err(invalid("database group requires RocksDB working images")),
        }
    }

    pub(crate) fn open(
        self,
        network: Arc<Network>,
        journal: &JournalPlacement,
        inspected: Arc<sto_rocksdb::Database>,
    ) -> Result<Application> {
        let (_, accelerated) = self.path()?;
        let config = &self.config;
        let schema = config.schema()?;
        let database = if accelerated {
            #[cfg(feature = "masstree-engine")]
            {
                mako_storage_masstree::database().map_err(engine)?
            }
            #[cfg(not(feature = "masstree-engine"))]
            return Err(invalid("Masstree engine unavailable"));
        } else {
            mako_storage_rocksdb::wrap_database(inspected.clone()).map_err(engine)?
        };
        let log = Log::<Mode>::with_placement(Duration::from_secs(10), journal)?;
        let store = Store::with_engine(0, false, log.clone(), database)?;
        if let EngineConfig::RocksDb { history, .. } = &config.engine {
            store
                .history
                .configure(crate::history::Scope::Single, *history);
        }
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
        let persistent = store
            .database
            .persistent()
            .unwrap_or_else(|| mako_storage_rocksdb::wrap_backing(inspected));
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
    bootstrap: Bootstrap,
    members: BTreeMap<u64, Member>,
    lease: File,
    manifest: Manifest,
}

// From the first rename to the last, the group retains every local ID
// and all founding settings. Only the journal pin is added at the seal.
#[derive(Serialize, Deserialize)]
struct Manifest {
    first: Founding,
    journal: Option<[u8; 32]>,
    ids: group::DatabaseIds,
}

impl Manifest {
    fn bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = self.first.group.to_be_bytes().to_vec();
        bytes.extend(encode(self)?);
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        Ok(bytes)
    }

    fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).map_err(journal_error)?;
        let (body, sum) = bytes
            .split_last_chunk::<32>()
            .filter(|(body, _)| body.len() > 8)
            .ok_or_else(|| corrupt("invalid database group manifest length"))?;
        if Sha256::digest(body).as_slice() != sum {
            return Err(corrupt(
                "invalid database group catalog or manifest checksum",
            ));
        }
        let record: Self = decode(&body[8..]).map_err(corrupt)?;
        if record.first.group == 0 || body[..8] != record.first.group.to_be_bytes() {
            return Err(corrupt("invalid database group catalog ID"));
        }
        Ok(record)
    }

    fn member(&self, id: u64) -> Result<Creation> {
        // Bind even an unselected member to its exact parent and slot.
        let parent: [u8; 32] = Sha256::digest(encode(&(&self.first, &self.ids))?).into();
        let settings = encode(&(b"MAKO-MEMBER-01", self.first.group, id, parent))?;
        Ok(Creation {
            id: self.ids[&id],
            settings,
            journal: self.journal,
        }
        .with_parent(PENDING))
    }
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

// ENOENT while creating a private file says nothing about a saved
// manifest. Only a read of required published evidence can report its loss.
fn preparation_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        journal_error(error)
    } else {
        Error::new(
            ErrorCode::Fatal,
            format!("database group creation: {error}"),
        )
    }
}

// First publish the catalog and placements, then replace that intent with
// the complete, pinned manifest before removing even one member's marker.
// A partial temporary file never grants permission to resume.
fn write_pending(root: &Path, bytes: &[u8], seal: bool) -> Result<()> {
    let temporary = root.join(TEMP);
    if publication_len(&temporary)?.is_some() {
        fs::remove_file(&temporary).map_err(preparation_error)?;
    }
    let mut file = File::create_new(&temporary).map_err(preparation_error)?;
    cut(if seal {
        "seal-created"
    } else {
        "intent-created"
    });
    file.write_all(bytes).map_err(preparation_error)?;
    cut(if seal {
        "seal-written"
    } else {
        "intent-written"
    });
    file.sync_all().map_err(preparation_error)?;
    cut(if seal { "seal-file" } else { "intent-file" });
    fs::rename(temporary, root.join(PENDING)).map_err(preparation_error)?;
    cut(if seal {
        "seal-renamed"
    } else {
        "intent-renamed"
    });
    File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(preparation_error)?;
    cut(if seal { "sealed" } else { "intent" });
    Ok(())
}

pub(crate) struct Publication {
    root: PathBuf,
    record: Manifest,
}

impl Publication {
    pub(crate) fn seal(&mut self, ids: &group::DatabaseIds, journal: [u8; 32]) -> Result<()> {
        if ids != &self.record.ids || self.record.journal.is_some_and(|id| id != journal) {
            return Err(corrupt(
                "group database IDs or journal identity changed during bootstrap",
            ));
        }
        if self.record.journal.is_none() {
            self.record.journal = Some(journal);
            write_pending(&self.root, &self.record.bytes()?, true)?;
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
    fn acquire(mut members: Vec<Member>, journal: StoragePlacement, offline: bool) -> Result<Self> {
        for member in &mut members {
            member.config.normalize_addresses()?;
        }
        let first = &members
            .first()
            .ok_or_else(|| invalid("empty database group"))?
            .config;
        let mut mode = first.log_mode()?;
        let (root, create) = match (&first.persistence, &first.replication) {
            (Some(c), None) if c.sync_writes => (c.directory.clone(), c.create),
            (None, Some(c)) if c.sync_writes => (c.directory.clone(), c.create),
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
            fs::create_dir_all(&root).map_err(preparation_error)?;
            cut("group-root");
        }
        let lease = File::open(&root).map_err(if create {
            preparation_error
        } else {
            journal_error
        })?;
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
        let saved = intent_len.or(manifest_len);
        if !create && saved.is_none() {
            return Err(corrupt("missing database group manifest"));
        }
        let previous = saved
            .map(|_| Manifest::read(if pending { &intent } else { &manifest }))
            .transpose()?;
        let application = encode(&(b"MAKO-GROUP-01", &schemas, locations))?;
        let first = founding(
            &mode,
            &journal,
            &root,
            &application,
            previous.as_ref().map(|m| m.first.group),
        )?;
        let group = first.group;
        let catalog = group::Catalog {
            group,
            digest: Sha256::digest(encode(&(b"MAKO-GROUP-01", group, schemas))?).into(),
        };
        let manifest = if let Some(record) = previous {
            record.first.check(&first, pending).map_err(journal_error)?;
            if record.ids.keys().ne(sorted.keys()) {
                return Err(corrupt("database group catalog differs from member list"));
            }
            if let Some(pin) = record.journal {
                if !has_log || pin != group::journal_identity(&root)? {
                    return Err(corrupt(
                        "missing or mismatched database group journal identity",
                    ));
                }
            } else if !pending {
                return Err(corrupt("missing sealed database group journal identity"));
            }
            record
        } else {
            for entry in fs::read_dir(&root).map_err(preparation_error)? {
                if entry.map_err(preparation_error)?.file_name() != TEMP {
                    return Err(invalid(
                        "bootstrap requires an empty database group directory",
                    ));
                }
            }
            let ids = sorted
                .keys()
                .map(|&id| Ok((id, recovery::new_id().map_err(data_error)?)))
                .collect::<Result<_>>()?;
            Manifest {
                first: first.clone(),
                ids,
                journal: None,
            }
        };
        let mut bootstrap = Bootstrap::new(
            &root,
            &manifest.first,
            &first,
            &group::binding(&manifest.ids)?,
            pending,
            manifest.journal,
        );
        journal
            .preflight(&log, pending || create, true)
            .map_err(journal_error)?;
        // Also finish an interrupted intent/manifest rename before proceeding.
        lease.sync_all().map_err(preparation_error)?;
        if saved.is_none() {
            bootstrap.plan_data(create).map_err(journal_error)?;
            for ancestor in std::path::absolute(&root)
                .map_err(preparation_error)?
                .ancestors()
                .skip(1)
            {
                File::open(ancestor)
                    .and_then(|f| f.sync_all())
                    .map_err(preparation_error)?;
                cut("group-parent");
            }
            cut("group-parents");
            write_pending(&root, &manifest.bytes()?, false)?;
            bootstrap.pending = true;
        }
        if !has_log {
            let seed = group::initial_state(&mode, catalog.digest);
            check_allocation(&mut mode, seed, &bootstrap)?;
            fs::create_dir_all(root.join("databases")).map_err(preparation_error)?;
            lease.sync_all().map_err(preparation_error)?;
            cut("databases");
        }
        Ok(Self {
            root,
            mode,
            journal,
            catalog,
            bootstrap,
            members: sorted,
            lease,
            manifest,
        })
    }
}

impl RunningGroup {
    #[cfg(feature = "s3-sim")]
    pub fn rebuild_dirty(members: Vec<Member>, journal: StoragePlacement) -> Result<(u64, u64)> {
        let plan = Plan::acquire(members, journal, true)?;
        group::rebuild_dirty(
            plan.mode,
            &plan.journal,
            plan.catalog,
            &plan.root,
            plan.members,
            plan.manifest.ids,
            &plan.bootstrap,
        )
    }

    pub fn start(members: Vec<Member>, journal: StoragePlacement) -> Result<Self> {
        Self::start_inner(members, journal, false)
    }

    pub fn start_embedded(members: Vec<Member>, journal: StoragePlacement) -> Result<Self> {
        Self::start_inner(members, journal, true)
    }

    fn start_inner(
        members: Vec<Member>,
        journal: StoragePlacement,
        embedded: bool,
    ) -> Result<Self> {
        let Plan {
            root,
            mut mode,
            journal,
            catalog,
            bootstrap,
            members: sorted,
            lease,
            manifest,
        } = Plan::acquire(members, journal, false)?;
        let pending = bootstrap.pending;
        let has_log = root.join("log").try_exists().map_err(journal_error)?;
        let mut inspected = BTreeMap::new();
        let mut fresh = BTreeMap::new();
        for (&id, member) in &sorted {
            let path = member.path()?.0;
            let tables = member.config.native_tables()?;
            let directory = Directory::acquire(path, !has_log).map_err(data_error)?;
            let selected = directory.selected().map_err(data_error)?;
            let marked = directory.pending().map_err(data_error)?;
            let expected = manifest.member(id)?;
            match directory.creation().map_err(data_error)? {
                None if !selected && !has_log => {}
                Some(saved)
                    if saved.id == expected.id
                        && saved.settings == expected.settings
                        && (saved.journal == manifest.journal
                            || (marked && saved.journal.is_none())) => {}
                _ => {
                    return Err(corrupt(format!(
                        "journal database ID mismatch or foreign parent group for member {id}"
                    )))
                }
            }
            if !selected {
                if has_log || path.try_exists().map_err(journal_error)? {
                    return Err(corrupt("missing or unmanaged database in group bootstrap"));
                }
                bootstrap.plan_data(false).map_err(journal_error)?;
                directory
                    .check_unpublished(
                        0,
                        Some(&tables),
                        sto_rocksdb::BlockLayout::Default,
                        &member.placement,
                    )
                    .map_err(data_error)?;
                fresh.insert(id, (directory, expected));
                continue;
            }
            let data = if pending && !marked {
                Inspection::finishing_member(
                    directory,
                    0,
                    &member.placement,
                    &expected,
                    &root.join(PENDING),
                    &manifest.bytes()?,
                )
            } else if pending {
                Inspection::creating(directory, 0, true, &member.placement, expected.id)
            } else {
                Inspection::locked(directory, 0, true, &member.placement, None)
            }
            .map_err(data_error)?;
            let marked = data.check_bootstrap(Some(&tables)).map_err(data_error)?;
            if (!pending && marked) || (manifest.journal.is_none() && !marked) {
                return Err(corrupt("database marker inconsistent with group bootstrap"));
            }
            if data.evidence.database_id().map_err(data_error)? != expected.id {
                return Err(corrupt(format!(
                    "journal database ID mismatch for member {id}"
                )));
            }
            if !has_log {
                group::check_unbound(&bootstrap, &data, catalog.digest, id, &manifest.ids)?;
            }
            inspected.insert(id, data);
        }
        let checked = if has_log {
            Some(group::inspect(
                &mut mode,
                &journal,
                catalog,
                &manifest.ids,
                &inspected,
                &bootstrap,
            )?)
        } else {
            None
        };
        // Every member of this group has the same ordered journal.
        if embedded
            && matches!(mode, Mode::Local(_))
            && matches!(journal, JournalPlacement::Local)
            && checked.as_ref().is_none_or(|p| p.direct())
            && sorted
                .values()
                .all(|m| matches!(m.placement, StoragePlacement::Local))
        {
            for (directory, _) in fresh.values_mut() {
                directory.enable_local_journal();
            }
            for data in inspected.values_mut() {
                data.enable_local_journal();
            }
        }
        let publication = pending.then_some(Publication {
            root,
            record: manifest,
        });
        let network = Arc::new(Network::default());
        let applications = sorted
            .into_iter()
            .map(|(id, member)| {
                let tables = member.config.native_tables()?;
                let native = if let Some((directory, record)) = fresh.remove(&id) {
                    directory.create(record, 0, true, Some(&tables), member.placement.clone())
                } else {
                    inspected
                        .remove(&id)
                        .expect("all members inspected")
                        .reopen(Some(&tables))
                }
                .map_err(data_error)?;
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
            bootstrap,
            publication,
        )?;
        // Own the running host before starting any more threads. On startup
        // failure Drop stops the timer, host and all materializers.
        let mut group = Self {
            handles: applications
                .iter()
                .map(|(&id, app)| (id, app.handle.clone()))
                .collect(),
            collector: None,
            _lease: lease,
        };
        group.collector = Some(crate::log::history::Collector::start_members(
            applications
                .values()
                .map(|app| (&app.handle.store, &app.log)),
            Duration::from_secs(3600),
        )?);
        Ok(group)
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
        if let Some(collector) = &mut self.collector {
            collector.request_stop();
        }
        for handle in self.handles.values() {
            handle.store.shutdown();
        }
        for handle in self.handles.values() {
            handle.store.log.shutdown();
        }
        self.collector.take();
    }
}

#[cfg(test)]
#[test]
fn missing_private_group_path_is_storage_failure() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("gone");
    for seal in [false, true] {
        let error = write_pending(&missing, b"catalog", seal).unwrap_err();
        assert_eq!(error.code, ErrorCode::Fatal, "{error}");
    }
    // The same errno on a required manifest is evidence of damage.
    let error = Manifest::read(&missing.join("GROUP")).err().unwrap();
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
}
