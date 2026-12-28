//! The Raft application thread only accesses the durable STO database. It
//! never acquires a document catalog, cursor, session or certification lock.
use super::{Database, Rocks, TABLE};
use crate::storage::history::{History, Replicated};
use raft_host::{AdmissionError, Config, Host, Position, ProposalStatus, StateMachine, Status};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};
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
const SNAPSHOT_ENTRIES: u64 = 8192;
const SNAPSHOT_BYTES: u64 = 64 << 20;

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
    fn applied_position(&self) -> Result<Position, String> {
        self.db
            .applied()
            .map(|p| Position {
                index: p.index,
                term: p.term,
            })
            .map_err(|e| e.to_string())
    }

    fn apply(&self, p: Position, bytes: Option<&[u8]>) -> Result<(), String> {
        let at = storage_position(p);
        let outcome = match bytes {
            Some(bytes) => self.db.apply_replication_frame(at, bytes),
            None => self.db.advance_applied(at),
        }
        .map_err(|e| e.to_string())?;
        // Partial frames and Raft no-ops have no application snapshot.
        if outcome.outcome.is_some() && !outcome.duplicate {
            self.capture(false);
        }
        Ok(())
    }

    fn create_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        self.db
            .create_checkpoint(path, storage_position(at))
            .map_err(|e| e.to_string())
    }

    fn validate_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        self.db
            .validate_checkpoint(path, storage_position(at))
            .map_err(|e| e.to_string())
    }

    fn publish_checkpoint(&self, path: &Path, at: Position) -> Result<(), String> {
        // STO invalidates a read transaction that spans a generation swap.
        // Drain active reads here, after staging and before selecting the
        // checkpoint. Ordinary Raft application never needs this lock.
        let _exclusive = self
            .generation
            .write()
            .map_err(|_| "replica generation lock poisoned")?;
        self.db
            .publish_checkpoint(path, storage_position(at))
            .map_err(|e| e.to_string())?;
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

    pub(crate) fn replicated(path: &Path, config: Config) -> Result<(Self, u64)> {
        if !config.sync_writes {
            return Err(Error::InvalidState(
                "replication requires durable Raft writes",
            ));
        }
        if !config.create && !path.join("CURRENT").try_exists()? {
            return Err(Error::InvalidState("missing replica application database"));
        }
        let db = sto_rocksdb::Database::open_with_layout(
            path,
            config.group,
            true,
            BlockLayout::LargeValues,
        )?;
        let max_entry = config.max_command_bytes;
        let machine = Arc::new(Machine {
            db: Arc::clone(&db),
            generation: RwLock::new(()),
            snapshots: Mutex::default(),
        });
        let host =
            Host::start(config, machine.clone()).map_err(|e| Error::Storage(e.to_string()))?;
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

    fn checkpoint_due(&self, entries: u64, bytes: u64) -> bool {
        let state = self.status();
        state.failure.is_none()
            && (state.applied.index.saturating_sub(state.checkpoint.index) >= entries
                || state.applied_bytes_since_checkpoint >= bytes)
    }

    pub(in crate::storage) fn needs_checkpoint(&self) -> bool {
        self.checkpoint_due(SNAPSHOT_ENTRIES, SNAPSHOT_BYTES)
    }

    pub(in crate::storage) fn pause_application(
        &self,
        timeout: Duration,
    ) -> Result<raft_host::ApplicationPause> {
        self.host
            .pause_application(timeout)
            .map_err(|e| Error::Storage(format!("failed to pause replica application: {e}")))
    }

    pub(in crate::storage) fn checkpoint(&self) -> Result<()> {
        match self.host.checkpoint() {
            Ok(_) => Ok(()),
            // An incoming snapshot can race with the local maintenance tick.
            Err(raft_host::HostError::Unavailable(_)) if self.status().failure.is_none() => Ok(()),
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
