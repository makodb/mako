//! One host and commit order. A command advances exactly one application's
//! dense history. The first member records control entries without row effects.
use super::*;
use crate::node::group::Publication;
use ownership::{corrupt, data_error, journal_error};
use raft_host::{Bootstrap, HostError, JournalBinding, PlannedJournal};
use sto_rocksdb::recovery::Inspection;

mod checkpoint;

pub(crate) const TAG: &[u8; 8] = b"MAKOGRP1";
pub(super) const HEADER: usize = TAG.len() + 8;

pub(crate) fn envelope(id: u64, command: &[u8]) -> Vec<u8> {
    [TAG.as_slice(), &id.to_be_bytes(), command].concat()
}

pub(crate) fn decode(bytes: &[u8]) -> std::result::Result<(u64, &[u8]), String> {
    let (id, body) = bytes
        .strip_prefix(TAG)
        .and_then(|rest| rest.split_first_chunk::<8>())
        .ok_or("invalid database command envelope")?;
    Ok((u64::from_be_bytes(*id), body))
}

/// Each ordered entry has one durable receipt. Host-only entries use the
/// lowest logical member ID, which is fixed by the replicated catalog.
fn route<'a>(
    entry: OrderedEntry<'a>,
    first: Option<&u64>,
) -> std::result::Result<(u64, Option<&'a [u8]>), String> {
    match entry.data() {
        Some(bytes) => decode(bytes).map(|(id, body)| (id, Some(body))),
        None => Ok((*first.ok_or("empty database group")?, None)),
    }
}

struct Cursor {
    position: Position,
    local: BTreeMap<u64, Position>,
    recovering: bool,
}
struct Machine {
    states: BTreeMap<u64, Arc<State>>,
    catalog: [u8; 32],
    cursor: Mutex<Cursor>,
    publication: Mutex<Option<(Publication, DatabaseIds)>>,
}

impl StateMachine for Machine {
    fn bind_local_journal(
        &self,
        sync: raft_host::SyncJournal,
    ) -> std::result::Result<bool, HostError> {
        let mut bound = None;
        for state in self.states.values() {
            let current = state.bind_local_journal(sync.clone())?;
            if bound.replace(current).is_some_and(|old| old != current) {
                return Err(HostError::Storage(
                    "inconsistent group journal binding".into(),
                ));
            }
        }
        Ok(bound == Some(true))
    }

    fn flush_local(&self, retire: bool) -> std::result::Result<(), HostError> {
        for state in self.states.values() {
            state.flush_local(retire)?;
        }
        Ok(())
    }

    fn complete_bootstrap(&self, journal: [u8; 32]) -> std::result::Result<(), HostError> {
        let (mut publication, ids) = self
            .publication
            .lock()
            .take()
            .ok_or_else(|| HostError::Corruption("missing group bootstrap intent".into()))?;
        // Finish the first control receipt even for accelerated members.
        // A sealed intent can then only require marker removals.
        for state in self.states.values() {
            state.flush().map_err(ownership::application_error)?;
        }
        publication
            .seal(&ids, journal)
            .map_err(ownership::application_error)?;
        for state in self.states.values() {
            state
                .persistent
                .complete_bootstrap(journal)
                .map_err(engine)
                .map_err(ownership::application_error)?;
        }
        publication.finish().map_err(ownership::application_error)
    }

    fn applied_position(&self) -> std::result::Result<Position, String> {
        Ok(self.cursor.lock().position)
    }

    fn verify_recovered(&self, committed: Position) -> std::result::Result<(), String> {
        let mut cursor = self.cursor.lock();
        if cursor.position != committed {
            return Err("group replay incomplete".into());
        }
        for (&id, state) in &self.states {
            if state.applied_position()? != cursor.local[&id] {
                return Err(format!("database {id} exceeds committed history"));
            }
        }
        cursor.recovering = false;
        Ok(())
    }

    fn apply(&self, p: Position, bytes: Option<&[u8]>) -> std::result::Result<(), String> {
        self.apply_ordered(p, OrderedEntry::local(bytes))
            .map_err(|e| e.to_string())
    }

