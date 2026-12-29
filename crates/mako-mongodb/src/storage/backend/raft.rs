//! The Raft application thread only accesses the durable STO database. It
//! never acquires a document catalog, cursor, session or certification lock.
use super::{Database, Rocks, TABLE};
use crate::storage::history::{History, Replicated};
use raft_host::{
    bootstrap_core::{decide, Disk, Step},
    AdmissionError, Config, Host, HostError, JournalBinding, JournalInspection, JournalPlacement,
    OrderedEntry, Position, ProposalStatus, StateMachine, Status,
};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};
use sto_rocksdb::recovery::{Evidence, Inspection};
use sto_rocksdb::{
    BlockLayout, Command, CommandBody, Error, Mutation, Prepared, RequestId, Result,
};

const BOOTSTRAP: RequestId = RequestId {
    client: 1,
    sequence: 1,
};
const SEED: RequestId = RequestId {
    client: 1,
    sequence: 2,
};
pub(crate) const LOST: &str = "replica group is not the confirmed primary";
pub(crate) const UNKNOWN: &str = "cannot confirm the outcome of the replicated write";
const PROPOSAL_TIMEOUT: Duration = Duration::from_secs(10);

struct Machine {
    db: Arc<sto_rocksdb::Database>,
    generation: RwLock<()>,
    snapshots: Mutex<Option<Replicated>>,
}

impl Machine {
    fn capture(&self, reset: bool) {
        if let Some(index) = self
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if reset {
                index.reset();
            }
            index.applied(&self.db);
        }
    }
}

fn storage_position(p: Position) -> sto_rocksdb::Position {
    sto_rocksdb::Position {
        index: p.index,
        term: p.term,
    }
}

impl StateMachine for Machine {
    fn complete_bootstrap(&self) -> Result<(), HostError> {
        self.db.complete_bootstrap().map_err(application_error)
    }

    fn applied_position(&self) -> Result<Position, String> {
        self.recovery_position().map_err(|e| e.to_string())
    }
    fn recovery_position(&self) -> Result<Position, HostError> {
        self.db
            .applied()
            .map(|p| Position {
                index: p.index,
                term: p.term,
            })
            .map_err(application_error)
    }

    fn apply(&self, p: Position, bytes: Option<&[u8]>) -> Result<(), String> {
        self.apply_ordered(p, OrderedEntry::local(bytes))
            .map_err(|e| e.to_string())
    }
    fn apply_ordered(&self, p: Position, entry: OrderedEntry<'_>) -> Result<(), HostError> {
        let previous = if p.index > 1 {
            self.db
                .entry_fingerprint(p.index - 1)
                .map_err(application_error)?
        } else {
            [0; 32]
        };
        let outcome = self
            .db
            .apply_ordered_frame(
                storage_position(p),
                entry.data(),
                entry.fingerprint(p, previous),
            )
            .map_err(application_error)?;
        // Partial frames and Raft no-ops have no application snapshot.
        if outcome.outcome.is_some() && !outcome.duplicate {
            self.capture(false);
        }
        Ok(())
    }

    fn restore_checkpoint(&self, path: &Path, at: Position) -> Result<(), HostError> {
        self.db
            .validate_checkpoint(path, storage_position(at))
            .map_err(application_error)?;
        self.publish(path, at)
    }

    fn create_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        self.db
            .freeze_checkpoint(path, storage_position(at))
            .map_err(|e| e.to_string())
    }

    fn seal_checkpoint(
        &self,
        path: &Path,
        at: Position,
        fingerprint: [u8; 32],
    ) -> Result<(), String> {
        self.db
            .seal_checkpoint(path, storage_position(at), fingerprint)
            .map_err(|e| e.to_string())
    }

    fn checkpoint_committed(&self, _: &Path, at: Position) -> Result<(), String> {
        self.db
            .compact_receipts(storage_position(at))
            .map_err(|e| e.to_string())
    }
    fn install_keys(&self) -> Result<Vec<[u8; 32]>, String> {
        let at = self.applied_position()?;
        if at.index == 0 {
            return Ok(Vec::new());
        }
        let digest = self
            .db
            .entry_fingerprint(at.index)
            .map_err(|e| e.to_string())?;
        Ok(vec![raft_host::install_key(0, at, digest)])
    }

    fn validate_origin(
        &self,
        path: &Path,
        at: Position,
        _origin: [u8; 32],
        fingerprint: [u8; 32],
    ) -> Result<(), String> {
        let image = Evidence::checkpoint(path, self.db.group(), true, storage_position(at), false)
            .map_err(|e| e.to_string())?;
        if image.fingerprint(at.index).map_err(|e| e.to_string())? != (at.term, fingerprint) {
            return Err("document checkpoint history differs from Raft manifest".into());
        }
        Ok(())
    }

    fn validate_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        self.db
            .validate_checkpoint(path, storage_position(at))
            .map_err(|e| e.to_string())
    }

    fn publish_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        self.publish(path, at).map_err(|e| e.to_string())
    }
}

