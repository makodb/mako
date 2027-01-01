//! An ordinary open must authenticate both sides before the first writable
//! native open. The application and journal leases survive the handoff.
use super::{
    engine, storage, wire, Error, ErrorCode, Index, JournalPlacement, Mode, Position, Result,
};
use crate::application::{self, receipt_key, HISTORY_KEY};
use crate::history::{Retained, SavedHistory};
use mako_storage_api::PersistentApplication;
use raft_host::bootstrap_core::{self, Source};
use raft_host::{Bootstrap, Founding, JournalBinding, JournalInspection, PlannedJournal};
use std::{io, path::Path};
use sto_rocksdb::{
    recovery::{Creation, Directory, Evidence, Inspection},
    Placement,
};

pub(crate) fn corrupt(reason: impl ToString) -> Error {
    Error::new(ErrorCode::Corruption, reason.to_string())
}

pub(crate) fn journal_error(error: io::Error) -> Error {
    host_error(error.into())
}

pub(super) fn host_error(error: raft_host::HostError) -> Error {
    match error {
        raft_host::HostError::Corruption(reason) => corrupt(reason),
        raft_host::HostError::Busy(reason) => Error::new(ErrorCode::Busy, reason),
        raft_host::HostError::Storage(reason) => storage(reason),
        raft_host::HostError::Unavailable(reason) => Error::new(ErrorCode::Invalid, reason),
        _ => storage(error),
    }
}

pub(crate) fn setting_error(error: raft_host::HostError) -> Error {
    match error {
        raft_host::HostError::NotLeader => Error::new(ErrorCode::RouteChanged, "checkpoint setting requires the leader"),
        raft_host::HostError::Unknown | raft_host::HostError::Timeout =>
            Error::new(ErrorCode::Unknown, "checkpoint setting outcome unknown"),
        other => host_error(other),
    }
}

pub(super) fn application_error(error: Error) -> raft_host::HostError {
    match error.code {
        ErrorCode::Corruption => raft_host::HostError::Corruption(error.message),
        ErrorCode::Busy => raft_host::HostError::Busy(error.message),
        _ => raft_host::HostError::Storage(error.to_string()),
    }
}

pub(crate) fn data_error(error: sto_rocksdb::Error) -> Error {
    match error {
        sto_rocksdb::Error::Corruption(reason) => corrupt(reason),
        sto_rocksdb::Error::Busy(reason) => Error::new(ErrorCode::Busy, reason),
        sto_rocksdb::Error::InvalidState(_) => Error::new(ErrorCode::Invalid, error.to_string()),
        _ => storage(error),
    }
}

/// The only point where recovery needs to understand an applied entry's
/// storage representation. A compacted boundary can provide its proof here.
pub(super) fn receipt(data: &Evidence, index: u64) -> Result<(u64, [u8; 32])> {
    if index == 0 {
        return Ok((0, [0; 32]));
    }
    let stored = data.fingerprint(index).map_err(data_error)?;
    let key = receipt_key(index);
    let bytes = data
        .metadata(&key)
        .map_err(data_error)?
        .ok_or_else(|| corrupt("missing applied journal fingerprint"))?;
    let protocol: (u64, [u8; 32]) = wire::decode(&bytes).map_err(corrupt)?;
    if protocol != stored {
        return Err(corrupt("inconsistent applied journal fingerprints"));
    }
    Ok(stored)
}