    fn apply_ordered(
        &self,
        p: Position,
        entry: OrderedEntry<'_>,
    ) -> std::result::Result<(), HostError> {
        let mut cursor = self.cursor.lock();
        if cursor.position.index.checked_add(1) != Some(p.index)
            || p.term == 0
            || p.term < cursor.position.term
        {
            return Err(HostError::Corruption("invalid group log position".into()));
        }
        {
            let (id, body) =
                route(entry, self.states.keys().next()).map_err(HostError::Corruption)?;
            let state = self
                .states
                .get(&id)
                .ok_or_else(|| HostError::Corruption("unknown database in group log".into()))?;
            let local = Position {
                index: cursor.local[&id]
                    .index
                    .checked_add(1)
                    .ok_or_else(|| HostError::Corruption("database index exhausted".into()))?,
                term: p.term,
            };
            // A crash can leave each working image a different distance ahead
            // of the last checkpoint. Authenticate the overlap without applying
            // earlier transaction transitions to newer metadata.
            let present = if cursor.recovering {
                let index = state.index.lock();
                if local.index <= index.position.index {
                    let digest = index
                        .ordered_fingerprint(local.into(), p, entry)
                        .map_err(|e| HostError::Corruption(e.to_string()))?;
                    if index.fingerprint(local.index).map_err(ownership::application_error)? != Some((local.term, digest)) {
                        return Err(HostError::Corruption(format!(
                            "database {id} diverges from group log"
                        )));
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if !present {
                state
                    .apply_payload(local, p, entry, body, Some(id))
                    .map_err(ownership::application_error)?;
            }
            cursor.local.insert(id, local);
        }
        cursor.position = p;
        Ok(())
    }

    fn restore_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), HostError> {
        // install inspects every member under the cursor lock before the
        // first publication. Retain the writer-side check in State::publish.
        self.install(path, p).map_err(ownership::application_error)
    }

    fn create_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.capture(path, p)
    }
    fn seal_checkpoint(&self, path: &Path, p: Position, _shared: [u8; 32]) -> std::result::Result<(), String> {
        // The host seals the shared log. Each database has its own dense
        // sequence of routed entries and a separate prefix in the catalog.
        self.for_cut(path, p, |state, directory, at, prefix| state.seal_checkpoint(directory, at, prefix))
    }
    fn validate_frozen(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.validate_capture(path, p)
    }
    fn install_keys(&self) -> std::result::Result<Vec<[u8; 32]>, String> {
        self.states.iter().filter_map(|(&id, state)| state.install_key(id).transpose()).collect()
    }
    fn checkpoint_committed(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.for_cut(path, p, |state, directory, at, _| state.checkpoint_committed(directory, at))
    }
    fn validate_origin(
        &self, _: &Path, _: Position, origin: [u8; 32], _shared: [u8; 32],
    ) -> std::result::Result<(), String> {
        if origin != self.catalog {
            return Err("group checkpoint origin differs from the local catalog".into());
        }
        Ok(())
    }
    fn validate_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.validate(path, p).map_err(|e| e.to_string())
    }
    fn publish_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.install(path, p).map_err(|e| e.to_string())
    }
}

pub(crate) struct Application {
    pub log: Arc<Log<Mode>>,
    pub handle: crate::node::Handle,
    pub persistent: Arc<dyn mako_storage_api::PersistentApplication>,
}

pub(crate) fn journal_identity(root: &Path) -> Result<[u8; 32]> {
    rebuild::journal_identity(&root.join("log"))
}

/// This vector is private to one replica. The consensus catalog and commands
/// use only the stable logical member IDs.
pub(crate) type DatabaseIds = BTreeMap<u64, [u8; 32]>;

#[derive(Clone, Copy)]
pub(crate) struct Catalog {
    pub group: u64,
    pub digest: [u8; 32],
}

pub(crate) fn binding(ids: &DatabaseIds) -> Result<Vec<u8>> {
    wire::encode(&(TAG, ids))
}

pub(crate) fn initial_state(mode: &Mode, catalog: [u8; 32]) -> [u8; 32] {
    if ownership::joining(mode) {
        [0; 32]
    } else {
        catalog
    }
}