impl Machine {
    fn publish(&self, path: &Path, at: Position) -> Result<(), HostError> {
        // STO invalidates a read transaction that spans a generation swap.
        // Drain active reads here, after staging and before selecting the
        // checkpoint. Ordinary Raft application never needs this lock.
        let _exclusive = self
            .generation
            .write()
            .map_err(|_| HostError::Storage("replica generation lock poisoned".into()))?;
        self.db
            .publish_checkpoint(path, storage_position(at))
            .map_err(application_error)?;
        self.capture(true);
        Ok(())
    }
}

pub(crate) struct Group {
    host: Host,
    machine: Arc<Machine>,
    confirmed: AtomicU64,
    max_entry: usize,
}

fn application_error(error: Error) -> HostError {
    match error {
        Error::Corruption(reason) => HostError::Corruption(reason),
        Error::InvalidCommand(_) | Error::AppliedGap { .. } | Error::WrongGroup => {
            HostError::Corruption(error.to_string())
        }
        Error::Busy(reason) => HostError::Busy(reason),
        _ => HostError::Storage(error.to_string()),
    }
}

fn journal_error(error: io::Error) -> Error {
    host_error(error.into())
}

fn host_error(error: HostError) -> Error {
    match error {
        HostError::Corruption(reason) => Error::Corruption(reason),
        HostError::Busy(reason) => Error::Busy(reason),
        _ => Error::Storage(error.to_string()),
    }
}

// This replica uses the full driver. Only a marked, unapplied document
// store can bind a new empty journal before the first election.
fn fresh_binding(id: [u8; 32], marker: bool, applied: u64) -> Result<JournalBinding> {
    if decide(Disk {
        marker,
        data: Some(&id),
        journal: None,
        applied,
        direct: false,
    }) != Step::CreateJournal
    {
        return Err(Error::Corruption(
            "missing replica journal authority".into(),
        ));
    }
    Ok(JournalBinding::fresh(id.to_vec()))
}

