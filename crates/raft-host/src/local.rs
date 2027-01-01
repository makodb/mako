//! Direct ordering for the founding voter. The full driver takes ownership
//! of the very same locked journal when this server adds its first learner.
use crate::{
    durable::Opened, inspection, membership_core as policy, AdmissionError, Config, Host,
    HostError, Peer, Position, PromotionLimits, Proposal, ProposalStatus, StateMachine, Status,
};
use parking_lot::{Mutex, RwLock};
use raft_store::{journal::encode_command, Codec, Hard, RealFs, Record, SnapRef};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, OnceLock,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct LocalConfig {
    /// Local namespace (for example the shard number), not the group ID.
    pub group: u64,
    pub initial_state: [u8; 32],
    pub directory: PathBuf,
    pub create: bool,
    pub sync_writes: bool,
}
impl LocalConfig {
    pub fn as_raft(&self) -> Config {
        Config {
            group: 0,
            namespace: Some(self.group),
            initial_state: self.initial_state,
            node: 1,
            peers: vec![Peer { id: 1, address: String::new(), endpoint: String::new() }],
            directory: self.directory.clone(),
            create: self.create,
            sync_writes: self.sync_writes,
            ..Config::default()
        }
    }
}
struct Inner {
    cache: crate::cache::Cache,
    deferred: bool,
    disk: Mutex<Option<Opened>>,
    status: RwLock<Status>,
    raft: OnceLock<Host>,
    machine: Arc<dyn StateMachine>,
    config: Config,
    checkpoint: Mutex<()>,
}

