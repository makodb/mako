//! Direct ordering for the founding voter. The full driver takes ownership
//! of the very same locked journal when this server adds its first learner.
use crate::{
    durable::Opened, inspection, membership_core as policy, AdmissionError, Config, Host,
    HostError, Peer, Position, PromotionLimits, Proposal, ProposalStatus, StateMachine, Status,
};
use parking_lot::{Condvar, Mutex, RwLock};
use raft_store::{journal::encode_command, Codec, Hard, RealFs, Record, SnapRef};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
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
    pub(crate) fn as_raft(&self) -> Config {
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
    disk: Mutex<Option<Opened>>,
    status: RwLock<Status>,
    raft: OnceLock<Host>,
    machine: Arc<dyn StateMachine>,
    config: Config,
}
#[derive(Clone)]
pub struct LocalHost(Arc<Inner>);

/// Race a caller's timeout against taking the only writable journal.
/// Once taken, the owner must finish the transfer even if the caller left.
pub struct HandoffDeadline {
    expires: Instant,
    claimed: AtomicBool,
}

impl HandoffDeadline {
    pub fn new(expires: Instant) -> Self {
        Self {
            expires,
            claimed: AtomicBool::new(false),
        }
    }

    /// Only the winner of this race can guarantee the add was never submitted.
    pub fn cancel(&self) -> bool {
        !self.claimed.swap(true, Ordering::AcqRel)
    }