/// Before a journal exists, every selected member must still be at zero
/// and must belong to the catalog in the durable creation intent.
pub(crate) fn check_unbound(
    bootstrap: &Bootstrap,
    data: &Inspection,
    catalog: [u8; 32],
    id: u64,
    ids: &DatabaseIds,
) -> Result<()> {
    let view = &data.evidence;
    let expected = wire::encode(&(TAG, catalog, id))?;
    if view
        .identity()
        .map_err(data_error)?
        .is_some_and(|v| v != expected)
        || view.initial_state_id().map_err(data_error)? != [0; 32]
        || view.has_rows().map_err(data_error)?
        || view.pending_import().map_err(data_error)?.is_some()
    {
        return Err(corrupt(format!("database {id} group identity mismatch")));
    }
    if !data.bootstrap_pending().map_err(data_error)? {
        return Err(corrupt("missing group member creation marker"));
    }
    bootstrap
        .require_new_journal(&binding(ids)?, ownership::Head::read(view)?.position.index)
        .map_err(journal_error)
}

pub(crate) fn inspect(
    mode: &mut Mode,
    placement: &JournalPlacement,
    Catalog {
        group,
        digest: catalog,
    }: Catalog,
    ids: &DatabaseIds,
    data: &BTreeMap<u64, Inspection>,
    bootstrap: &Bootstrap,
) -> Result<PlannedJournal> {
    let mut applied = BTreeMap::new();
    for (&id, db) in data {
        let view = &db.evidence;
        if ids.get(&id) != Some(&view.database_id().map_err(data_error)?) {
            return Err(corrupt(format!(
                "journal database ID mismatch for member {id}"
            )));
        }
        if view.identity().map_err(data_error)? != Some(wire::encode(&(TAG, catalog, id))?)
            || view.initial_state_id().map_err(data_error)? != [0; 32]
        {
            return Err(corrupt(format!("database {id} group identity mismatch")));
        }
        let head = ownership::Head::read(view)?;
        if view.pending_import().map_err(data_error)?.is_some()
            || (head.position.index == 0 && view.has_rows().map_err(data_error)?)
        {
            return Err(corrupt(format!(
                "database {id} has rows before its first log position"
            )));
        }
        applied.insert(id, head);
    }
    // The catalog is a schema commitment, not evidence of existing rows.
    // An empty group learner can stop on either side of its first image.
    let blank = ownership::joining(mode) && applied.values().all(|h| h.position.index == 0);
    let seed = if blank { [0; 32] } else { catalog };
    // Only the lowest member records the initial no-op. Verify the exact
    // routed positions and receipts for every member below, even during resume.
    let position = applied
        .values()
        .map(|h| h.position.index)
        .max()
        .unwrap_or(0);
    let log = ownership::inspect_pair(mode, placement, seed, &binding(ids)?, bootstrap, position, None)?;
    if log.group() != group {
        return Err(corrupt("group ID differs from journal"));
    }
    if log.initial_state() != catalog
        && !(blank && log.initial_state() == [0; 32] && log.committed_index() == 0)
    {
        return Err(corrupt("group journal catalog mismatch"));
    }
    let mut local: BTreeMap<_, _> = ids.keys().map(|&id| (id, Position::default())).collect();
    let mut first = 1;
    if let Some((p, directory)) = log.checkpoint() {
        // The shared cursor is restored from the catalog. A high position
        // in one member cannot tell us which siblings still need an install.
        log.verify_checkpoint().map_err(journal_error)?;
        checkpoint::inspect_cut(directory, p, catalog, data, &mut local, &log)?;
        first = p
            .index
            .checked_add(1)
            .ok_or_else(|| corrupt("group checkpoint overflow"))?;
    }
    // Each application advances independently. Check the entire overlap
    // before replaying even the first missing command for any sibling.
    for row in log.commands(first - 1, log.committed_index()).map_err(journal_error)? {
        let (p, command) = row.map_err(journal_error)?;
        let index = p.index;
        let entry = command.ordered().map_err(journal_error)?;
        let (id, body) = route(entry, ids.keys().next()).map_err(corrupt)?;
        let pos = local
            .get_mut(&id)
            .ok_or_else(|| corrupt("unknown database in journal"))?;
        pos.index = pos
            .index
            .checked_add(1)
            .ok_or_else(|| corrupt("database index overflow"))?;
        pos.term = p.term;
        if let Some(head) = applied.get(&id).filter(|h| pos.index <= h.position.index) {
            // The immutable checkpoint checked the earlier commands. In
            // the overlap there must be no newer change than the saved one,
            // including settings-only commands that did not move the floor.
            let saved = head.history;
            let change = body.is_some_and(|b| b.starts_with(crate::history::Retained::TAG));
            if !sto_rocksdb::history::latest_change(
                saved.position.index,
                pos.index,
                change,
                saved.route == Some((id, index)),
            ) {
                return Err(corrupt(format!("database {id} history command mismatch")));
            }
            let evidence = &data[&id].evidence;
            let previous = ownership::receipt(evidence, pos.index - 1)?.1;
            if ownership::receipt(evidence, pos.index)? != (p.term, entry.fingerprint(p, previous))
            {
                return Err(corrupt(format!(
                    "database {id} journal history mismatch at {}",
                    pos.index
                )));
            }
        }
    }
    for (id, head) in applied {
        if !head.history.belongs_to(id, log.committed_index()) {
            return Err(corrupt(format!(
                "database {id} history receipt outside its log"
            )));
        }
        if head.position.index > local[&id].index {
            return Err(corrupt(format!(
                "journal behind applied data for database {id}"
            )));
        }
    }
    Ok(log)
}