// The worker owns the state but never a LocalHost. Dropping the last client
// joins it, so a subsequent open can immediately take both leases.
struct Worker {
    notify: mpsc::SyncSender<()>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl Worker {
    fn start(inner: Arc<Inner>) -> Result<Arc<Self>, HostError> {
        let (notify, rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let closed = stop.clone();
        let handle = if inner.raft.get().is_some() {
            None
        } else {
            if inner.status.read().log.due() {
                let _ = notify.try_send(());
            }
            Some(crate::runtime::spawn_worker("mako-checkpoint".into(), move || {
                while rx.recv().is_ok() {
                    let mut delay = Duration::from_millis(250);
                    while !closed.load(Ordering::Acquire) && inner.raft.get().is_none() {
                        let status = inner.status.read().clone();
                        if !status.log.due() || status.failure.is_some() {
                            break;
                        }
                        if inner.checkpoint(true).is_err() {
                            // Notifications coalesce. A failing checkpoint retries
                            // even if the hard limit has stopped the last writer.
                            let since = std::time::Instant::now();
                            while !closed.load(Ordering::Acquire) && since.elapsed() < delay {
                                if rx.recv_timeout(delay.saturating_sub(since.elapsed())).is_err() {
                                    break;
                                }
                            }
                            delay = (delay * 2).min(Duration::from_secs(5));
                        }
                    }
                    if closed.load(Ordering::Acquire) || inner.raft.get().is_some() {
                        break;
                    }
                }
            }).map_err(|e| HostError::Storage(format!("spawn checkpoint worker: {e}")))?)
        };
        Ok(Arc::new(Self { notify, stop, thread: Mutex::new(handle) }))
    }
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.notify.try_send(());
        if let Some(thread) = self.thread.lock().take() {
            let _ = thread.join();
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) { self.stop(); }
}

#[derive(Clone)]
pub struct LocalHost(Arc<Inner>, Arc<Worker>);

/// Race a caller's timeout against the owner's first irreversible step:
/// taking the writable journal on the first add, or submitting a Raft change.
pub struct HandoffDeadline {
    pub(super) expires: Instant,
    claimed: AtomicBool,
}

impl HandoffDeadline {
    pub fn new(expires: Instant) -> Self {
        Self {
            expires,
            claimed: AtomicBool::new(false),
        }
    }

    /// Only the winner of this race can guarantee the change was never submitted.
    pub fn cancel(&self) -> bool {
        !self.claimed.swap(true, Ordering::AcqRel)
    }

    pub(super) fn admit(&self) -> bool {
        Instant::now() < self.expires && !self.claimed.swap(true, Ordering::AcqRel)
    }
}

impl LocalHost {
    pub fn start(config: LocalConfig, machine: Arc<dyn StateMachine>) -> Result<Self, HostError> {
        Self::start_with_placement(config, machine, &crate::JournalPlacement::Local)
    }
    /// Select the journal's file placement independently of working data.
    pub fn start_with_placement(
        config: LocalConfig,
        machine: Arc<dyn StateMachine>,
        placement: &crate::JournalPlacement,
    ) -> Result<Self, HostError> {
        Self::start_bound(config, machine, placement, None)
    }

    pub fn start_bound(
        config: LocalConfig,
        machine: Arc<dyn StateMachine>,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> Result<Self, HostError> {
        Self::start_singleton(config.as_raft(), machine, placement, binding)
    }

    /// Allocate or recover the founding voter. The caller can supply its pair
    /// of addresses at creation, or on any later open while it is alone.
    pub fn start_singleton(
        mut cfg: Config,
        machine: Arc<dyn StateMachine>,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> Result<Self, HostError> {
        use crate::bootstrap_core::Step;
        cfg.normalize_addresses().map_err(HostError::Unavailable)?;
        if cfg.group != 0 || cfg.namespace.is_none() || cfg.peers.len() != 1
            || cfg.peers[0].id != cfg.node
        {
            return Err(HostError::Unavailable("expected a single founding voter".into()));
        }
        if let Some(plan) = &binding {
            plan.check_start(&cfg, placement, true)?;
        }
        let step = binding.as_ref().map(|b| b.step);
        let mut opened = Opened::start(&cfg, placement, binding)?;
        cfg.group = opened.checked.header.group;
        cfg.create = false;
        let node = cfg.node;
        opened.checked.membership.check_open(node).map_err(HostError::Unavailable)?;
        // Unbound users (e.g. the manager) have no separate data authority.
        // For a bound journal only the verified plan may append the first no-op.
        if matches!(step, Some(Step::CreateJournal | Step::AppendFirst))
            || step.is_none()
                && opened.log.journal.sequence == 0
                && opened.checked.membership.original(node)
        {
            if machine.recovery_position()? != Position::default() {
                return Err(HostError::Corruption("applied data exists without its command log".into()));
            }
            // A singleton has one vote and a quorum of one. Never reset this
            // vote to the no-vote sentinel on a subsequent direct write.
            crate::runtime::crash_point(&cfg, "bootstrap.before-first");
            opened.log.journal.persist(Record {
                hard: Some(Hard { term: 1, vote: node, commit: 1 }),
                replace_from: Some(1),
                entries: vec![(1, encode_command(None))],
                ..Record::default()
            }).map_err(HostError::Storage)?;
            crate::runtime::crash_point(&cfg, "bootstrap.first");
        }
        let bootstrapped = if matches!(
            step,
            Some(Step::CreateJournal | Step::AppendFirst | Step::ApplyFirst | Step::Finish)
        ) {
            // Even a weak-durability database must never publish a receipt
            // ahead of its founding vote. Repeat this barrier on resume.
            if !cfg.sync_writes {
                opened.log.journal.flush().map_err(HostError::Storage)?;
                crate::runtime::crash_point(&cfg, "bootstrap.first-flushed");
            }
            let applied = opened
                .checked
                .replay(opened.log.journal.view(), &opened.checked.history, &*machine)?;
            crate::runtime::crash_point(&cfg, "bootstrap.applied");
            machine.complete_bootstrap(crate::journal_identity(&cfg.directory)?)?;
            Some(applied)
        } else {
            None
        };
        opened.readdress(&cfg, &*machine)?;
        let membership = opened.checked.membership.clone();
        let view = opened.log.journal.view();
        let state = view.state;
        let p = opened.prefix();
        // Creation and a readdress may have appended controls since inspection.
        let history = &mut opened.checked.history;
        for row in view.entries(history.last(), p.last)? {
            let row = row?;
            history.append(Position { index: row.index, term: row.term }, row.command())
                .map_err(HostError::Corruption)?;
        }
        let term = inspection::term_at(view, p.commit)?.ok_or_else(||
            HostError::Corruption("missing committed entry".into()))?;
        let raft = OnceLock::new();
        let (direct, status) = if policy::direct(p, node, membership.unshared(node), term) {
            let applied = match bootstrapped {
                Some(applied) if applied.index == p.commit => applied,
                _ => opened.checked.replay(view, &opened.checked.history, &*machine)?,
            };
            collect_artifacts(
                &cfg.directory,
                state.image.as_deref(),
                opened.checked.image.as_ref().map(|i| i.reference.generation.as_str()),
            ).map_err(HostError::Storage)?;
            let mut status = Status {
                group: cfg.group,
                node,
                promotion: cfg.promotion,
                membership_confirmed: 1,
                membership_confirmation_index: membership.index,
                membership,
                term: p.term,
                leader: Some(node),
                is_leader: true,
                committed: applied,
                applied,
                checkpoint: Position { index: state.snap_index, term: state.snap_term },
                applied_bytes_since_checkpoint: opened.checked.payload_bytes,
                durable_sequence: opened.log.journal.sequence,
                ..Status::default()
            };
            opened.checked.history.direct();
            opened.log.journal.stream();
            opened.checked.history.update(&mut status.log, applied.index);
            status.stalled = status.log.stall();
            (Some(opened), status)
        } else {
            // Membership, not a process option, decides whether quorum is
            // needed. In particular, removing all peers never undoes the add.
            let owner = membership.peers().find(|p| p.id == node && !p.address.is_empty())
                .ok_or_else(|| HostError::Unavailable("no active address for this Raft member".into()))?;
            if cfg.advertised().is_none() {
                cfg.listen = owner.address.clone();
            }
            cfg.endpoint = owner.endpoint.clone();
            let host = crate::runtime::resume(cfg.clone(), machine.clone(), opened)?;
            let status = host.status();
            let _ = raft.set(host);
            (None, status)
        };
        let mut direct = direct;
        let mut wal = direct.as_ref().and_then(|o| o.log.journal.pending_wal());
        let mut deferred = false;
        if let Some(barrier) = direct.as_mut().and_then(|o| o.log.journal.local_wal()) {
            let live = barrier.clone();
            if machine.bind_local_journal(Arc::new(move || live.sync_live()))? {
                wal = Some(barrier);
                deferred = true;
            }
        }
        let inner = Arc::new(Inner {
            cache: crate::cache::Cache::new(cfg.group, wal),
            deferred,
            checkpoint: Mutex::new(()),
            disk: Mutex::new(direct),
            status: RwLock::new(status),
            raft,
            machine,
            config: cfg,
        });
        let worker = Worker::start(inner.clone())?;
        Ok(Self(inner, worker))
    }

    pub fn raft(&self) -> Option<&Host> {
        self.0.raft.get()
    }

    pub fn unforced_writes(&self) -> bool {
        self.0.deferred && self.raft().is_none()
    }

    pub fn status(&self) -> Status {
        self.raft().map_or_else(|| {
            let mut status = self.0.status.read().clone();
            if self.0.cache.waiting() && status.failure.is_none() {
                status.stalled = Some(crate::cache::WAITING.into());
            }
            status
        }, Host::status)
    }

    /// The same lock publishes both limits and retires direct leadership.
    /// A successful update cannot be lost while the listener is binding.
    pub fn set_promotion_limits(&self, limits: PromotionLimits) -> Result<(), HostError> {
        if let Some(host) = self.raft() {
            return host.set_promotion_limits(limits);
        }
        let mut status = self.0.status.write();
        if !status.is_leader || status.failure.is_some() {
            return Err(HostError::Busy("direct writer unavailable".into()));
        }
        status.promotion = limits;
        Ok(())
    }

    pub fn leader_term(&self) -> Option<u64> {
        self.raft().map_or_else(|| self.0.status.read().leader_term(), Host::leader_term)
    }

    /// Called with new application admission paused and existing permits
    /// drained. A bind or validation error leaves direct ownership intact.
    /// After commitment the only safe recovery path is the full driver.
    pub fn add_first_learner(
        &self,
        expected_term: u64,
        expected_index: u64,
        listen: String,
        endpoint: String,
        learner: Peer,
    ) -> Result<Host, HostError> {
        self.transfer(
            expected_term,
            expected_index,
            listen,
            endpoint,
            learner,
            None,
        )
    }

    /// Called on the worker that owns the admission guards. The waiting
    /// caller may cancel before take, but must never drop those guards itself.
    pub fn transfer(
        &self,
        expected_term: u64,
        expected_index: u64,
        listen: String,
        endpoint: String,
        mut learner: Peer,
        deadline: Option<Arc<HandoffDeadline>>,
    ) -> Result<Host, HostError> {
        learner
            .normalize_learner()
            .map_err(HostError::Unavailable)?;
        // A completed freeze releases the disk mutex while the old writer
        // still owns publication and cleanup. Serialize the entire cut with
        // transfer, using the same deadline as the subsequent journal lock.
        let _handoff = match &deadline {
            Some(limit) => self.0.checkpoint.try_lock_until(limit.expires)
                .ok_or(HostError::Timeout)?,
            None => self.0.checkpoint.lock(),
        };
        let mut cfg = self.0.config.clone();
        let status = self.status();
        if self.raft().is_some() || !status.membership.unshared(cfg.node) {
            return Err(HostError::NotLeader);
        }
        // Every address given to an open is saved. A server without one binds
        // any port of the caller and publishes it in the same record.
        let saved = status.membership.voters[0].address.clone();
        if cfg.advertised().is_none() {
            cfg.listen = if saved.is_empty() {
                crate::address::listener(&listen).map_err(|e| HostError::Unavailable(e.into()))?
            } else {
                saved.clone()
            };
        }
        cfg.endpoint = crate::address::advertised(&endpoint)
            .map_err(|e| HostError::Unavailable(e.into()))?;
        // The saved address and the local listener can differ behind a port
        // mapping. Neither can take an address the caller has already named.
        let avoid = [
            learner.address.clone(),
            learner.endpoint.clone(),
            cfg.endpoint.clone(),
        ];
        if avoid[..2].contains(&cfg.endpoint) {
            return Err(HostError::Unavailable(format!(
                "learner duplicates founder transaction address {}",
                cfg.endpoint
            )));
        }
        for address in [&saved, &cfg.listen] {
            if !address.is_empty() && avoid.contains(address) {
                return Err(HostError::Unavailable(format!(
                    "duplicate founder Raft address {address}"
                )));
            }
        }
        let bind = crate::runtime::FirstBind {
            avoid,
            deadline: deadline.as_ref().map(|limit| limit.expires),
        };
        // The Raft implementation still restores a dense suffix. Bound that
        // allocation before claiming the journal, while admission is paused.
        if self.0.needs_cut(&status) && !status.log.full() {
            self.0.checkpoint_locked(false, deadline.as_ref().map(|d| d.expires))?;
        }
        let this = self.clone();
        let taken = Arc::new(AtomicBool::new(false));
        let started = taken.clone();
        let result = crate::runtime::handoff(cfg, self.0.machine.clone(), bind, move |cfg| {
            let mut slot = match &deadline {
                Some(limit) => this
                    .0
                    .disk
                    .try_lock_until(limit.expires)
                    .ok_or(HostError::Timeout)?,
                None => this.0.disk.lock(),
            };
            let opened = slot.as_mut().ok_or(HostError::NotLeader)?;
            let status = this.status();
            if !policy::may_request_first(
                status.is_leader,
                status.failure.is_none(),
                status.membership.index,
                expected_index,
            ) {
                return Err(HostError::NotLeader);
            }
            if status.log.full() {
                return Err(HostError::Busy(status.log.stall().expect("log pressure")));
            }
            // Raw host clients can bypass the runtime's admission guard.
            // Refuse a raced long suffix instead of allocating it.
            if this.0.needs_cut(&status) {
                return Err(HostError::Busy("log advanced during handoff checkpoint".into()));
            }
            let next = policy::handoff(
                opened.prefix(), cfg.node, status.membership.unshared(cfg.node),
                status.applied.index, status.applied.term, expected_term, raft_core::RAFT_INDEX_LIMIT - 2,
            ).ok_or(HostError::NotLeader)?;
            let address = if saved.is_empty() { cfg.listen.clone() } else { saved };
            let owner = Peer { id: cfg.node, address, endpoint: cfg.endpoint.clone() };
            // Even an OS-assigned listener must pass the advertisement
            // checks in first_learner before we claim the journal.
            let members = status.membership.first_learner(next.commit, owner, learner)
                .map_err(HostError::Unavailable)?;
            let position = Position { index: next.commit, term: next.term };
            status.membership.successor(&members, position).map_err(HostError::Corruption)?;
            let mut bytes = Vec::new();
            crate::wire::CommandCodec.encode(&crate::wire::Command::Membership(members.clone()), &mut bytes);
            crate::runtime::crash_point(cfg, "handoff.before-add");
            if deadline.is_some_and(|limit| !limit.admit()) {
                return Err(HostError::Timeout);
            }
            started.store(true, Ordering::Release);
            // Close admission before retiring any row writer. A failed
            // barrier partway through a group also requires a restart.
            {
                let mut status = this.0.status.write();
                cfg.promotion = status.promotion;
                status.is_leader = false;
                status.leader = None;
                status.membership_confirmed = 0;
                status.membership_confirmation_index = 0;
            }
            // Under the same lock as append. No local write can slip between
            // the barrier and transfer of the still-synchronous journal.
            this.0.finish_local()?;
            let mut opened = slot.take().expect("direct writer holds the journal");
            let suffix = this.0.cache.take(status.applied.index)?;
            opened.log.journal.materialize(suffix)?;
            opened.checked.history.for_raft(&opened.log.journal.state).map_err(HostError::Corruption)?;
            opened.log.journal.persist(Record {
                hard: Some(Hard { term: next.term, vote: next.vote, commit: next.commit }),
                replace_from: Some(next.commit),
                entries: vec![(next.term, bytes)],
                ..Record::default()
            }).map_err(HostError::Storage)?;
            crate::runtime::crash_point(cfg, "handoff.committed");
            opened.checked.membership = members;
            Ok(opened)
        });
        match result {
            Ok(host) => {
                self.0.raft.set(host.clone()).map_err(|_| HostError::Unknown)?;
                Ok(host)
            }
            Err(error) => {
                // Never wait for an unrelated checkpoint to report a refusal.
                if taken.load(Ordering::Acquire) && self.raft().is_none() {
                    let mut status = self.0.status.write();
                    status.is_leader = false;
                    status.failure = Some(format!("Raft handoff requires recovery: {error}"));
                    return Err(HostError::Unknown);
                }
                Err(error)
            }
        }
    }

    pub fn enroll(&self, p: Position, digest: [u8; 32], key: [u8; 32]) -> Result<(), HostError> {
        if let Some(host) = self.raft() {
            return host.enroll(p, digest, key);
        }
        let mut guard = self.0.disk.lock();
        let opened = guard.as_mut().ok_or(HostError::NotLeader)?;
        let view = opened.log.journal.view();
        let found = if p.index == 0 || p.index < view.state.snap_index || p.index > view.state.hard.commit {
            None
        } else if let Some(saved) = self.0.cache.fingerprint(p) {
            Some(saved)
        } else if inspection::term_at(view, p.index)? == Some(p.term) {
            Some(opened.checked.history.fingerprint(view, p.index)?)
        } else {
            None
        };
        if found != Some(digest) {
            return Err(HostError::Unavailable("recovery floor changed during enrollment".into()));
        }
        opened.log.journal.enroll(key).map_err(HostError::Storage)
    }

    pub fn checkpoint(&self) -> Result<Position, HostError> {
        if let Some(host) = self.raft() {
            return host.checkpoint();
        }
        self.0.checkpoint(false)
    }
    pub fn read_barrier(
        &self,
        expected_term: u64,
        timeout: Duration,
    ) -> Result<Position, HostError> {
        if let Some(host) = self.raft() {
            return host.read_barrier(expected_term, timeout);
        }
        let gate = self
            .0
            .disk
            .try_lock_for(timeout)
            .ok_or(HostError::Timeout)?;
        if gate.is_none() {
            return Err(HostError::NotLeader);
        }
        let status = self.0.status.read();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable("local log unavailable".into()));
        }
        if expected_term != status.term {
            return Err(HostError::NotLeader);
        }
        Ok(status.applied)
    }
    pub fn propose(&self, expected_term: u64, bytes: Vec<u8>) -> Result<Proposal, AdmissionError> {
        self.propose_direct(expected_term, bytes, false)
    }

    /// The application has checked that the whole transaction belongs to
    /// this journal. Never propagate the weaker acknowledgement into Raft.
    pub fn propose_transaction(
        &self,
        expected_term: u64,
        bytes: Vec<u8>,
    ) -> Result<Proposal, AdmissionError> {
        self.propose_direct(expected_term, bytes, true)
    }

    fn propose_direct(
        &self,
        expected_term: u64,
        bytes: Vec<u8>,
        transaction: bool,
    ) -> Result<Proposal, AdmissionError> {
        if bytes.len() > crate::MAX_COMMAND_BYTES {
            return Err(AdmissionError::TooLarge);
        }
        if let Some(host) = self.raft() {
            return host.propose(expected_term, bytes);
        }
        self.append(expected_term, encode_command(Some(&bytes)), transaction)
    }

    /// Force all transactions applied before this call, including a caller
    /// that raced a handoff. The new driver forces before every application.
    pub fn sync_wal(&self) -> Result<(), HostError> {
        if self.unforced_writes() {
            self.0.cache.force().inspect_err(|error| {
                self.0.status.write().failure = Some(error.to_string());
            })?;
        }
        Ok(())
    }

    /// A caller explicitly choosing the local default also chooses it for
    /// any future replica group. Order that first choice even if equal.
    pub fn checkpoint_bytes_on_open(&self, limit: u64) -> Result<(), HostError> {
        if let Some(host) = self.raft() {
            return host.checkpoint_bytes_on_open(limit);
        }
        if let Some(opened) = self.0.disk.lock().as_ref() {
            let status = self.0.status.read();
            if status.log.checkpoint_bytes == limit && !opened.checked.history.local_default(status.applied.index) {
                return Ok(());
            }
        }
        self.set_checkpoint_bytes(limit)
    }

    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<(), HostError> {
        if let Some(host) = self.raft() {
            return host.set_checkpoint_bytes(limit);
        }
        if limit == 0 {
            return Err(HostError::Unavailable("checkpoint bytes must be positive".into()));
        }
        let mut command = Vec::new();
        crate::wire::CommandCodec.encode(&crate::wire::Command::CheckpointBytes(limit), &mut command);
        let proposal = self.append(self.status().term, command, false)
            .map_err(crate::setting_error)?;
        crate::wait_setting(proposal)
    }

    fn append(&self, expected_term: u64, command: Vec<u8>, transaction: bool)
        -> Result<Proposal, AdmissionError> {
        // No disk, application, status or other budget lock is held while
        // waiting for capacity. Recheck authority after admission.
        let reservation = self.0.cache.reserve(command.capacity())?;
        let mut guard = self.0.disk.lock();
        let opened = guard.as_mut().ok_or_else(|| AdmissionError::Unavailable("Raft handoff".into()))?;
        let disk = &mut opened.log;
        let status = self.0.status.read();
        if let Some(failure) = &status.failure {
            return Err(AdmissionError::Unavailable(failure.clone()));
        }
        if !status.is_leader || expected_term != status.term {
            return Err(AdmissionError::NotLeader {
                term: status.term,
                leader: None,
            });
        }
        if status.log.full() && !crate::OrderedEntry::decode(&command)
            .ok().and_then(|entry| entry.checkpoint_bytes())
            .is_some_and(|limit| limit > status.log.retained_bytes.saturating_add(crate::history::SETTING_BYTES)) {
            return Err(AdmissionError::Unavailable(status.log.stall().unwrap()));
        }
        let index = disk
            .journal
            .view()
            .last()
            .checked_add(1)
            .filter(|i| *i < raft_core::RAFT_INDEX_LIMIT - 1)
            .ok_or_else(|| AdmissionError::Unavailable("local log exhausted".into()))?;
        let position = Position { index, term: status.term };
        let defer = crate::retention::defer_sync(
            self.0.deferred,
            status.membership.unshared(self.0.config.node),
            transaction,
        );
        drop(status);
        let (result, raw) = disk.journal.append_direct(Hard {
            term: position.term,
            vote: disk.journal.state.hard.vote,
            commit: index,
        }, command, defer);
        if let Err(error) = result {
            self.0.status.write().failure = Some(error);
            reservation.fence(raw);
            return Err(AdmissionError::Unknown);
        }
        crate::runtime::crash_point(&self.0.config, "direct.persisted");
        let saved = match opened.checked.history.append(position, &raw) {
            Ok(saved) => saved,
            Err(error) => {
                self.0.status.write().failure = Some(error);
                reservation.fence(raw);
                return Err(AdmissionError::Unknown);
            }
        };
        let entry = saved.ordered();
        let proposal = Proposal::new(position, ProposalStatus::Committed);
        {
            let mut status = self.0.status.write();
            status.committed = position;
            status.durable_sequence = disk.journal.sequence;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // A forced append covers this entry and its predecessors. Replay
            // rebuilds controls too. Materializing an SST per session here
            // would put unrelated row compactions on the append path.
            let result = self.0.machine.apply_ordered(position, entry).map_err(|e| e.to_string());
            result.and_then(|()| {
                if self.0.machine.applied_position()? == position {
                    Ok(())
                } else {
                    Err("local application did not advance its prefix".into())
                }
            })
        }))
        .unwrap_or_else(|_| Err("local application panicked after durable commitment".into()));
        match result {
            Ok(()) => {
                let mut status = self.0.status.write();
                status.applied = position;
                status.applied_bytes_since_checkpoint = status
                    .applied_bytes_since_checkpoint
                    .saturating_add(entry.data().map_or(0, |bytes| bytes.len() as u64));
                opened.checked.history.update(&mut status.log, index);
                if !status.log.due() {
                    status.log.checkpoint_error = None;
                }
                status.stalled = status.log.stall();
                if status.log.due() {
                    let _ = self.1.notify.try_send(());
                }
                drop(status);
                crate::runtime::crash_point(&self.0.config, "direct.applied");
                let digest = saved.digest();
                if let Err(error) = reservation.applied(position, raw, digest) {
                    self.0.status.write().failure = Some(error.clone());
                    proposal.set(ProposalStatus::StorageFailed(error));
                    return Ok(proposal);
                }
                crate::runtime::crash_point(&self.0.config, "direct.cached");
                proposal.set(ProposalStatus::Applied);
            }
            Err(error) => {
                self.0.status.write().failure = Some(error.clone());
                reservation.fence(raw);
                proposal.set(ProposalStatus::StorageFailed(error));
            }
        }
        Ok(proposal)
    }
    pub fn shutdown(&self) {
        self.1.stop();
        // A manual checkpoint can still own publication with the disk
        // unlocked. Wait for it or a handoff before closing the writer.
        let _checkpoint = self.0.checkpoint.lock();
        if let Some(host) = self.raft() {
            return host.shutdown();
        }
        let mut disk = self.0.disk.lock();
        if disk.is_none() {
            return;
        }
        let result = self.0.finish_local();
        let mut status = self.0.status.write();
        status.is_leader = false;
        if let Err(error) = result {
            status.failure = Some(error.to_string());
        }
        status.failure.get_or_insert("local log closed".into());
        drop(status);
        // Dropping the journal joins any outstanding RocksDB rotation
        // before releasing its lease, even if the caller keeps the host.
        disk.take();
    }
}

