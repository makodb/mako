//! An ordinary open must authenticate both sides before the first writable
//! native open. The application and journal leases survive the handoff.
use super::{
    engine, storage, wire, Error, ErrorCode, Index, JournalPlacement, Mode, Position, Result,
};
use crate::application::{self, receipt_key};
use mako_storage_api::PersistentApplication;
use raft_host::{
    bootstrap_core::{decide, Disk, Step},
    JournalBinding, JournalInspection,
};
use std::{io, path::Path};
use sto_rocksdb::{
    recovery::{Evidence, Inspection},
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
        Self::at(position, |index| receipt(data, index))
    }

    fn at(position: Position, lookup: impl FnOnce(u64) -> Result<(u64, [u8; 32])>) -> Result<Self> {
        let digest = if position == Position::default() {
            [0; 32]
        } else {
            let (term, digest) = lookup(position.index)?;
            if position.index == 0 || term == 0 || term != position.term {
                return Err(corrupt("applied journal fingerprint term mismatch"));
            }
            digest
        };
        Ok(Self { position, digest })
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
        journal.verify_applied(
            self.position,
            |index| {
                if index == self.position.index {
                    Ok((self.position.term, self.digest))
                } else {
                    previous(index)
                }
            },
            |p, path| {
                let image = checkpoint(path, owner, sync, p, identity, selected)?;
                if image.initial_state_id().map_err(data_error)? != journal.initial_state() {
                    return Err(corrupt("journal checkpoint baseline mismatch"));
                }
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
    if let Some(selected) = selected {
        if let Some(staged) = selected.staged(position).map_err(data_error)? {
            if staged.identity().map_err(data_error)?.as_deref() != Some(identity)
                || staged.initial_state_id().map_err(data_error)?
                    != data.initial_state_id().map_err(data_error)?
                || Head::read(&staged)? != Head::read(&data)?
            {
                return Err(corrupt("staged checkpoint history mismatch"));
            }
        }
    }
    Ok(data)
}

fn settings(mode: &Mode) -> (&Path, bool, bool) {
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

#[derive(Default)]
pub(crate) struct Open {
    pub data: Option<Inspection>,
    pub journal: Option<JournalInspection>,
}

pub(super) fn joining(mode: &Mode) -> bool {
    matches!(mode, Mode::Raft(c) if !c.peers.iter().any(|p| p.id == c.node))
}

pub(super) fn direct(mode: &Mode) -> bool {
    matches!(mode, Mode::Local(_))
        || matches!(mode, Mode::Raft(c) if c.group == 0 && c.namespace.is_some())
}

/// Inspect an existing journal as such. A pending marker is permission to
/// *inspect* a nonzero sequence, not permission to open a writer on it.
pub(super) fn inspect_pair(
    mode: &mut Mode,
    placement: &JournalPlacement,
    seed: [u8; 32],
    database: &[u8],
    pending: bool,
    applied: u64,
) -> Result<JournalInspection> {
    if pending {
        match mode {
            Mode::Local(c) => c.create = false,
            Mode::Raft(c) => c.create = false,
        }
    }
    let mut journal = inspect_journal(mode, placement, seed, database)?;
    journal
        .plan_open(pending, database, applied, direct(mode))
        .map_err(journal_error)?;
    Ok(journal)
}

pub(super) fn require_new_journal(
    mode: &Mode,
    marker: bool,
    id: &[u8],
    applied: u64,
) -> Result<()> {
    if decide(Disk {
        marker,
        data: Some(id),
        applied,
        direct: direct(mode),
        journal: None,
    }) != Step::CreateJournal
    {
        return Err(corrupt(
            "established or applied data without its journal authority",
        ));
    }
    Ok(())
}

/// The caller has ruled out both an active journal and a selected generation.
pub(crate) fn require_data_start(mode: &Mode, controller: &Path) -> Result<()> {
    let marker = controller.join("ADOPTING").try_exists().map_err(storage)?;
    match decide(Disk {
        marker,
        data: None,
        applied: 0,
        direct: direct(mode),
        journal: None,
    }) {
        Step::Create | Step::ResumeData => Ok(()),
        _ => Err(corrupt("invalid data bootstrap state")),
    }
}

pub(crate) fn inspect(
    mode: &mut Mode,
    placement: &JournalPlacement,
    path: &Path,
    data_placement: &Placement,
    owner: u32,
    identity: &[u8],
) -> Result<Open> {
    let (root, create, sync) = settings(mode);
    let controller = sto_rocksdb::control_path(path);
    // This preliminary observation only permits inspection. A missing
    // journal needs a pending marker rechecked under the data lease.
    let requested = create || controller.join("ADOPTING").try_exists().map_err(storage)?;
    placement
        .preflight(root, requested, sync)
        .map_err(journal_error)?;
    let existing = root.try_exists().map_err(storage)?;
    if !controller.join("CURRENT").try_exists().map_err(storage)? {
        if existing || !requested {
            return Err(corrupt(
                "journal authority has no matching Mako data; restore data and log together",
            ));
        }
        if joining(mode) && path.join("CURRENT").try_exists().map_err(storage)? {
            return Err(Error::new(ErrorCode::Invalid, "new learner cannot adopt existing rows"));
        }
        require_data_start(mode, &controller)?;
        return Ok(Open::default());
    }
    let data = Inspection::open(path, owner.into(), sync, data_placement).map_err(data_error)?;
    let pending = data.bootstrap_pending().map_err(data_error)?;
    let view = &data.evidence;
    let id = view.database_id().map_err(data_error)?;
    let head = Head::read(view)?;
    match view.identity().map_err(data_error)? {
        Some(saved) if saved == identity => {}
        None if pending && !existing && head.position.index == 0 => {}
        _ => return Err(corrupt("distributed schema identity mismatch")),
    }
    let journal = if existing {
        let seed = view.initial_state_id().map_err(data_error)?;
        let journal = inspect_pair(mode, placement, seed, &id, pending, head.position.index)?;
        head.verify(&journal, owner, sync, identity, Some(&data), |i| {
            receipt(view, i)
        })?;
        Some(journal)
    } else {
        require_new_journal(mode, pending, &id, head.position.index)?;
        let seed = view.initial_state_id().map_err(data_error)?;
        match mode {
            Mode::Local(c) => {
                c.initial_state = seed;
                JournalInspection::check_local_allocation(c, &id)
            }
            Mode::Raft(c) => {
                c.initial_state = seed;
                JournalInspection::check_allocation(c, &id)
            }
        }
        .map_err(journal_error)?;
        None
    };
    Ok(Open {
        data: Some(data),
        journal,
    })
}

/// Lower-level engine callers can supply a backing they have already opened.
/// Verify it before binding a schema, bootstrapping, replaying, or opening the
/// journal for writing. Production nodes transfer their earlier inspection.
pub(super) fn bind(
    mode: &mut Mode,
    placement: &JournalPlacement,
    checked: Option<JournalBinding>,
    application: &dyn PersistentApplication,
    owner: u32,
    identity: &[u8],
    single: bool,
) -> Result<JournalBinding> {
    let id = application.database_id().map_err(engine)?;
    if let Some(binding) = checked {
        if binding.database() != id {
            return Err(corrupt("journal database ID changed during open"));
        }
        return Ok(binding);
    }
    let (root, create, sync) = settings(mode);
    let pending = application.bootstrap_pending().map_err(engine)?;
    placement
        .preflight(root, create || pending, sync)
        .map_err(journal_error)?;
    let p = application.position().map_err(engine)?;
    if !root.try_exists().map_err(storage)? {
        require_new_journal(mode, pending, &id, p.index)?;
        if p != Default::default() {
            return Err(corrupt("applied data without its journal"));
        }
        if joining(mode) && application.initial_state_id().map_err(engine)? != [0; 32] {
            return Err(Error::new(ErrorCode::Invalid, "new learner must start empty"));
        }
        return Ok(JournalBinding::fresh(id.to_vec()));
    }
    let seed = application.initial_state_id().map_err(engine)?;
    let journal = inspect_pair(mode, placement, seed, &id, pending, p.index)?;
    let index = Index::from_metadata(
        application.metadata().map_err(engine)?,
        p,
        owner,
        sync,
        single,
    )
    .map_err(corrupt)?;
    let lookup = |index_number| {
        index
            .fingerprints
            .get(&index_number)
            .copied()
            .ok_or_else(|| corrupt("missing applied journal fingerprint"))
    };
    let head = Head::at(index.position.into(), lookup)?;
    head.verify(&journal, owner, sync, identity, None, lookup)?;
    Ok(journal.into_binding())
}
