//! The Raft application thread only accesses the durable STO database. It
//! never acquires a document catalog, cursor, session or certification lock.
use super::{Database, Rocks, TABLE};
use crate::storage::history;
use raft_host::{
    AdmissionError, Bootstrap, Config, Host, HostError, JournalBinding, JournalInspection,
    JournalPlacement, OrderedEntry, Position, ProposalStatus, StateMachine, Status,
};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};
use sto_rocksdb::recovery::Evidence;

mod enrollment;
use enrollment::Native;
pub(crate) use enrollment::{standalone, Enrollment};
use sto_rocksdb::{Command, CommandBody, Error, Mutation, Prepared, RequestId, Result};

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
    redo_bytes: Arc<AtomicU64>,
}

fn storage_position(p: Position) -> sto_rocksdb::Position {
    sto_rocksdb::Position {
        index: p.index,
        term: p.term,
    }
}

impl StateMachine for Machine {
    fn complete_bootstrap(&self, journal: [u8; 32]) -> Result<(), HostError> {
        self.db
            .finish_creation(Some(journal))
            .map_err(application_error)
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
        let fingerprint = entry.fingerprint(p, previous);
        if let Some(bytes) = entry.data().and_then(|b| b.strip_prefix(history::TAG)) {
            let time = history::decode(self.db.group(), bytes).map_err(replay_error)?;
            let prefix = sto_rocksdb::distributed::Prefix {
                position: storage_position(p),
                fingerprint,
            };
            crate::storage::cut("mongo-history-ordered");
            self.db
                .record_native_history(&prefix, time, super::LOCAL_CLIENT)
                .map_err(replay_error)?;
            crate::storage::cut("mongo-history-applied");
        } else {
            self.db
                .apply_ordered_frame(storage_position(p), entry.data(), fingerprint)
                .map_err(replay_error)?;
            if let Some(data) = entry.data() {
                self.redo_bytes
                    .fetch_add(data.len() as u64, Ordering::Relaxed);
            }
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
        Ok(())
    }
}

pub(crate) struct Group {
    host: Host,
    machine: Arc<Machine>,
    confirmed: AtomicU64,
    max_entry: usize,
}

// At this boundary the request and its position are already committed.
// A command that cannot extend its own prefix cannot be retried by a client.
fn replay_error(error: Error) -> HostError {
    match error {
        Error::RequestReuse
        | Error::UnknownTable(_)
        | Error::StaleCommitTime
        | Error::TooLarge
        | Error::VersionExhausted => HostError::Corruption(error.to_string()),
        other => application_error(other),
    }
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

// Both branches retain the document lease while the private store opens.
// The second branch also retains the checked journal when one exists.
pub(in crate::storage) enum Documents {
    Fresh(Native, Box<Bootstrap>),
    Selected(Native, Box<JournalBinding>),
}

fn inspect(native: Native, config: &Config, bootstrap: Bootstrap) -> Result<Documents> {
    let placement = JournalPlacement::Local;
    let has_log = config.directory.try_exists()?;
    if !has_log {
        JournalInspection::check_allocation(config, &bootstrap).map_err(journal_error)?;
    }
    let Native::Selected(data, record) = &native else {
        if has_log {
            return Err(Error::Corruption(
                "missing replica application database".into(),
            ));
        }
        placement
            .preflight(&config.directory, true, true)
            .map_err(journal_error)?;
        bootstrap.plan_data(false).map_err(journal_error)?;
        return Ok(Documents::Fresh(native, Box::new(bootstrap)));
    };
    let marker = bootstrap.pending;
    placement
        .preflight(&config.directory, marker, true)
        .map_err(journal_error)?;
    let id = record.id;
    let p = data.evidence.position()?;
    if (p.index == 0) != (p.term == 0) {
        return Err(Error::Corruption("invalid applied journal term".into()));
    }
    if !has_log {
        if record.journal.is_some() {
            return Err(Error::Corruption("missing pinned replica journal".into()));
        }
        let binding = JournalBinding::plan_create(&bootstrap, &config.directory, &id, p.index)
            .map_err(journal_error)?;
        return Ok(Documents::Selected(native, Box::new(binding)));
    }
    // A visible journal is always inspected as existing, even if the caller
    // repeated the enrollment request. The policy below diagnoses extra records.
    let mut reopen = config.clone();
    reopen.create = false;
    let journal = JournalInspection::replicated(&reopen, &placement, &id).map_err(journal_error)?;
    journal.verify_applied(
        Position {
            index: p.index,
            term: p.term,
        },
        |index| data.evidence.fingerprint(index),
        |cut, path| {
            let position = storage_position(cut);
            let image = Evidence::checkpoint(path, config.group, true, position, false)?;
            if p == position {
                data.evidence.verify_same_contents(&image)?;
            }
            if let Some(staged) = data.staged(position)? {
                if staged.fingerprint(cut.index)? != image.fingerprint(cut.index)? {
                    return Err(Error::Corruption(
                        "staged checkpoint history mismatch".into(),
                    ));
                }
                staged.verify_same_contents(&image)?;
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
    let plan = journal
        .plan_open(&bootstrap, &id, p.index)
        .map_err(journal_error)?;
    Ok(Documents::Selected(native, Box::new(plan.into_binding())))
}

impl Database {
    pub(in crate::storage) fn replicated(
        mut config: Config,
        inspected: Documents,
    ) -> Result<(Self, u64)> {
        let (db, binding) = match inspected {
            Documents::Fresh(native, bootstrap) => {
                let db = native.open(config.group)?;
                if !db.bootstrap_pending()? {
                    return Err(Error::Corruption(
                        "missing replica journal authority".into(),
                    ));
                }
                let binding = JournalBinding::plan_create(
                    &bootstrap,
                    &config.directory,
                    &db.database_id()?,
                    db.applied()?.index,
                )
                .map_err(journal_error)?;
                (db, binding)
            }
            Documents::Selected(native, binding) => (native.open(config.group)?, *binding),
        };
        config.create = binding.creating();
        let max_entry = config.max_command_bytes;
        let machine = Arc::new(Machine {
            db: Arc::clone(&db),
            generation: RwLock::new(()),
            redo_bytes: Default::default(),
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
                redo_bytes: Arc::clone(&group.machine.redo_bytes),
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

    // The same document gate as commit excludes writes, including all
    // fragments of a large decision. A cutoff can retire a generation
    // used for certification, so ambiguity must fence the writer too.
    pub(in crate::storage) fn advance_history(&self, term: u64, command: Vec<u8>) -> Result<()> {
        if term == 0 || self.term() != term || !self.confirm(term, Duration::from_secs(2)) {
            return Ok(());
        }
        match self.host.propose(term, command) {
            Ok(proposal) => match proposal.wait(PROPOSAL_TIMEOUT) {
                ProposalStatus::Applied | ProposalStatus::Discarded => return Ok(()),
                _ => (),
            },
            Err(AdmissionError::Unavailable(e)) => return Err(Error::Storage(e)),
            Err(AdmissionError::TooLarge) => return Err(Error::TooLarge),
            Err(AdmissionError::Unknown) => (),
            // No admission in this term. Recheck authority on the next tick.
            Err(_) => return Ok(()),
        }
        self.revoke(term);
        self.machine.db.fence();
        Err(Error::InvalidState(UNKNOWN))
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
        prepared.retain_native_receipt()?;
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