fn prepare(
    direct: bool,
    catalog: [u8; 32],
    applications: &BTreeMap<u64, Application>,
    publication: Option<(Publication, DatabaseIds)>,
) -> Result<Arc<Machine>> {
    let mut states = BTreeMap::new();
    let fault = Arc::new(AtomicBool::new(false));
    for (&id, app) in applications {
        if !app.persistent.durable() {
            return Err(storage("database groups require synchronous storage"));
        }
        if app.persistent.initial_state_id().map_err(engine)? != [0; 32]
            || (app.persistent.position().map_err(engine)?.index == 0
                && app.persistent.has_rows().map_err(engine)?)
        {
            return Err(storage("database groups cannot adopt preloaded data"));
        }
        let state = State::prepare(
            &app.handle.store,
            app.handle.schema.clone(),
            wire::encode(&(TAG, catalog, id))?,
            app.persistent.clone(),
            MaterializationOptions::default(),
            Load { allow_import: false, direct },
            fault.clone(),
        )?;
        states.insert(id, state);
    }
    Ok(Arc::new(Machine {
        catalog,
        publication: Mutex::new(publication),
        cursor: Mutex::new(Cursor {
            position: Position::default(),
            local: states.keys().map(|&id| (id, Position::default())).collect(),
            recovering: true,
        }),
        states,
    }))
}

pub(crate) fn start(
    config: Mode,
    journal: &JournalPlacement,
    catalog: [u8; 32],
    applications: &BTreeMap<u64, Application>,
    checked: Option<PlannedJournal>,
    bootstrap: Bootstrap,
    publication: Option<Publication>,
) -> Result<()> {
    let ids = applications
        .iter()
        .map(|(&id, app)| Ok((id, app.persistent.database_id().map_err(engine)?)))
        .collect::<Result<DatabaseIds>>()?;
    let expected = binding(&ids)?;
    let seed = if checked.is_none() {
        initial_state(&config, catalog)
    } else {
        catalog
    };
    let binding = match checked {
        None => {
            for app in applications.values() {
                let data = &app.persistent;
                if !data.bootstrap_pending().map_err(engine)? {
                    return Err(corrupt("missing group member creation marker"));
                }
                bootstrap
                    .require_new_journal(&expected, data.position().map_err(engine)?.index)
                    .map_err(journal_error)?;
            }
            JournalBinding::plan_create(&bootstrap, ownership::settings(&config).0, &expected, 0)
                .map_err(journal_error)?
        }
        Some(checked) => {
            let plan = checked.into_binding();
            if plan.database() != expected {
                return Err(corrupt("group journal database IDs changed during open"));
            }
            plan
        }
    };
    let machine = prepare(binding.direct(), catalog, applications, publication.map(|p| (p, ids)))?;
    let (host, group) = Driver::start(config, seed, machine.clone(), journal, binding)?;
    let result = applications.iter().try_for_each(|(&id, app)| {
        if let Some(raft) = host.raft() {
            app.handle
                .store
                .raft
                .set(raft.clone())
                .map_err(|_| storage("Raft control already attached"))?;
        } else {
            app.handle.store.local.set(app.log.clone())
                .map_err(|_| storage("singleton control already attached"))?;
        }
        let state = machine.states[&id].clone();
        let flusher = state
            .accelerated
            .then(|| materialization::Flusher::start(&state))
            .transpose()?;
        app.log
            .binding
            .set(Binding {
                host: host.clone(),
                state,
                group,
                scope: Scope::Database(id),
                flusher: Mutex::new(flusher),
                expiry: Mutex::new(None),
            })
            .map_err(|_| storage("database log already started"))
    }).and_then(|()| {
        // Driver::start seals every member and publishes GROUP before
        // any expiry work can acquire a binding to the shared journal.
        for app in applications.values() {
            app.log.recover_local(&app.handle.store, &app.handle.network)?;
        }
        let timer = session::Timer::start(applications.values().map(|app| &app.handle.store.log))?;
        for app in applications.values() {
            let binding = app.log.binding.get().expect("all group members bound");
            *binding.expiry.lock() = Some(timer.clone());
        }
        Ok(())
    });
    if result.is_err() {
        host.shutdown();
        for app in applications.values() {
            app.log.shutdown();
        }
    }
    result
}