impl Inner {
    fn finish_local(&self) -> Result<(), HostError> {
        if self.deferred {
            self.cache.force()?;
            self.machine.flush_local(true)?;
        }
        Ok(())
    }

    fn needs_cut(&self, status: &Status) -> bool {
        self.cache.needs_cut(status.log.retained_bytes, status.applied.index - status.checkpoint.index)
    }

    /// Serialize checkpoint publication with a direct-to-Raft handoff.
    /// Writers only need the disk lock at freeze and while saving the new
    /// authority. No file hashing, metadata compaction or GC under that lock.
    fn checkpoint(&self, automatic: bool) -> Result<Position, HostError> {
        let _checkpoint = self.checkpoint.lock();
        self.checkpoint_locked(automatic, None)
    }

    fn checkpoint_locked(&self, automatic: bool, deadline: Option<Instant>) -> Result<Position, HostError> {
        let mut guard = match deadline {
            Some(end) => self.disk.try_lock_until(end).ok_or(HostError::Timeout)?,
            None => self.disk.lock(),
        };
        let opened = guard.as_mut().ok_or(HostError::NotLeader)?;
        let status = self.status.read().clone();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable("local checkpoint unavailable".into()));
        }
        let cut = status.applied;
        if cut == status.checkpoint || automatic && !status.log.due() {
            return Ok(status.checkpoint);
        }
        if self.deferred {
            self.cache.force()?;
        }
        let seal = opened.checked.history.freeze(cut.index).map_err(HostError::Corruption)?;
        let previous = opened.checked.image.clone();
        self.status.write().log.checkpointing = true;
        let frozen = crate::snapshot::freeze(
            &self.config.directory, self.config.group, cut, &*self.machine,
            &status.membership, opened.checked.origin, seal,
        );
        drop(guard);
        let mut saving = false;
        let result: Result<(), String> = (|| {
            let image = frozen?.finish(&*self.machine, previous.as_ref())?;
            let manifest = image.manifest()?;
            let validated = manifest.position == cut && manifest.seal == seal;
            let name = match raft_store::images::write(
                &RealFs::with_sync_writes(true), &self.config.directory.join("images"),
                cut.index, cut.term, &crate::wire::encode(&image.reference)?,
            ) {
                Ok(name) => name,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&image.directory);
                    return Err(e.to_string());
                }
            };
            crate::runtime::crash_point(&self.config, "checkpoint.reference");
            {
                let mut guard = self.disk.lock();
                let opened = guard.as_mut().ok_or("lost checkpoint ownership")?;
                let disk = &mut opened.log;
                let current = self.status.read().clone();
                if current.failure.is_some() || !validated
                    || !raft_core::retention::publish_cut(
                        disk.journal.state.snap_index, cut.index, current.applied.index,
                        disk.journal.state.hard.commit, opened.checked.history.seal(cut.index)? == seal)
                {
                    return Err("checkpoint does not cover local log prefix".into());
                }
                // From here a storage failure leaves the on-disk authority
                // uncertain. Never retry in-process or remove either image.
                saving = true;
                let fence = |e: &String| {
                    let mut status = self.status.write();
                    status.failure = Some(e.clone());
                    status.is_leader = false;
                };
                let policy = opened.checked.history.policy_change(self.config.group, cut.index);
                disk.journal.persist_checkpoint(Record {
                    snapshot: Some(SnapRef { index: cut.index, term: cut.term, image: Some(name.clone()), keep: true }),
                    ..Record::default()
                }, policy).inspect_err(fence)?;
                crate::runtime::crash_point(&self.config, "checkpoint.trimmed");
                let selected = disk.journal.checkpoint_barrier().inspect_err(fence)?;
                if !raft_core::retention::may_trim(
                    cut.index, manifest.position.index, validated,
                    selected.names(manifest.position.term, &name), selected.index(),
                    selected.select_op(), selected.trim_op(),
                ) {
                    let error = "journal did not select the validated local checkpoint".to_string();
                    fence(&error);
                    return Err(error);
                }
                crate::runtime::crash_point(&self.config, "snapshot.authority");
                opened.checked.history.compact(cut.index, seal, true)?;
                self.cache.trim(cut.index);
                opened.checked.image = Some(image.clone());
                let mut updated = self.status.write();
                updated.checkpoint = cut;
                updated.applied_bytes_since_checkpoint = updated.applied_bytes_since_checkpoint
                    .checked_sub(status.applied_bytes_since_checkpoint).ok_or("checkpoint byte accounting")?;
                updated.durable_sequence = disk.journal.sequence;
                opened.checked.history.update(&mut updated.log, current.applied.index);
            }
            self.machine.checkpoint_committed(&image.directory, cut)?;
            crate::runtime::crash_point(&self.config, "checkpoint.receipts");
            collect_artifacts(&self.config.directory, Some(&name), Some(&image.reference.generation))?;
            crate::runtime::crash_point(&self.config, "checkpoint.collected");
            Ok(())
        })();
        let mut current = self.status.write();
        current.log.checkpointing = false;
        // A setting may have raised the threshold while sealing. Report
        // errors to the caller, but only advertise a retry if one is due.
        current.log.checkpoint_error = result.as_ref().err()
            .filter(|_| saving || current.log.due()).cloned();
        current.stalled = current.log.stall();
        if let Err(error) = result {
            if saving {
                current.failure = Some(error.clone());
                current.is_leader = false;
            }
            return Err(HostError::Storage(error));
        }
        Ok(cut)
    }
}

// Called under the exclusive local-log directory lock, after authoritative
// recovery or checkpoint publication. Raft has separate image leases and must
// not use this collector while outgoing transfers can still own an old image.
fn collect_artifacts(
    root: &std::path::Path,
    image: Option<&str>,
    generation: Option<&str>,
) -> Result<(), String> {
    for (subdir, retained, directory) in
        [("checkpoints", generation, true), ("images", image, false)]
    {
        let path = root.join(subdir);
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && retained.is_none() => {
                continue
            }
            Err(error) => return Err(error.to_string()),
        };
        let mut removed = false;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if retained == Some(name) {
                continue;
            }
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if directory && kind.is_dir() && crate::snapshot::checkpoint_artifact(name) {
                std::fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?;
                removed = true;
            } else if !directory
                && kind.is_file()
                && raft_store::images::parse_name(name.strip_suffix(".tmp").unwrap_or(name))
                    .is_some()
            {
                std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
                removed = true;
            }
        }
        if removed {
            std::fs::File::open(path)
                .and_then(|dir| dir.sync_all())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