/// Take both leases before the separate member-local store opens for writing.
pub(in crate::storage) fn inspect(
    path: &Path,
    config: &Config,
) -> Result<Option<(Inspection, JournalBinding)>> {
    if !config.sync_writes {
        return Err(Error::InvalidState(
            "replication requires durable Raft writes",
        ));
    }
    let placement = JournalPlacement::Local;
    let control = sto_rocksdb::control_path(path);
    let marker = control.join("ADOPTING").try_exists()?;
    let has_log = config.directory.try_exists()?;
    placement
        .preflight(&config.directory, config.create || marker, true)
        .map_err(journal_error)?;
    if config.create && !marker && (has_log || control.try_exists()?) {
        return Err(Error::Corruption(
            "replica bootstrap requires a fresh data and journal pair".into(),
        ));
    }
    // A stopped enrollment can still be publishing its convenience link.
    // Preserve normal MongoDB admission for an established replica.
    if !config.create && !marker && !path.join("CURRENT").try_exists()? {
        return Err(Error::InvalidState("missing replica application database"));
    }
    if !control.join("CURRENT").try_exists()? {
        if has_log {
            return Err(Error::Corruption(
                "missing replica application database".into(),
            ));
        }
        sto_rocksdb::recovery::check_unpublished(
            path,
            config.group,
            None,
            BlockLayout::LargeValues,
        )?;
        return match decide(Disk {
            marker,
            data: None,
            applied: 0,
            journal: None,
            direct: false,
        }) {
            Step::Create if config.create => Ok(None),
            Step::ResumeData => Ok(None),
            _ => Err(Error::Corruption(
                "missing replica application database".into(),
            )),
        };
    }
    let data = Inspection::native(path, config.group, BlockLayout::LargeValues)?;
    let marker = data.check_bootstrap(None)?;
    let id = data.evidence.database_id()?;
    let p = data.evidence.position()?;
    if (p.index == 0) != (p.term == 0) {
        return Err(Error::Corruption("invalid applied journal term".into()));
    }
    if !has_log {
        JournalInspection::check_allocation(config, &id).map_err(journal_error)?;
        return Ok(Some((data, fresh_binding(id, marker, p.index)?)));
    }
    // A visible journal is always inspected as existing, even if the caller
    // repeated the enrollment request. The policy below diagnoses extra records.
    let mut reopen = config.clone();
    reopen.create = false;
    let mut journal =
        JournalInspection::replicated(&reopen, &placement, &id).map_err(journal_error)?;
    journal
        .plan_open(marker, &id, p.index, false)
        .map_err(journal_error)?;
    journal.verify_applied(
        Position {
            index: p.index,
            term: p.term,
        },
        |index| data.evidence.fingerprint(index),
        |cut, path| {
            let position = storage_position(cut);
            let image = Evidence::checkpoint(path, config.group, true, position, false)?;
            if let Some(staged) = data.staged(position)? {
                if staged.fingerprint(cut.index)? != image.fingerprint(cut.index)? {
                    return Err(Error::Corruption(
                        "staged checkpoint history mismatch".into(),
                    ));
                }
            }
            let earlier = if p.index != 0 && p.index < cut.index {
                let old = data.evidence.fingerprint(p.index)?;
                if !journal.replacing(
                    0,
                    Position {
                        index: p.index,
                        term: p.term,
                    },
                    old.1,
                ) && !image.continues(p, old.1)?
                {
                    return Err(Error::Corruption(
                        "journal history mismatch before checkpoint".into(),
                    ));
                }
                Some(old)
            } else {
                None
            };
            Ok(move |index| match earlier {
                Some(old) if index == p.index => Ok(old),
                _ => image.fingerprint(index),
            })
        },
        journal_error,
    )?;
    Ok(Some((data, journal.into_binding())))
}

impl Database {
    pub(in crate::storage) fn replica_history(
        &self,
        table: u64,
        limits: &Arc<crate::parameters::Limits>,
    ) -> Arc<History> {
        let Some(group) = self.group() else {
            return Arc::default();
        };
        let machine = &group.machine;
        let mut index = machine.snapshots.lock().unwrap_or_else(|e| e.into_inner());
        let retained = index.get_or_insert_with(|| {
            let retained = Replicated {
                table,
                limits: Arc::clone(limits),
                history: Arc::default(),
            };
            retained.applied(&machine.db);
            retained
        });
        Arc::clone(&retained.history)
    }

    pub(in crate::storage) fn replicated(
        path: &Path,
        mut config: Config,
        inspected: Option<(Inspection, JournalBinding)>,
    ) -> Result<(Self, u64)> {
        let (db, binding) = match inspected {
            Some((data, binding)) => (data.reopen(None)?, binding),
            None => {
                let db = sto_rocksdb::Database::open_with_layout(
                    path,
                    config.group,
                    true,
                    BlockLayout::LargeValues,
                )?;
                let binding = fresh_binding(
                    db.database_id()?,
                    db.bootstrap_pending()?,
                    db.applied()?.index,
                )?;
                (db, binding)
            }
        };
        config.create = binding.creating();
        let max_entry = config.max_command_bytes;
        let machine = Arc::new(Machine {
            db: Arc::clone(&db),
            generation: RwLock::new(()),
            snapshots: Mutex::default(),
        });
        let host = Host::start_bound(
            config,
            machine.clone(),
            &JournalPlacement::Local,
            Some(binding),
        )
        .map_err(host_error)?;
        let group = Group {
            host,
            machine,
            confirmed: AtomicU64::new(0),
            max_entry,
        };
        let table = group.bootstrap(&db)?;
        Ok((
            Self::Rocks(Arc::new(Rocks {
                db,
                group: Some(group),
            })),
            table,
        ))
    }
}

impl Group {
    pub(crate) fn set_promotion_limits(&self, limits: raft_host::PromotionLimits) -> Result<()> {
        self.host
            .set_promotion_limits(limits)
            .map_err(|e| Error::Storage(e.to_string()))
    }