/// Compare the common prefix of a composite checkpoint and its member.
/// Keep the per-entry representation here with the single-entry lookup.
pub(super) fn verify_overlap(data: &Evidence, frozen: &Evidence, image: &Index, id: u64,
    journal: &JournalInspection) -> Result<()> {
    let applied = data.position().map_err(data_error)?;
    if applied.index != 0 && applied.index < image.base {
        let head = Head::read(data)?;
        if !journal.replacing(id, head.position, head.digest)
            && !frozen.continues(applied, head.digest).map_err(data_error)? {
            return Err(corrupt(format!("database {id} journal checkpoint history mismatch")));
        }
    }
    for (&i, &expected) in image.fingerprints.range(..=applied.index) {
        if receipt(data, i)? != expected {
            return Err(corrupt(format!(
                "database {id} journal checkpoint history mismatch at {i}",
            )));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Head {
    pub position: Position,
    pub digest: [u8; 32],
    pub(super) history: SavedHistory,
}

impl Head {
    pub fn read(data: &Evidence) -> Result<Self> {
        let p = data.position().map_err(data_error)?;
        let position = Position {
            index: p.index,
            term: p.term,
        };
        let application = data
            .metadata(&[0])
            .map_err(data_error)?
            .map(|v| application::decode_head(&v).map(|head| head.0))
            .transpose()
            .map_err(corrupt)?
            .unwrap_or_default();
        if position != application.into() {
            return Err(corrupt("data and protocol applied positions disagree"));
        }
        let history = data
            .metadata(&[HISTORY_KEY])
            .map_err(data_error)?
            .map(|v| SavedHistory::decode(&v))
            .transpose()
            .map_err(corrupt)?;
        if !bootstrap_core::history_allowed(position.index, history.is_some()) {
            return Err(corrupt("history record without applied position"));
        }
        let history = history.unwrap_or_default();
        let base = data.receipt_base().map_err(data_error)?;
        // Reject malformed or missing interior receipts before a writable
        // open, even when a trailing data command authenticates the head.
        let mut reader = application::MetadataReader::default();
        data.visit_metadata(&mut |k, v| !k.starts_with(&[1]) || reader.visit(k, v))
            .map_err(data_error)?;
        reader.check_receipts(base, position.into()).map_err(corrupt)?;
        history.check(
            data.history_evidence().map_err(data_error)?,
            position,
            base,
            |index| receipt(data, index),
        )?;
        Self::at(position, history, |index| receipt(data, index))
    }

    fn at(position: Position, history: SavedHistory, lookup: impl FnOnce(u64) -> Result<(u64, [u8; 32])>) -> Result<Self> {
        let digest = if position == Position::default() {
            [0; 32]
        } else {
            let (term, digest) = lookup(position.index)?;
            if position.index == 0 || term == 0 || term != position.term {
                return Err(corrupt("applied journal fingerprint term mismatch"));
            }
            digest
        };
        Ok(Self { position, digest, history })
    }

    fn verify(
        self,
        journal: &JournalInspection,
        owner: u32,
        sync: bool,
        identity: &[u8],
        selected: Option<&Inspection>,
        previous: impl Fn(u64) -> Result<(u64, [u8; 32])>,
    ) -> Result<()> {
        // Inspect the immutable authority itself. A selected install-N-T
        // generation may have advanced or come from a different history.
        let frozen = journal.checkpoint().map(|(p, path)| {
            // A covered checkpoint supplies only the metadata family.
            // Authenticate the native file map and WAL before opening it,
            // then its metadata SSTs before accepting any evidence. A
            // restore or an exact-tip comparison has already checked its
            // inputs during paired inspection.
            if self.position.index > p.index {
                journal.verify_checkpoint_files(native_header).map_err(journal_error)?;
            }
            let image = checkpoint(path, owner, sync, p, identity, selected)?;
            if self.position.index > p.index {
                let tables = image.metadata_tables().map_err(data_error)?;
                journal.verify_checkpoint_files(|name| tables.contains(name))
                    .map_err(journal_error)?;
            }
            if image.initial_state_id().map_err(data_error)? != journal.initial_state() {
                return Err(corrupt("journal checkpoint baseline mismatch"));
            }
            if receipt(&image, p.index)? != (p.term, journal.prefix(p).map_err(journal_error)?) {
                return Err(corrupt("journal history mismatch at checkpoint boundary"));
            }
            Ok((p, image))
        }).transpose()?;
        if self.history.route.is_some() {
            return Err(corrupt("unexpected group history receipt"));
        }
        let cut = frozen.as_ref().map_or(0, |(p, _)| p.index);
        if let Some((p, image)) = &frozen {
            let saved = Head::read(image)?.history;
            if saved.route.is_some()
                || !crate::history::compatible(
                    self.position.index,
                    self.history.mark(),
                    p.index,
                    saved.mark(),
                )
                || (saved.mark() == self.history.mark() && self.history != saved)
            {
                return Err(corrupt("journal history mismatch at checkpoint cutoff"));
            }
        }
        if self.position.index > cut {
            // Find the last change in the authenticated suffix. A valid older
            // receipt is insufficient if a later setting was lost or replaced.
            let mut latest = None;
            for row in journal.commands(cut, self.position.index).map_err(journal_error)? {
                let (at, command) = row.map_err(journal_error)?;
                if command.data().is_some_and(|bytes| bytes.starts_with(Retained::TAG)) {
                    latest = Some(at);
                }
            }
            let matches = match latest {
                Some(at) => self.history.position == at
                    && self.history.digest == journal.prefix(at).map_err(journal_error)?,
                None => match &frozen {
                    Some((_, image)) => self.history == Head::read(image)?.history,
                    None => self.history == SavedHistory::default(),
                },
            };
            if !matches {
                return Err(corrupt("history settings disagree with journal receipt"));
            }
        }
        journal.verify_applied_receipts(
            self.position,
            |index| {
                if index == self.position.index {
                    Ok((self.position.term, self.digest))
                } else {
                    previous(index)
                }
            },
            |p| {
                let (_, image) = frozen.ok_or_else(|| corrupt("missing journal checkpoint"))?;
                Ok(move |index| {
                    if index != 0 && index < p.index {
                        let at = sto_rocksdb::Position { index, term: self.position.term };
                        if !journal.replacing(0, self.position, self.digest)
                            && !image.continues(at, self.digest).map_err(data_error)? {
                            return Err(corrupt("journal history mismatch before checkpoint"));
                        }
                        return Ok((at.term, self.digest));
                    }
                    receipt(&image, index)
                })
            },
            journal_error,
        )
    }
}

pub(super) fn checkpoint(
    path: &Path,
    owner: u32,
    sync: bool,
    p: Position,
    identity: &[u8],
    selected: Option<&Inspection>,
) -> Result<Evidence> {
    let position = sto_rocksdb::Position {
        index: p.index,
        term: p.term,
    };
    let data =
        Evidence::checkpoint(path, owner.into(), sync, position, true).map_err(data_error)?;
    if data.identity().map_err(data_error)?.as_deref() != Some(identity) {
        return Err(corrupt("journal checkpoint schema identity mismatch"));
    }
    let head = Head::read(&data)?;
    if let Some(selected) = selected {
        let live = &selected.evidence;
        if !crate::history::compatible(
            live.position().map_err(data_error)?.index,
            live.history_mark(),
            position.index,
            data.history_mark(),
        ) || (live.history_mark() == data.history_mark()
            && live.metadata(&[HISTORY_KEY]).map_err(data_error)?
                != data.metadata(&[HISTORY_KEY]).map_err(data_error)?)
        {
            return Err(corrupt("journal history mismatch at checkpoint cutoff"));
        }
        if live.position().map_err(data_error)? == position {
            if live.initial_state_id().map_err(data_error)? != data.initial_state_id().map_err(data_error)? {
                return Err(corrupt("wrong journal origin at checkpoint"));
            }
            live.verify_same_contents(&data).map_err(data_error)?;
        }
        if let Some(staged) = selected.staged(position).map_err(data_error)? {
            if staged.identity().map_err(data_error)?.as_deref() != Some(identity)
                || staged.initial_state_id().map_err(data_error)?
                    != data.initial_state_id().map_err(data_error)?
                || Head::read(&staged)? != head
                || staged.history_mark() != data.history_mark()
                || staged.metadata(&[HISTORY_KEY]).map_err(data_error)?
                    != data.metadata(&[HISTORY_KEY]).map_err(data_error)?
            {
                return Err(corrupt("staged checkpoint history mismatch"));
            }
            staged.verify_same_contents(&data).map_err(data_error)?;
        }
    }
    Ok(data)
}

pub(super) fn settings(mode: &Mode) -> (&Path, bool, bool) {
    match mode {
        Mode::Local(c) => (&c.directory, c.create, c.sync_writes),
        Mode::Raft(c) => (&c.directory, c.create, c.sync_writes),
    }
}

pub(super) fn inspect_journal(
    mode: &mut Mode,
    placement: &JournalPlacement,
    seed: [u8; 32],
    database: &[u8],
) -> Result<JournalInspection> {
    match mode {
        Mode::Local(c) => {
            c.initial_state = seed;
            JournalInspection::local(c, placement, database)
        }
        Mode::Raft(c) => {
            c.initial_state = seed;
            JournalInspection::replicated(c, placement, database)
        }
    }
    .map_err(journal_error)
}

/// Validate a private reservation against the published settings and IDs
/// before any application writer opens. Reserve repeats this under the log lock.
pub(crate) fn check_allocation(
    mode: &mut Mode,
    seed: [u8; 32],
    bootstrap: &Bootstrap,
) -> Result<()> {
    match mode {
        Mode::Local(c) => {
            c.initial_state = seed;
            JournalInspection::check_local_allocation(c, bootstrap)
        }
        Mode::Raft(c) => {
            c.initial_state = seed;
            JournalInspection::check_allocation(c, bootstrap)
        }
    }
    .map_err(journal_error)
}

/// The controller lease is handed to either the selected read handle or
/// the unpublished writer. There is no "empty" result without a lease.
pub(crate) enum Open {
    Fresh(Directory, Creation),
    Selected(Inspection, Option<Box<PlannedJournal>>),
}

impl Open {
    pub(crate) fn existing(self) -> Result<(Inspection, PlannedJournal)> {
        match self {
            Self::Selected(data, Some(journal)) => Ok((data, *journal)),
            _ => Err(storage(
                "enrollment requires an existing database and journal",
            )),
        }
    }

    pub(crate) fn database(
        self,
        owner: u32,
        sync: bool,
        tables: Option<&[sto_rocksdb::Table]>,
        placement: Placement,
    ) -> Result<(
        std::sync::Arc<sto_rocksdb::Database>,
        Option<JournalBinding>,
    )> {
        match self {
            Self::Selected(data, journal) => Ok((
                data.reopen(tables).map_err(data_error)?,
                journal.map(|plan| plan.into_binding()),
            )),
            Self::Fresh(directory, record) => Ok((
                directory
                    .create(record, owner.into(), sync, tables, placement)
                    .map_err(data_error)?,
                None,
            )),
        }
    }
}

pub(super) fn joining(mode: &Mode) -> bool {
    matches!(mode, Mode::Raft(c) if !c.peers.iter().any(|p| p.id == c.node))
}

pub(crate) fn founding(
    mode: &Mode,
    placement: &JournalPlacement,
    parent: &Path,
    identity: &[u8],
    group: Option<u64>,
) -> Result<Founding> {
    let config = match mode {
        Mode::Local(c) => &c.as_raft(),
        Mode::Raft(c) => c,
    };
    Founding::new(config, placement, parent, identity.to_vec(), group).map_err(journal_error)
}

// Anchor a relative journal at the locked data controller. A link to that
// controller alone cannot move the backup root to a different directory.
fn data_parent(path: &Path) -> Result<std::path::PathBuf> {
    let mut controller = sto_rocksdb::control_path(path);
    if controller.symlink_metadata().map_err(storage)?.is_symlink() {
        controller = controller.canonicalize().map_err(storage)?;
    }
    Ok(controller
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_owned())
}

/// Engine callers may supply an arbitrary application label. Persist the
/// actual logical schema as well, even for tables with identical log IDs.
pub(super) fn single_settings(
    owner: u32,
    schema: &super::Schema,
    identity: &[u8],
) -> Result<Vec<u8>> {
    use sha2::{Digest, Sha256};
    let label: [u8; 32] = Sha256::digest(identity).into();
    wire::encode(&(
        owner,
        schema.nodes,
        schema.per_shard,
        schema.table_specs(),
        label,
    ))
}

fn single(
    mode: &Mode,
    placement: &JournalPlacement,
    path: &Path,
    identity: &[u8],
    record: &Creation,
    pending: bool,
) -> Result<Bootstrap> {
    let saved = Founding::decode(&record.settings).map_err(journal_error)?;
    let root = data_parent(path)?;
    let request = founding(mode, placement, &root, identity, Some(saved.group))?;
    saved.check(&request, pending).map_err(journal_error)?;
    if !pending && record.journal.is_none() {
        return Err(corrupt("missing completed journal identity"));
    }
    Ok(Bootstrap::new(
        &root,
        &saved,
        &request,
        &record.id,
        pending,
        record.journal,
    ))
}

fn native_header(name: &str) -> bool {
    matches!(name, "STO-CHECKPOINT" | "CURRENT" | "IDENTITY")
        || name.starts_with("MANIFEST-") || name.ends_with(".log")
}

/// Inspect an existing journal as such. A pending marker is permission to
/// inspect a nonzero sequence, not permission to open a writer on it.
pub(super) fn inspect_pair(
    mode: &mut Mode,
    placement: &JournalPlacement,
    seed: [u8; 32],
    database: &[u8],
    bootstrap: &Bootstrap,
    applied: u64,
    selected: Option<&Inspection>,
) -> Result<PlannedJournal> {
    if bootstrap.pending {
        match mode {
            Mode::Local(c) => c.create = false,
            Mode::Raft(c) => c.create = false,
        }
    }
    let mut journal = inspect_journal(mode, placement, seed, database)?;
    // At the exact tip the single-store restore keeps CURRENT. Prove the
    // two row sets identical before skipping any file checks. Head::verify
    // still compares the complete metadata and history before opening.
    if let (Some(data), Some((cut, path))) = (selected, journal.checkpoint()) {
        let live = data.evidence.position().map_err(data_error)?;
        if cut.index == applied && cut.index == live.index && cut.term == live.term {
            journal.verify_checkpoint_files(native_header).map_err(journal_error)?;
            if let Some(rows) = data.evidence.linked_checkpoint_rows(path) {
                journal.verify_materialized_tip(cut, &rows).map_err(journal_error)?;
            }
        }
    }
    journal.plan_open(bootstrap, database, applied).map_err(journal_error)
}

pub(crate) enum Request<'a> {
    Startup(&'a mut Mode),
    Enrollment(&'a mut Mode),
}

pub(crate) fn inspect(
    request: Request<'_>,
    placement: &JournalPlacement,
    path: &Path,
    data_placement: &Placement,
    owner: u32,
    schema: &super::Schema,
    identity: &[u8],
) -> Result<Open> {
    let enrollment = matches!(request, Request::Enrollment(_));
    let mode = match request {
        Request::Startup(mode) | Request::Enrollment(mode) => mode,
    };
    let (root, create, sync) = settings(mode);
    let controller = sto_rocksdb::control_path(path);
    // A preliminary journal probe can only deny creation. Repeat admission
    // with the data lease held, including the case of no selected data.
    let may_create = create && !root.try_exists().map_err(storage)?;
    if !may_create && !controller.try_exists().map_err(storage)? {
        return Err(corrupt(
            "journal authority has no matching Mako data; restore data and log together",
        ));
    }
    // Reject an unmanaged native seed without creating a controller or
    // LOCK. Repeat the check below under the lease in case the path changed.
    if may_create
        && joining(mode)
        && !controller.join("CURRENT").try_exists().map_err(storage)?
        && path.join("CURRENT").try_exists().map_err(storage)?
    {
        return Err(Error::new(
            ErrorCode::Invalid,
            "new learner cannot adopt existing rows",
        ));
    }
    #[cfg(all(test, feature = "rocksdb-engine"))]
    super::startup::before_data_lock();
    let _parent = crate::node::standalone_lease(path, may_create)?;
    let directory = Directory::acquire(path, may_create).map_err(data_error)?;
    let application = single_settings(owner, schema, identity)?;
    let pending = directory.pending().map_err(data_error)?;
    let selected = directory.selected().map_err(data_error)?;
    let existing = root.try_exists().map_err(storage)?;
    let record = directory.creation().map_err(data_error)?;
    if enrollment && (pending || !selected || !existing) {
        return Err(corrupt(
            "enrollment requires a completed database and journal",
        ));
    }
    let source = bootstrap_core::data_source(selected, pending, record.is_some(), create, existing);
    if source == Source::Refuse {
        return Err(corrupt(
            "journal authority has no matching Mako data; restore data and log together",
        ));
    }
    if source == Source::Prepare {
        JournalInspection::require_no_allocation(root).map_err(journal_error)?;
        if joining(mode) && path.join("CURRENT").try_exists().map_err(storage)? {
            return Err(Error::new(ErrorCode::Invalid, "new learner cannot adopt existing rows"));
        }
        let record = match record {
            Some(record) => {
                let bootstrap = single(mode, placement, path, &application, &record, true)?;
                bootstrap.plan_data(create).map_err(journal_error)?;
                record
            }
            None => {
                let root = data_parent(path)?;
                let first = founding(mode, placement, &root, &application, None)?;
                let record =
                    Creation::new(first.encode().map_err(journal_error)?).map_err(data_error)?;
                Bootstrap::new(&root, &first, &first, &record.id, false, None)
                    .plan_data(create)
                    .map_err(journal_error)?;
                record
            }
        };
        placement
            .preflight(root, true, sync)
            .map_err(journal_error)?;
        return Ok(Open::Fresh(directory, record));
    }
    let record =
        record.ok_or_else(|| corrupt("missing database creation mode or journal identity"))?;
    if let (true, Mode::Raft(config)) = (enrollment, &mut *mode) {
        if config.peers.is_empty() {
            config.peers = Founding::decode(&record.settings)
                .map_err(journal_error)?
                .first_voters()
                .to_vec();
        }
    }
    let bootstrap = single(mode, placement, path, &application, &record, pending)?;
    placement
        .preflight(settings(mode).0, create || pending, sync)
        .map_err(journal_error)?;
    let data = if pending {
        Inspection::creating(directory, owner.into(), sync, data_placement, record.id)
    } else {
        Inspection::locked(directory, owner.into(), sync, data_placement, None)
    }
    .map_err(data_error)?;
    let view = &data.evidence;
    let id = view.database_id().map_err(data_error)?;
    if id != record.id {
        return Err(corrupt("journal database ID mismatch with creation record"));
    }
    let head = Head::read(view)?;
    if joining(mode)
        && head.position.index == 0
        && (view.initial_state_id().map_err(data_error)? != [0; 32]
            || view.has_rows().map_err(data_error)?)
    {
        return Err(Error::new(
            ErrorCode::Invalid,
            "new learner must start empty",
        ));
    }
    if view.pending_import().map_err(data_error)?.is_some() {
        return Err(corrupt(
            "incomplete initial import needs its original source",
        ));
    }
    let saved = view.identity().map_err(data_error)?;
    let journal = match bootstrap_core::journal_source(
        existing,
        pending,
        head.position.index,
        saved.as_deref(),
        identity,
    ) {
        None => return Err(corrupt("distributed schema identity mismatch")),
        Some(Source::Refuse) => return Err(corrupt("established or applied data without its journal authority")),
        Some(Source::Inspect) => {
            let seed = view.initial_state_id().map_err(data_error)?;
            let journal = inspect_pair(mode, placement, seed, &id, &bootstrap, head.position.index, Some(&data))?;
            head.verify(&journal, owner, sync, identity, Some(&data), |i| {
                receipt(view, i)
            })?;
            Some(Box::new(journal))
        }
        Some(Source::Prepare) => {
            bootstrap
                .require_new_journal(&id, head.position.index)
                .map_err(journal_error)?;
            if record.journal.is_some() {
                return Err(corrupt("data without its journal authority"));
            }
            check_allocation(
                mode,
                view.initial_state_id().map_err(data_error)?,
                &bootstrap,
            )?;
            None
        }
    };
    Ok(Open::Selected(data, journal))
}

pub(super) fn require_empty(application: &dyn PersistentApplication) -> Result<()> {
    if application.initial_state_id().map_err(engine)? != [0; 32]
        || application.has_rows().map_err(engine)?
        || application.pending_import().map_err(engine)?.is_some()
    {
        return Err(Error::new(
            ErrorCode::Invalid,
            "new learner must start empty",
        ));
    }
    Ok(())
}

/// Lower-level engine callers can supply a backing they have already opened.
/// Verify it before binding a schema, bootstrapping, replaying, or opening the
/// journal for writing. Production nodes transfer their earlier inspection.
pub(super) fn bind(
    mode: &mut Mode,
    placement: &JournalPlacement,
    checked: Option<JournalBinding>,
    application: &std::sync::Arc<dyn PersistentApplication>,
    store: &super::Store,
    schema: &super::Schema,
    identity: &[u8],
) -> Result<JournalBinding> {
    let owner = store.owner;
    let id = application.database_id().map_err(engine)?;
    if joining(mode) && application.position().map_err(engine)?.index == 0 {
        require_empty(&**application)?;
    }
    if let Some(binding) = checked {
        if binding.database() != id {
            return Err(corrupt("journal database ID changed during open"));
        }
        return Ok(binding);
    }
    let (root, create, sync) = settings(mode);
    let pending = application.bootstrap_pending().map_err(engine)?;
    let path = application.data_path();
    let _parent = crate::node::standalone_lease(path, false)?;
    let intent = single_settings(owner, schema, identity)?;
    let mut record = Creation::load(&sto_rocksdb::control_path(path))
        .map_err(data_error)?
        .ok_or_else(|| corrupt("missing database creation record"))?;
    if record.id != id {
        return Err(corrupt("journal database ID mismatch with creation record"));
    }
    let existing = root.try_exists().map_err(storage)?;
    let unbound = record.settings.is_empty() && pending && !existing;
    if unbound && !create {
        return Err(corrupt("unbound data requires explicit journal creation"));
    }
    if unbound {
        let parent = data_parent(path)?;
        let first = founding(mode, placement, &parent, &intent, None)?;
        Bootstrap::new(&parent, &first, &first, &id, false, None)
            .plan_data(create)
            .map_err(journal_error)?;
        record.settings = first.encode().map_err(journal_error)?;
    }
    let bootstrap = single(mode, placement, path, &intent, &record, pending)?;
    placement
        .preflight(root, create || pending, sync)
        .map_err(journal_error)?;
    let p = application.position().map_err(engine)?;
    if !existing {
        if p != Default::default() || record.journal.is_some() {
            return Err(corrupt("applied data without its journal"));
        }
        let plan =
            JournalBinding::plan_create(&bootstrap, root, &id, p.index).map_err(journal_error)?;
        check_allocation(
            mode,
            application.initial_state_id().map_err(engine)?,
            &bootstrap,
        )?;
        if unbound {
            application
                .bind_creation(&record.settings)
                .map_err(engine)?;
        }
        return Ok(plan);
    }
    let seed = application.initial_state_id().map_err(engine)?;
    let journal = inspect_pair(mode, placement, seed, &id, &bootstrap, p.index, None)?;
    // A named founding voter also uses the direct driver until the first add.
    let direct = match mode {
        Mode::Local(_) => true,
        Mode::Raft(c) => c.group == 0 && c.namespace.is_some(),
    };
    let index = Index::from_live(
        application,
        p,
        owner,
        sync,
        schema.nodes == 1 && !store.migration,
        direct.then_some(1),
    )?;
    index.check_history(application.history_evidence().map_err(engine)?)?;
    let lookup = |index_number| {
        index
            .fingerprint(index_number)?
            .ok_or_else(|| corrupt("missing applied journal fingerprint"))
    };
    let head = Head::at(index.position.into(), index.history, lookup)?;
    head.verify(&journal, owner, sync, identity, None, lookup)?;
    Ok(journal.into_binding())
}