    fn admit(&self) -> bool {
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
        if cfg.group != 0 || cfg.namespace.is_none() || cfg.peers.len() != 1
            || cfg.peers[0].id != cfg.node
        {
            return Err(HostError::Unavailable("expected a single founding voter".into()));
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
                .replay(&opened.log.journal.state, &*machine)?;
            crate::runtime::crash_point(&cfg, "bootstrap.applied");
            machine.complete_bootstrap()?;
            Some(applied)
        } else {
            None
        };
        opened.readdress(&cfg)?;
        let membership = opened.checked.membership.clone();
        let state = &opened.log.journal.state;
        let p = opened.prefix();
        let term = inspection::term(state, p.commit).ok_or_else(||
            HostError::Corruption("missing committed entry".into()))?;
        let raft = OnceLock::new();
        let (direct, status) = if policy::direct(p, node, membership.unshared(node), term) {
            let applied = match bootstrapped {
                Some(applied) if applied.index == p.commit => applied,
                _ => opened.checked.replay(state, &*machine)?,
            };
            collect_artifacts(
                &cfg.directory,
                state.image.as_deref(),
                opened.checked.image.as_ref().map(|i| i.reference.generation.as_str()),
            ).map_err(HostError::Storage)?;
            let status = Status {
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
                applied_bytes_since_checkpoint: state.entries.iter()
                    .map(|(_, bytes)| bytes.len().saturating_sub(1) as u64)
                    .fold(0, u64::saturating_add),
                durable_sequence: opened.log.journal.sequence,
                ..Status::default()
            };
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
        Ok(Self(Arc::new(Inner {
            disk: Mutex::new(direct),
            status: RwLock::new(status),
            raft,
            machine,
            config: cfg,
        })))
    }

    pub fn raft(&self) -> Option<&Host> {
        self.0.raft.get()
    }

    pub fn status(&self) -> Status {
        self.raft().map_or_else(|| self.0.status.read().clone(), Host::status)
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
        learner: Peer,
        deadline: Option<Arc<HandoffDeadline>>,
    ) -> Result<Host, HostError> {
        let mut cfg = self.0.config.clone();
        let status = self.status();
        if self.raft().is_some() || !status.membership.unshared(cfg.node) {
            return Err(HostError::NotLeader);
        }
        // Every address given to an open is saved. A server without one binds
        // any port of the caller and publishes it in the same record.
        let saved = status.membership.voters[0].address.clone();
        if cfg.advertised().is_none() {
            cfg.listen = if saved.is_empty() { listen } else { saved.clone() };
        }
        cfg.endpoint = endpoint;
        let this = self.clone();
        let taken = Arc::new(AtomicBool::new(false));
        let started = taken.clone();
        let result = crate::runtime::handoff(cfg, self.0.machine.clone(), move |cfg| {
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
            if !status.is_leader || status.failure.is_some() || status.membership.index != expected_index {
                return Err(HostError::NotLeader);
            }
            let next = policy::handoff(
                opened.prefix(), cfg.node, status.membership.unshared(cfg.node),
                status.applied.index, status.applied.term, expected_term, raft_core::RAFT_INDEX_LIMIT - 2,
            ).ok_or(HostError::NotLeader)?;
            let address = if saved.is_empty() { cfg.listen.clone() } else { saved };
            let owner = Peer { id: cfg.node, address, endpoint: cfg.endpoint.clone() };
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
            let mut opened = slot.take().expect("direct writer holds the journal");
            // A caller may time out before the Raft host is ready. Don't
            // advertise the retired direct writer during that interval.
            {
                let mut status = this.0.status.write();
                cfg.promotion = status.promotion;
                status.is_leader = false;
                status.leader = None;
                status.membership_confirmed = 0;
                status.membership_confirmation_index = 0;
            }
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

    /// Publish a complete application checkpoint before discarding log entries.
    /// The same checked image/reference format is used by the Raft host. An I/O
    /// error leaves authority uncertain and fences this host until recovery.
    pub fn checkpoint(&self) -> Result<Position, HostError> {
        if let Some(host) = self.raft() {
            return host.checkpoint();
        }
        let mut guard = self.0.disk.lock();
        let opened = guard.as_mut().ok_or(HostError::NotLeader)?;
        let disk = &mut opened.log;
        let status = self.status();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable(
                "local checkpoint unavailable".into(),
            ));
        }
        if disk.journal.state.snap_index == status.applied.index {
            return Ok(status.applied);
        }
        let result: Result<Position, String> = (|| {
            let image = crate::snapshot::create(
                &self.0.config.directory,
                self.0.config.group,
                status.applied,
                &*self.0.machine,
                true, // A compacted prefix must have durable checkpoint files.
                &status.membership,
                opened.checked.origin,
            )?;
            self.0
                .machine
                .validate_checkpoint(&image.directory, status.applied)?;
            if !raft_core::retention::may_trim(
                status.applied.index,
                image.reference.position.index,
                true,
                true,
            ) {
                return Err("checkpoint does not cover local log prefix".into());
            }
            let fs = RealFs::with_sync_writes(true);
            let name = raft_store::images::write(
                &fs,
                &self.0.config.directory.join("images"),
                status.applied.index,
                status.applied.term,
                &crate::wire::encode(&image.reference)?,
            )
            .map_err(|e| e.to_string())?;
            disk.journal.persist(Record {
                snapshot: Some(SnapRef {
                    index: status.applied.index,
                    term: status.applied.term,
                    image: Some(name.clone()),
                    keep: true,
                }),
                ..Record::default()
            })?;
            disk.journal.flush()?;
            // Local logs have no outgoing snapshot streams. Only after the
            // new reference is durable may older or unpublished files go away.
            collect_artifacts(
                &self.0.config.directory,
                Some(&name),
                Some(&image.reference.generation),
            )?;
            opened.checked.image = Some(image);
            Ok(status.applied)
        })();
        match result {
            Ok(position) => {
                let mut status = self.0.status.write();
                status.checkpoint = position;
                status.applied_bytes_since_checkpoint = 0;
                status.durable_sequence = disk.journal.sequence;
                Ok(position)
            }
            Err(error) => {
                self.0.status.write().failure = Some(error.clone());
                Err(HostError::Storage(error))
            }
        }
    }
    pub fn read_barrier(
        &self,
        expected_term: u64,
        timeout: Duration,
    ) -> Result<Position, HostError> {
        if let Some(host) = self.raft() {
            return host.read_barrier(expected_term, timeout);
        }
        let gate = self.0.disk.lock();
        if gate.is_none() {
            return Err(HostError::NotLeader);
        }
        let status = self.status();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable("local log unavailable".into()));
        }
        if expected_term != status.term {
            return Err(HostError::NotLeader);
        }
        Ok(status.applied)
    }
    pub fn propose(&self, expected_term: u64, bytes: Vec<u8>) -> Result<Proposal, AdmissionError> {
        if bytes.len() > crate::MAX_COMMAND_BYTES {
            return Err(AdmissionError::TooLarge);
        }
        if let Some(host) = self.raft() {
            return host.propose(expected_term, bytes);
        }
        let mut guard = self.0.disk.lock();
        let disk = &mut guard.as_mut().ok_or_else(|| AdmissionError::Unavailable("Raft handoff".into()))?.log;
        let status = self.status();
        if let Some(failure) = status.failure {
            return Err(AdmissionError::Unavailable(failure));
        }
        if !status.is_leader || expected_term != status.term {
            return Err(AdmissionError::NotLeader {
                term: status.term,
                leader: None,
            });
        }
        let index = disk
            .journal
            .state
            .last()
            .checked_add(1)
            .filter(|i| *i < raft_core::RAFT_INDEX_LIMIT - 1)
            .ok_or_else(|| AdmissionError::Unavailable("local log exhausted".into()))?;
        let position = Position { index, term: status.term };
        if let Err(error) = disk.journal.persist(Record {
            hard: Some(Hard {
                term: status.term,
                vote: disk.journal.state.hard.vote,
                commit: index,
            }),
            replace_from: Some(index),
            entries: vec![(status.term, encode_command(Some(&bytes)))],
            ..Record::default()
        }) {
            self.0.status.write().failure = Some(error);
            return Err(AdmissionError::Unknown);
        }
        let proposal = Proposal {
            position,
            completion: Arc::new((Mutex::new(ProposalStatus::Committed), Condvar::new())),
            committed: Arc::new(AtomicBool::new(true)),
        };
        {
            let mut status = self.0.status.write();
            status.committed = position;
            status.durable_sequence = disk.journal.sequence;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0.machine.apply(position, Some(&bytes)).and_then(|()| {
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
                    .saturating_add(bytes.len() as u64);
                proposal.set(ProposalStatus::Applied);
            }
            Err(error) => {
                self.0.status.write().failure = Some(error.clone());
                proposal.set(ProposalStatus::StorageFailed(error));
            }
        }
        Ok(proposal)
    }
    pub fn shutdown(&self) {
        if let Some(host) = self.raft() {
            return host.shutdown();
        }
        let _gate = self.0.disk.lock();
        let mut status = self.0.status.write();
        status.is_leader = false;
        status.failure.get_or_insert("local log closed".into());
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
    fn generation_name(name: &str) -> bool {
        let mut parts = name.split('-');
        if !parts
            .next()
            .is_some_and(|part| part.parse::<u64>().is_ok_and(|n| n > 0))
            || !parts
                .next()
                .is_some_and(|part| part.parse::<u64>().is_ok_and(|n| n > 0))
        {
            return false;
        }
        match parts.next() {
            None => true, // Older deterministic generation name.
            Some(nonce) => {
                !nonce.is_empty()
                    && nonce.len() <= 32
                    && nonce.bytes().all(|b| b.is_ascii_hexdigit())
                    && parts.next().is_none()
            }
        }
    }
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
            if directory && kind.is_dir() && generation_name(name) {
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