    pub(super) fn read_generation(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.machine
            .generation
            .read()
            .map_err(|_| Error::InvalidState("replica generation lock poisoned"))
    }

    pub(crate) fn defer_election(&self, until: Instant, recovering: bool) -> Result<()> {
        self.host
            .defer_election(until, recovering)
            .map_err(|_| Error::InvalidState(LOST))
    }

    pub(crate) fn campaign(&self) -> bool {
        self.host.campaign().is_ok()
    }

    pub(crate) fn step_down(&self, term: u64, until: Instant) -> Result<()> {
        self.host
            .step_down(term, until)
            .map_err(|_| Error::InvalidState(LOST))?;
        self.revoke(term);
        Ok(())
    }

    pub(crate) fn status(&self) -> Status {
        let mut status = self.host.status();
        if self.machine.db.is_fenced() {
            status.is_leader = false;
            status
                .failure
                .get_or_insert_with(|| "replica storage is fenced pending recovery".to_owned());
        }
        status
    }

    // The host now schedules automatic checkpoints at the ordered byte
    // limit. These diagnostics force particular cuts in failover tests.
    #[cfg(test)]
    fn checkpoint_due(&self, entries: u64, bytes: u64) -> bool {
        let state = self.status();
        state.failure.is_none()
            && (state.applied.index.saturating_sub(state.checkpoint.index) >= entries
                || state.applied_bytes_since_checkpoint >= bytes)
    }

    pub(in crate::storage) fn pause_application(
        &self,
        timeout: Duration,
    ) -> Result<raft_host::ApplicationPause> {
        self.host
            .pause_application(timeout)
            .map_err(|e| Error::Storage(format!("failed to pause replica application: {e}")))
    }

    #[cfg(test)]
    pub(in crate::storage) fn checkpoint(&self) -> Result<()> {
        match self.host.checkpoint() {
            Ok(_) => Ok(()),
            // An incoming snapshot can race with the local maintenance tick.
            Err(raft_host::HostError::Unavailable(_) | raft_host::HostError::Busy(_))
                if self.status().failure.is_none() =>
            {
                Ok(())
            }
            Err(e) => Err(Error::Storage(format!("replica checkpoint failed: {e}"))),
        }
    }

    pub(crate) fn read_barrier(
        &self,
        term: u64,
        timeout: Duration,
    ) -> Result<(), raft_host::HostError> {
        self.host.read_barrier(term, timeout).map(|_| ())
    }

    pub(crate) fn peers(&self, timeout: Duration) -> Result<Vec<raft_host::PeerStatus>> {
        self.host
            .peer_status(timeout)
            .map_err(|e| Error::Storage(e.to_string()))
    }

    pub(crate) fn peers_applied(
        &self,
        index: u64,
        required: usize,
        timeout: Duration,
    ) -> Result<bool> {
        self.host
            .peers_applied(index, required, timeout)
            .map_err(|e| Error::Storage(e.to_string()))
    }

    // Only a leader that has applied a current-term commit can certify new
    // operations. The host checks the same term again at durable admission.
    pub(crate) fn confirm(&self, term: u64, timeout: Duration) -> bool {
        let ok = term != 0
            && !self.machine.db.is_fenced()
            && self.host.read_barrier(term, timeout).is_ok();
        if ok {
            self.confirmed.fetch_max(term, Ordering::AcqRel);
        } else {
            self.revoke(term);
        }
        ok
    }