/// Restore from the original stopped journal only. Groups start empty, so
/// replay from zero is sufficient when no checkpoint has been published.
/// No driver, election or client admission is started in the staging area.
#[cfg(feature = "s3-sim")]
pub(crate) fn rebuild_dirty(
    mut config: Mode,
    journal: &JournalPlacement,
    catalog: Catalog,
    root: &Path,
    members: BTreeMap<u64, crate::node::group::Member>,
    ids: DatabaseIds,
    bootstrap: &Bootstrap,
) -> Result<(u64, u64)> {
    use crate::node::{group::StoragePlacement, EngineConfig};
    use raft_host::offline;
    // A dirty writer cannot be opened. Use the IDs pinned by GROUP for
    // those members and verify all still-readable siblings under their locks.
    let mut dirty = BTreeMap::new();
    let mut clean = BTreeMap::new();
    for (&id, member) in &members {
        let path = root.join("databases").join(id.to_string());
        if let StoragePlacement::Simulation(base) = &member.placement {
            if let Some(locked) =
                sto_rocksdb::DirtyGeneration::lock(&path, base).map_err(data_error)?
            {
                dirty.insert(id, locked);
                continue;
            }
        }
        clean.insert(
            id,
            Inspection::open(&path, 0, true, &member.placement).map_err(data_error)?,
        );
    }
    if dirty.is_empty() {
        return Err(storage("no dirty simulated database generations"));
    }
    let checked = inspect(
        &mut config,
        &journal.existing_only(),
        catalog,
        &ids,
        &clean,
        bootstrap,
    )?;
    let mode = match config {
        Mode::Local(c) => offline::Mode::Local(c),
        Mode::Raft(c) => offline::Mode::Replicated(c),
    };
    let log = offline::Log::open_bound(mode, journal, Some(checked.into_inspection()))
        .map_err(journal_error)?;

    let stage = rebuild::Stage::new(root)?;
    let network = Arc::new(crate::rpc::Network::default());
    let mut applications = BTreeMap::new();
    for (id, mut member) in members {
        member.config.engine = EngineConfig::RocksDb {
            directory: stage.0.join(id.to_string()),
            masstree: false,
            history: Default::default(),
        };
        member.placement = StoragePlacement::Local;
        let db = sto_rocksdb::Database::create_for_rebuild(
            &stage.0.join(id.to_string()),
            0,
            Some(&member.config.native_tables()?),
            ids[&id],
        )
        .map_err(data_error)?;
        applications.insert(
            id,
            member.open(network.clone(), &JournalPlacement::Local, db)?,
        );
    }
    let machine = prepare(true, catalog.digest, &applications, None)?;
    let committed = log.recover(&*machine).map_err(ownership::host_error)?;
    // Authenticate the whole reconstructed cut before touching any selector.
    // Keep the log locked until the final replacement has been published.
    let cut = stage.0.join("verified");
    machine.capture(&cut, committed).map_err(storage)?;
    machine.validate(&cut, committed)?;
    for (id, locked) in dirty {
        let p = machine.states[&id].position()?;
        locked
            .replace(
                &checkpoint::image(&cut, id),
                sto_rocksdb::Position {
                    index: p.index,
                    term: p.term,
                },
            )
            .map_err(data_error)?;
    }
    Ok((committed.index, committed.term))
}