    pub(crate) fn revoke(&self, term: u64) {
        let _ = self
            .confirmed
            .compare_exchange(term, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn term(&self) -> u64 {
        let confirmed = self.confirmed.load(Ordering::Acquire);
        let state = self.status();
        if state.is_leader && state.term == confirmed && state.failure.is_none() {
            confirmed
        } else {
            0
        }
    }

    // There are no earlier document schema versions in a new replica group.
    // Bootstrap the table and allocation sequence exactly once through Raft.
    // A new leader can resume after either step, including a lost reply.
    fn bootstrap(&self, db: &sto_rocksdb::Database) -> Result<u64> {
        let start = Instant::now();
        loop {
            let status = self.status();
            if let Some(e) = status.failure {
                return Err(Error::Storage(e));
            }
            if db.outcome(SEED)?.is_some() {
                return db
                    .lookup_table(TABLE)?
                    .map(|t| t.id)
                    .ok_or(Error::InvalidState("missing replicated document table"));
            }
            if start.elapsed() > Duration::from_secs(60) {
                return Err(Error::InvalidState(
                    "timed out waiting for replica bootstrap quorum",
                ));
            }
            if !status.is_leader || !self.confirm(status.term, Duration::from_secs(2)) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let command = match db.lookup_table(TABLE)? {
                None => Command::create_table(db.group(), BOOTSTRAP, TABLE.to_owned())?,
                Some(table) => {
                    if db.outcome(SEED)?.is_some() {
                        continue;
                    }
                    Command {
                        group: db.group(),
                        request: SEED,
                        body: CommandBody::Transaction {
                            // First version of the seed key. A new primary retrying
                            // the same request must propose byte-identical redo.
                            commit_time: sto_rocksdb::CommitTime::new(
                                sto_rocksdb::MakoTimestamp::new(0, 0, 1).unwrap(),
                                Default::default(),
                            ),
                            mutations: vec![Mutation {
                                table: table.id,
                                key: super::super::record_sequence::KEY.to_vec(),
                                value: Some(vec![0; 12]),
                                generation: 1,
                                was_present: false,
                            }],
                            count_deltas: [(table.id, 1)].into(),
                        },
                    }
                }
            };
            match self.host.propose(status.term, command.encode()?) {
                Ok(proposal) => match proposal.wait(PROPOSAL_TIMEOUT) {
                    ProposalStatus::Applied | ProposalStatus::Discarded => {}
                    ProposalStatus::StorageFailed(e) => return Err(Error::Storage(e)),
                    _ => return Err(Error::InvalidState(UNKNOWN)),
                },
                Err(AdmissionError::NotLeader { .. }) => continue,
                Err(e) => return Err(Error::Storage(format!("bootstrap admission: {e:?}"))),
            }
        }
    }

    pub(super) fn commit(&self, term: u64, prepared: &mut Prepared<'_>) -> Result<()> {
        if term == 0 || self.term() != term {
            return Err(Error::InvalidState(LOST));
        }
        let mut frames = sto_rocksdb::replication_frames(prepared.take_bytes()?, self.max_entry)?;
        let terminal = frames
            .pop()
            .ok_or(Error::InvalidState("empty replicated command"))?;
        // Avoid submitting new writes through a stale leader after quorum loss.
        // An election during admission still fails the host's term check.
        if !self.confirm(term, Duration::from_secs(2)) {
            return Err(Error::InvalidState(LOST));
        }
        prepared.mark_submitted()?;
        // The document commit gate keeps the frames contiguous. The prefix
        // alone cannot apply a write. Until we attempt terminal admission we
        // can authoritatively reject the transaction on any transport error.
        for frame in frames {
            if self.host.propose(term, frame).is_err() {
                prepared.reject()?;
                return Err(Error::InvalidState(LOST));
            }
        }
        let proposal = match self.host.propose(term, terminal) {
            Ok(proposal) => proposal,
            Err(AdmissionError::Unknown) => {
                prepared.mark_unknown()?;
                self.revoke(term);
                return Err(Error::InvalidState(UNKNOWN));
            }
            Err(error) => {
                prepared.reject()?;
                return Err(match error {
                    AdmissionError::TooLarge => Error::TooLarge,
                    AdmissionError::Unavailable(e) => Error::Storage(e),
                    _ => Error::InvalidState(LOST),
                });
            }
        };
        match proposal.wait(PROPOSAL_TIMEOUT) {
            ProposalStatus::Applied => {
                prepared.mark_committed()?;
                let position = prepared.complete_applied()?;
                crate::replica::acknowledgment_position(position.index);
                Ok(())
            }
            ProposalStatus::Discarded => {
                prepared.reject()?;
                Err(Error::InvalidState(LOST))
            }
            _ => {
                // A timeout is never an authoritative rejection. Dropping an
                // unresolved submitted guard fences this database until reopen.
                self.revoke(term);
                if proposal.is_committed() {
                    prepared.mark_committed()?;
                    prepared.mark_apply_failed()?;
                } else {
                    prepared.mark_unknown()?;
                }
                Err(Error::InvalidState(UNKNOWN))
            }
        }
    }
}

#[cfg(test)]
mod tests;
