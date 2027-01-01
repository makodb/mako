//! A group-local embedding of the existing verified Raft core, durable by default.
//! Explicit async mode is a weak persistence experiment, never a durable quorum.
//! Admission is not commitment. Only `Applied` is a successful write; losing
//! leadership after an append yields `Unknown`, never an invented abort.
#[path = "../../replica_address.rs"]
mod address;
pub mod bootstrap_core;
mod cache;
pub use cache::{set_log_cache_limits, DEFAULT_LOG_CACHE_BYTES, DEFAULT_LOG_CACHE_ENTRIES};
mod creation;
pub use creation::{journal_identity, Bootstrap, Founding};
mod durable;
mod history;
pub use history::{CheckpointStatus, DEFAULT_CHECKPOINT_BYTES, DEFAULT_LOCAL_CHECKPOINT_BYTES};
pub use raft_core::retention;
mod inspection;
mod local;
pub mod offline;
pub use durable::NewGroup;
pub use inspection::{InspectedCommand, JournalBinding, JournalInspection, PlannedJournal};
pub use local::{HandoffDeadline, LocalConfig, LocalHost};
pub use raft_store::journal::JournalPlacement;
mod membership;
mod membership_core;
pub use membership::{Membership, MembershipChange};
pub use wire::OrderedEntry;
mod promotion;
pub use promotion::{LearnerStatus, PromotionLimits};
mod runtime;
mod snapshot;
#[cfg(feature = "test-hooks")]
mod test_hooks;
#[cfg(feature = "test-hooks")]
pub use test_hooks::{after_snapshot_file, ReplicationRpc};
mod transport;
mod wire;

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Largest opaque proposal accepted by the host's bounded replication frame.
/// Checkpoints have no total-size cap and use a separate chunked protocol.
pub const MAX_COMMAND_BYTES: usize = raft_store::journal::MAX_PAYLOAD;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub index: u64,
    pub term: u64,
}

/// A local application must call this before making any of its volatile
/// effects persistent. Does not acquire the host or application lock.
pub type SyncJournal = Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>;

/// Binds the old local selector to one authorized incoming installation. This
/// value is recorded by the receiver only, never taken from the sending peer.
pub fn install_key(member: u64, at: Position, digest: [u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::new().chain_update(b"install-from")
        .chain_update(member.to_be_bytes()).chain_update(at.index.to_be_bytes())
        .chain_update(at.term.to_be_bytes()).chain_update(digest).finalize().into()
}

/// Except for sealing and validating a private frozen image, callbacks are
/// ordered on a dedicated application thread or under the direct writer lock.
/// No callback runs on an SRPC poll thread. `apply(None)` persists a no-op's
/// exact applied prefix. An error is fatal to this host until recovery.
///
/// Checkpoint destinations belong to the host. Creation/validation must leave
/// them immutable; publication may copy/link but must not consume them.
/// `publish_checkpoint` MUST be idempotent: recovery repeats it after a crash
/// between durable Raft authority and publication of the application generation.
pub trait StateMachine: Send + Sync + 'static {
    fn applied_position(&self) -> Result<Position, String>;
    /// Called only on an unshared voter after bootstrap and replay. Opting
    /// in requires a single atomic, journal-backed application prefix.
    fn bind_local_journal(&self, _sync: SyncJournal) -> Result<bool, HostError> {
        Ok(false)
    }
    /// Force the working prefix. Retiring also restores synchronous application
    /// before the first membership record can transfer ownership to Raft.
    fn flush_local(&self, _retire: bool) -> Result<(), HostError> {
        Err(HostError::Storage(
            "missing local application barrier".into(),
        ))
    }
    /// Let the protocol suite hold retirement I/O after the last lease leaves.
    #[cfg(feature = "test-hooks")]
    fn before_retire_checkpoint(&self, _position: Position) {}
    /// Let the protocol suite pause the reference write before journal selection.
    #[cfg(feature = "test-hooks")]
    fn before_checkpoint_reference(&self, _position: Position) {}
    /// Publish a newly bound application before a second entry, address change
    /// or election can be saved. The journal lease is held throughout.
    fn complete_bootstrap(&self, _journal: [u8; 32]) -> Result<(), HostError> {
        Ok(())
    }
    /// Last recovery check before this host can admit work. A composite
    /// machine can now rule out any member ahead of the committed prefix.
    fn verify_recovered(&self, _committed: Position) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, position: Position, command: Option<&[u8]>) -> Result<(), String>;
    /// Hosts with durable application receipts must retain the ordered entry,
    /// even when the application has no operation to execute.
    fn apply_ordered(&self, position: Position, entry: OrderedEntry<'_>) -> Result<(), HostError> {
        self.apply(position, entry.data())
            .map_err(HostError::Storage)
    }
    /// Typed recovery hooks let native applications preserve a lock conflict
    /// or damaged generation through the host's startup thread.
    fn recovery_position(&self) -> Result<Position, HostError> {
        self.applied_position().map_err(HostError::Storage)
    }
    /// Applications that reread a checkpoint during recovery can distinguish
    /// a failed read from a successfully read but mismatched origin.
    fn recovery_origin(
        &self,
        path: &Path,
        at: Position,
        origin: [u8; 32],
        fingerprint: [u8; 32],
    ) -> Result<(), HostError> {
        self.validate_origin(path, at, origin, fingerprint)
            .map_err(HostError::Corruption)
    }
    /// At an exact match, restore only compares the two views and keeps
    /// the working rows. An install always requires the complete image.
    fn reuses_materialized_tip(&self) -> bool {
        false
    }
    fn restore_checkpoint(&self, path: &Path, at: Position) -> Result<(), HostError> {
        self.validate_checkpoint(path, at)
            .map_err(HostError::Storage)?;
        self.publish_checkpoint(path, at)
            .map_err(HostError::Storage)
    }
    fn create_checkpoint(&self, destination: &Path, position: Position) -> Result<(), String>;
    /// Finish a private frozen copy. May run concurrently with suffix apply.
    /// Do not change the working generation or consult a mutable cursor here.
    /// Applications with receipts check their captured prefix against this
    /// independently computed journal fingerprint before permitting a trim.
    fn seal_checkpoint(&self, _directory: &Path, _position: Position, _fingerprint: [u8; 32]) -> Result<(), String> {
        Ok(())
    }
    fn validate_frozen(&self, directory: &Path, position: Position) -> Result<(), String> {
        self.validate_checkpoint(directory, position)
    }
    /// Idempotent cleanup after the covering image is durable. Recovery
    /// repeats this if a crash separated publication from receipt cleanup.
    fn checkpoint_committed(&self, _directory: &Path, _position: Position) -> Result<(), String> {
        Ok(())
    }
    fn validate_checkpoint(&self, directory: &Path, position: Position) -> Result<(), String>;
    /// Called only during an authorized incoming snapshot, with apply paused.
    /// A crash after Raft authority but before a selector swap must be able
    /// to authenticate that exact old selector at the next open.
    fn install_keys(&self) -> Result<Vec<[u8; 32]>, String> {
        Ok(Vec::new())
    }
    /// Check the offered baseline and history against the authenticated
    /// manifest before staging. Composite images check each member's own
    /// receipt against its frozen catalog during validate_checkpoint.
    fn validate_origin(
        &self, _directory: &Path, _position: Position, _origin: [u8; 32], _fingerprint: [u8; 32],
    ) -> Result<(), String> {
        Ok(())
    }
    fn publish_checkpoint(&self, directory: &Path, position: Position) -> Result<(), String>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub id: u16,
    /// Raft traffic. Both addresses are unpublished on a direct singleton.
    pub address: String,
    /// Transaction listener. Empty for hosts without a transaction service.
    #[serde(default)]
    pub endpoint: String,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// A sole initial voter always allocates a random group ID. Its original
    /// number is a local setting accepted on reopen. Other voters must share
    /// an assigned nonzero random ID. Learners use the ID from leader status.
    pub group: u64,
    /// Local routing namespace, independent of the random group identity.
    pub namespace: Option<u64>,
    /// Expected transaction listener of a joining node.
    pub endpoint: String,
    /// Identity of pre-log application data. A blank learner obtains this
    /// only through the first committed snapshot installation.
    pub initial_state: [u8; 32],
    pub node: u16,
    /// Initial voters and seed addresses. Exclude this node to start a joining
    /// nonvoter. After bootstrap, durable membership overrides these seeds.
    pub peers: Vec<Peer>,
    pub listen: String,
    /// Raft address that other members use for this server, when `peers` does
    /// not list it. Empty keeps the saved address. The listener may differ.
    pub address: String,
    pub directory: PathBuf,
    /// Explicit bootstrap only; a missing store is otherwise refused.
    pub create: bool,
    /// Sync WAL/metadata before acknowledging (default). False retains writes
    /// but omits foreground persistence barriers: machine/power loss can lose
    /// acknowledged Raft state, so this is NOT a durable quorum.
    /// A store cannot be reopened under a different durability policy.
    pub sync_writes: bool,
    pub election_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub rpc_timeout: Duration,
    pub promotion: PromotionLimits,
    /// Local proposals only. A follower must accept every legal protocol entry.
    pub max_command_bytes: usize,
    pub snapshot_chunk_bytes: usize,
    pub queue_capacity: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            group: 0,
            namespace: None,
            endpoint: String::new(),
            initial_state: [0; 32],
            node: 0,
            peers: Vec::new(),
            listen: "127.0.0.1:0".into(),
            address: String::new(),
            directory: PathBuf::new(),
            create: false,
            sync_writes: true,
            // Peer replies include durable WAL sync, not just network RTT.
            // Keep failure detection above that budget; heartbeats stay frequent.
            election_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_millis(40),
            rpc_timeout: Duration::from_secs(1),
            promotion: PromotionLimits::default(),
            max_command_bytes: MAX_COMMAND_BYTES,
            snapshot_chunk_bytes: 1 << 20,
            queue_capacity: 1024,
        }
    }
}

impl Config {
    pub(crate) fn normalize_addresses(&mut self) -> Result<(), String> {
        self.listen = address::listener(&self.listen)?;
        if !self.address.is_empty() {
            self.address = address::advertised(&self.address)?;
        }
        if !self.endpoint.is_empty() {
            self.endpoint = address::advertised(&self.endpoint)?;
        }
        self.peers = Membership::bootstrap(std::mem::take(&mut self.peers))?.voters;
        if let Some(peer) = self.peers.iter().find(|p| p.id == self.node) {
            if !self.address.is_empty() && self.address != peer.address {
                return Err("conflicting advertised addresses for this server".into());
            }
            // A direct singleton supplies its pair once in the sole voter.
            // Multi-server hosts must also identify the transaction service.
            if self.namespace.is_some() && self.peers.len() == 1 && self.endpoint.is_empty() {
                self.endpoint.clone_from(&peer.endpoint);
            }
            if !peer.address.is_empty() && self.endpoint != peer.endpoint {
                return Err("transaction address differs from the supplied voter".into());
            }
        } else if self.create {
            let raft = address::advertised(self.joining_address())?;
            if self.endpoint.is_empty() != self.peers[0].endpoint.is_empty() {
                return Err("either every member or none has a transaction address".into());
            }
            if raft == self.endpoint
                || self.peers.iter().any(|p| {
                    p.address == raft
                        || p.endpoint == raft
                        || p.address == self.endpoint
                        || (!self.endpoint.is_empty() && p.endpoint == self.endpoint)
                })
            {
                return Err("duplicate membership address".into());
            }
        }
        Ok(())
    }

    // A joining node is absent from the bootstrap voters. Its first image
    // must name the advertised pair, even when the listener is behind a map.
    pub(crate) fn joining_address(&self) -> &str {
        if self.address.is_empty() {
            &self.listen
        } else {
            &self.address
        }
    }

    /// The addresses that this open gives to the server itself, if any.
    pub(crate) fn advertised(&self) -> Option<Peer> {
        self.peers.iter().find(|p| p.id == self.node).cloned()
            .or_else(|| Some(Peer {
                id: self.node, address: self.address.clone(), endpoint: self.endpoint.clone(),
            }))
            .filter(|p| !p.address.is_empty())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub group: u64,
    pub node: u16,
    /// Recoverable local stall, independent of a fatal storage failure.
    pub stalled: Option<String>,
    /// Age of the most recent leader contact, or of a confirmed voting
    /// majority on the leader. None before first contact or when alone.
    pub contact_age_ms: Option<u64>,
    pub contact_expired: bool,
    /// A new non-voter cannot accept appends until its first snapshot.
    pub awaiting_snapshot: bool,
    pub peer_errors: std::collections::BTreeMap<u16, String>,
    pub membership: Membership,
    /// Voters that confirmed the committed configuration, including the leader.
    /// On promotion, confirmation covers all entries sent before the switch.
    /// Zero on a follower. This count provides no read authority.
    pub membership_confirmed: usize,
    /// Fixed log position required for confirmation by this leader.
    pub membership_confirmation_index: u64,
    pub promotion: PromotionLimits,
    /// Only the leader has current-term observations about learner replication.
    pub learners: Vec<LearnerStatus>,
    pub term: u64,
    pub leader: Option<u16>,
    pub is_leader: bool,
    /// Raft log tail, including an uncommitted suffix. Direct writers
    /// commit on append and leave this unset.
    #[cfg(feature = "test-hooks")]
    pub raft_last_index: Option<u64>,
    pub committed: Position,
    pub applied: Position,
    /// Most recent durable application snapshot on this host.
    pub checkpoint: Position,
    /// Sum of applied command payload sizes after the checkpoint.
    pub applied_bytes_since_checkpoint: u64,
    /// Encoded log usage, automatic checkpoint work and replica catch-up.
    pub log: CheckpointStatus,
    /// Sequence stored with the last journal batch. A direct writer can
    /// report a batch here before its optional disk barrier.
    pub durable_sequence: u64,
    pub failure: Option<String>,
}

impl Status {
    /// Local diagnostics only. Authority still requires a fresh read barrier.
    pub fn healthy(&self) -> bool {
        self.failure.is_none()
            && !self.awaiting_snapshot
            && !self.contact_expired
            && !self.membership.removed.contains(&self.node)
    }

    fn leader_term(&self) -> Option<u64> {
        (self.is_leader && self.failure.is_none()).then_some(self.term)
    }
}

/// A remote host's observation at the time of a diagnostic RPC. This is
/// neither evidence of a local election nor a substitute for a read barrier.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct PeerStatus {
    pub node: u16,
    pub term: u64,
    pub leader: Option<u16>,
    pub is_leader: bool,
    pub electable: bool,
    pub recovering: bool,
    pub committed: Position,
    pub applied: Position,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AdmissionError {
    NotLeader {
        term: u64,
        leader: Option<u16>,
    },
    Unavailable(String),
    TooLarge,
    MembershipPending,
    LearnerNotCaughtUp(LearnerStatus),
    InvalidMembership(String),
    /// The event reached admission but its result was lost. It is not abortable.
    Unknown,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostError {
    Unavailable(String),
    NotLeader,
    Timeout,
    Unknown,
    Storage(String),
    Busy(String),
    Corruption(String),
}
impl From<std::io::Error> for HostError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::NotFound => {
                Self::Corruption(error.to_string())
            }
            std::io::ErrorKind::WouldBlock => Self::Busy(error.to_string()),
            std::io::ErrorKind::InvalidInput => Self::Unavailable(error.to_string()),
            _ => Self::Storage(error.to_string()),
        }
    }
}
impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for HostError {}

fn setting_error(error: AdmissionError) -> HostError {
    match error {
        AdmissionError::NotLeader { .. } => HostError::NotLeader,
        AdmissionError::Unknown => HostError::Unknown,
        _ => HostError::Unavailable(format!("checkpoint setting: {error:?}")),
    }
}

fn wait_setting(proposal: Proposal) -> Result<(), HostError> {
    match proposal.wait(Duration::from_secs(30)) {
        ProposalStatus::Applied => Ok(()),
        ProposalStatus::Discarded => Err(HostError::NotLeader),
        ProposalStatus::StorageFailed(e) => Err(HostError::Storage(e)),
        _ => Err(HostError::Unknown),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProposalStatus {
    Pending,
    Committed,
    Applied,
    /// May still become committed; query the durable application request id.
    Unknown,
    /// A different-term entry durably replaced this uncommitted position.
    Discarded,
    StorageFailed(String),
}
#[derive(Clone)]
pub struct Proposal {
    pub position: Position,
    completion: Arc<(Mutex<Completion>, Condvar)>,
    committed: Arc<AtomicBool>,
}
struct Completion {
    status: ProposalStatus,
    discarded: Vec<Box<dyn FnOnce() + Send>>,
}
impl Proposal {
    fn new(position: Position, status: ProposalStatus) -> Self {
        Self {
            position,
            committed: Arc::new(AtomicBool::new(status == ProposalStatus::Committed)),
            completion: Arc::new((
                Mutex::new(Completion { status, discarded: Vec::new() }),
                Condvar::new(),
            )),
        }
    }
    pub fn status(&self) -> ProposalStatus {
        self.completion.0.lock().status.clone()
    }
    /// Release application-owned resources if and only if the host learns
    /// this position was durably replaced. Registration and the decision
    /// share the same lock, even when the original waiter timed out first.
    /// This may run on the Raft thread. Do not call back into the host.
    pub fn on_discard(&self, release: impl FnOnce() + Send + 'static) {
        let mut completion = self.completion.0.lock();
        match completion.status {
            ProposalStatus::Discarded => {
                drop(completion);
                release();
            }
            ProposalStatus::Pending | ProposalStatus::Unknown => {
                completion.discarded.push(Box::new(release));
            }
            _ => (),
        }
    }
    /// Monotone decision evidence, retained even if a later storage failure
    /// replaces the progress status. False means unknown, not rejected.
    pub fn is_committed(&self) -> bool {
        self.committed.load(Ordering::Acquire)
    }
    pub fn wait(&self, timeout: Duration) -> ProposalStatus {
        self.wait_until(Instant::now() + timeout)
    }
    /// Share the admission deadline with application and voter confirmation.
    pub fn wait_until(&self, deadline: Instant) -> ProposalStatus {
        let mut guard = self.completion.0.lock();
        while matches!(guard.status, ProposalStatus::Pending | ProposalStatus::Committed) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            self.completion.1.wait_for(&mut guard, remaining);
        }
        match &guard.status {
            ProposalStatus::Pending => ProposalStatus::Unknown,
            s => s.clone(),
        }
    }
    pub(crate) fn set(&self, value: ProposalStatus) {
        if matches!(value, ProposalStatus::Committed | ProposalStatus::Applied) {
            self.committed.store(true, Ordering::Release);
        }
        let mut completion = self.completion.0.lock();
        completion.status = value;
        let actions = if completion.status == ProposalStatus::Discarded {
            std::mem::take(&mut completion.discarded)
        } else {
            Vec::new()
        };
        drop(completion);
        self.completion.1.notify_all();
        for release in actions {
            release();
        }
    }
}

// Zero-sized and constant-false in production: the partition hook changes
// only peer traffic, not application, admission, or client-facing threads.
#[derive(Clone, Default)]
pub(crate) struct Isolation {
    #[cfg(feature = "test-hooks")]
    flag: Arc<AtomicBool>,
    #[cfg(feature = "test-hooks")]
    hook: test_hooks::Hook,
    #[cfg(feature = "test-hooks")]
    peer: u16,
}
impl Isolation {
    pub(crate) fn active(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        {
            self.flag.load(Ordering::SeqCst)
        }
        #[cfg(not(feature = "test-hooks"))]
        {
            false
        }
    }
}

/// Keep the monotonic timestamp private. Compute age on the caller's thread
/// so even a stalled journal owner cannot freeze its last healthy observation.
#[derive(Default)]
struct PublishedStatus {
    value: Status,
    contact: Option<Instant>,
    expires: Option<Instant>,
}

impl PublishedStatus {
    fn observe(&self, now: Instant) -> Status {
        let mut status = self.value.clone();
        status.contact_age_ms = self.contact.map(|at| {
            now.saturating_duration_since(at)
                .as_millis()
                .min(u64::MAX as u128) as u64
        });
        if self.expires.is_some_and(|end| now >= end) {
            status.contact_expired = true;
            let who = if status.is_leader {
                "a voting majority"
            } else {
                "a leader"
            };
            let mut why = format!("no contact with {who} for three election timeouts");
            if self.contact.is_none() {
                why.push_str(" (none since startup)");
            }
            if let Some(stall) = status.stalled {
                why.push_str(". ");
                why.push_str(&stall);
            }
            status.stalled = Some(why);
        }
        status
    }
}

struct Shared {
    tx: mpsc::SyncSender<runtime::Message>,
    status: Arc<Mutex<PublishedStatus>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    max_command_bytes: usize,
    payloads: srpc::request_queue::ByteBudget,
    #[cfg(feature = "test-hooks")]
    isolation: Isolation,
}
impl Drop for Shared {
    fn drop(&mut self) {
        // The group only holds a Weak<Shared>, never an upgraded owner. Its
        // threads must be joined before the final public handle disappears,
        // including test unwind and ordinary implicit shutdown.
        let _ = self.tx.try_send(runtime::Message::Shutdown);
        if let Some(thread) = self.thread.get_mut().take() {
            let _ = thread.join();
        }
    }
}
#[derive(Clone)]
pub struct Host {
    shared: Arc<Shared>,
}

/// While this lease lives, the host still persists Raft traffic but cannot
/// apply another entry, publish a checkpoint, or start a local election.
/// Dropping the lease resumes application even if the caller is interrupted.
#[must_use]
pub struct ApplicationPause {
    _lease: Arc<()>,
    pub position: Position,
}

impl Host {
    pub fn start(config: Config, machine: Arc<dyn StateMachine>) -> Result<Self, HostError> {
        Self::start_with_placement(config, machine, &JournalPlacement::Local)
    }
    /// Placement is specific to this replica's RocksDB journal. Checkpoint
    /// files and application storage keep their own paths.
    pub fn start_with_placement(
        config: Config,
        machine: Arc<dyn StateMachine>,
        placement: &JournalPlacement,
    ) -> Result<Self, HostError> {
        Self::start_bound(config, machine, placement, None)
    }
    /// Preserve the journal lease held while verifying a durable application.
    pub fn start_bound(
        config: Config,
        machine: Arc<dyn StateMachine>,
        placement: &JournalPlacement,
        binding: Option<JournalBinding>,
    ) -> Result<Self, HostError> {
        runtime::start(config, machine, placement.clone(), binding)
    }
    pub fn status(&self) -> Status {
        self.shared.status.lock().observe(Instant::now())
    }

    /// Observe the local Raft role and term without copying
    /// membership and diagnostics. This does not replace a read barrier.
    pub fn leader_term(&self) -> Option<u64> {
        self.shared.status.lock().value.leader_term()
    }

    /// Drain any already dispatched apply before returning the stable prefix.
    /// The owner loop only holds a weak reference so timeout, client shutdown
    /// and dropping the last host never need to enqueue an unlock request.
    pub fn pause_application(&self, timeout: Duration) -> Result<ApplicationPause, HostError> {
        let lease = Arc::new(());
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(runtime::Message::Pause(Arc::downgrade(&lease), tx))
            .map_err(|_| HostError::Unavailable("application control queue unavailable".into()))?;
        let position = rx.recv_timeout(timeout).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => HostError::Timeout,
            mpsc::RecvTimeoutError::Disconnected => HostError::Unknown,
        })??;
        Ok(ApplicationPause {
            _lease: lease,
            position,
        })
    }

    fn control(&self, action: runtime::ElectionControl) -> Result<(), HostError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(runtime::Message::Election(action, tx))
            .map_err(|_| HostError::Unavailable("election control queue unavailable".into()))?;
        rx.recv().unwrap_or(Err(HostError::Unknown))
    }

    /// Leave leadership only in the expected term. The holdoff affects local
    /// candidacy only. This host still persists entries and votes for peers.
    pub fn step_down(&self, term: u64, until: Instant) -> Result<(), HostError> {
        self.control(runtime::ElectionControl::Resign { term, until })
    }

    /// Temporarily suppress elections on a follower. The caller owns the
    /// deadline and must explicitly leave recovery mode when it is finished.
    pub fn defer_election(&self, until: Instant, recovering: bool) -> Result<(), HostError> {
        self.control(runtime::ElectionControl::Defer { until, recovering })
    }

    /// Ask the Raft core to start a real election. Success only signifies that
    /// the request was accepted. Use a read barrier to verify a new leader.
    pub fn campaign(&self) -> Result<(), HostError> {
        self.control(runtime::ElectionControl::Campaign)
    }

    fn inspect(&self) -> Result<mpsc::Receiver<PeerStatus>, HostError> {
        let (sender, receiver) = mpsc::channel();
        self.shared
            .tx
            .try_send(runtime::Message::Inspect(sender))
            .map_err(|_| HostError::Unavailable("peer status queue unavailable".into()))?;
        Ok(receiver)
    }

    /// Check application of an already committed prefix. Stop as soon as
    /// enough remote voters reply, even if some are offline. This observation
    /// cannot establish leadership or authorize a new commit.
    pub fn peers_applied(
        &self,
        index: u64,
        required: usize,
        timeout: Duration,
    ) -> Result<bool, HostError> {
        let start = Instant::now();
        let receiver = self.inspect()?;
        let mut remaining = required;
        while remaining > 0 {
            let Ok(report) = receiver.recv_timeout(timeout.saturating_sub(start.elapsed())) else {
                return Ok(false);
            };
            if report.applied.index >= index {
                remaining -= 1;
            }
        }
        Ok(true)
    }

    /// Request current positions from the other voters. Returns the replies
    /// available by the deadline. Missing, stopped or busy peers are omitted.
    /// No replies are counted as votes or used to advance the commit index.
    pub fn peer_status(&self, timeout: Duration) -> Result<Vec<PeerStatus>, HostError> {
        let start = Instant::now();
        let receiver = self.inspect()?;
        let mut reports = Vec::new();
        while let Ok(report) = receiver.recv_timeout(timeout.saturating_sub(start.elapsed())) {
            reports.push(report);
        }
        reports.sort_unstable_by_key(|r| r.node);
        Ok(reports)
    }
    /// Test-only network partition: reject inbound and outbound Raft traffic
    /// while the host, application and client-facing threads remain alive.
    #[cfg(feature = "test-hooks")]
    pub fn set_isolated(&self, isolated: bool) {
        self.shared.isolation.flag.store(isolated, Ordering::SeqCst);
    }
    /// Waits only for local admission (durable in sync mode), never for quorum
    /// or application. Async acknowledgement has no machine-crash guarantee.
    /// The caller must mark its retained transaction submitted BEFORE this call.
    pub fn propose(&self, expected_term: u64, bytes: Vec<u8>) -> Result<Proposal, AdmissionError> {
        if bytes.len() > self.shared.max_command_bytes {
            return Err(AdmissionError::TooLarge);
        }
        let permit = self.shared.payloads.reserve(bytes.len())
            .ok_or_else(|| AdmissionError::Unavailable("proposal byte budget full".into()))?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(runtime::Message::Propose {
                _bytes: Some(permit),
                limit: None,
                term: expected_term,
                command: wire::Command::Data(Arc::from(bytes)),
                reply: tx,
            })
            .map_err(|_| AdmissionError::Unavailable("admission queue unavailable".into()))?;
        rx.recv().unwrap_or(Err(AdmissionError::Unknown))
    }
    /// Admit one replicated configuration change. Wait for `Applied` on the
    /// returned proposal before treating it as complete. For a promotion this
    /// also waits for a majority of the new voters to report the committed
    /// configuration, even if local application finished first. A timeout or loss of
    /// leadership is an unknown outcome; inspect `status().membership` before retrying.
    /// Add a learner first, then promote it within the configured limits. Removing
    /// the last voter and reusing removed node IDs are refused.
    pub fn change_membership(
        &self,
        expected_term: u64,
        change: MembershipChange,
    ) -> Result<Proposal, AdmissionError> {
        self.submit_membership(expected_term, None, change, None)
    }
    /// Compare the committed configuration index at serialized admission.
    pub fn change_membership_at(
        &self,
        expected_term: u64,
        expected_index: u64,
        change: MembershipChange,
    ) -> Result<Proposal, AdmissionError> {
        self.submit_membership(expected_term, Some(expected_index), change, None)
    }
    /// Bound admission as well as the caller's subsequent proposal wait.
    /// A timeout cancels a still-waiting change. Once the owner has claimed
    /// submission, a missing reply means the outcome is unknown.
    pub fn change_membership_before(
        &self,
        expected_term: u64,
        expected_index: u64,
        change: MembershipChange,
        deadline: Instant,
    ) -> Result<Proposal, AdmissionError> {
        self.submit_membership(expected_term, Some(expected_index), change, Some(deadline))
    }
    fn submit_membership(
        &self,
        expected_term: u64,
        expected_index: Option<u64>,
        mut change: MembershipChange,
        deadline: Option<Instant>,
    ) -> Result<Proposal, AdmissionError> {
        if let MembershipChange::AddLearner(peer) = &mut change {
            peer.normalize_learner()
                .map_err(AdmissionError::InvalidMembership)?;
        }
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(AdmissionError::Unavailable(
                "deadline expired, change not submitted".into(),
            ));
        }
        let limit = deadline.map(|end| Arc::new(HandoffDeadline::new(end)));
        let (reply, receiver) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(runtime::Message::Membership {
                term: expected_term,
                expected_index,
                change,
                limit: limit.clone(),
                reply,
            })
            .map_err(|_| AdmissionError::Unavailable("admission queue unavailable".into()))?;
        match limit {
            Some(limit) => {
                let remaining = limit.expires.saturating_duration_since(Instant::now());
                match receiver.recv_timeout(remaining) {
                    Ok(result) => result,
                    Err(error) if limit.cancel() => Err(AdmissionError::Unavailable(format!(
                        "membership admission {error}, change not submitted"
                    ))),
                    Err(_) => Err(AdmissionError::Unknown),
                }
            }
            None => receiver.recv().unwrap_or(Err(AdmissionError::Unknown)),
        }
    }

    /// Confirms a fresh current-term quorum after this invocation, then waits
    /// for the committed prefix to be applied. This is not a cached lease:
    /// callers arriving after a heartbeat launch must await a later generation.
    pub fn read_barrier(
        &self,
        expected_term: u64,
        timeout: Duration,
    ) -> Result<Position, HostError> {
        let started = Instant::now();
        let deadline = started
            .checked_add(timeout)
            .ok_or_else(|| HostError::Unavailable("read deadline overflow".into()))?;
        let (reply, receiver) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(runtime::Message::ReadBarrier {
                term: expected_term,
                deadline,
                reply,
            })
            .map_err(|_| HostError::Unavailable("read queue unavailable".into()))?;
        let position = receiver
            .recv_timeout(timeout.saturating_sub(started.elapsed()))
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => HostError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => {
                    HostError::Unavailable("host stopped".into())
                }
            })??;
        let status = self.status();
        if let Some(error) = status.failure {
            return Err(HostError::Storage(error));
        }
        if !status.is_leader || status.term != expected_term {
            return Err(HostError::NotLeader);
        }
        Ok(position)
    }
    /// Enroll a user-saved recovery descriptor under this host's journal
    /// lease only while the requested floor is an authenticated prefix.
    pub fn enroll(&self, p: Position, digest: [u8; 32], key: [u8; 32]) -> Result<(), HostError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared.tx.send(runtime::Message::Enroll(p, digest, key, tx))
            .map_err(|_| HostError::Unknown)?;
        rx.recv().map_err(|_| HostError::Unknown)?
    }
    pub fn checkpoint(&self) -> Result<Position, HostError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared
            .tx
            .send(runtime::Message::Checkpoint(tx))
            .map_err(|_| HostError::Unavailable("stopped".into()))?;
        rx.recv().map_err(|_| HostError::Unknown)?
    }
    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<(), HostError> {
        if limit == 0 {
            return Err(HostError::Unavailable("checkpoint bytes must be positive".into()));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared.tx.send(runtime::Message::Propose {
            _bytes: None,
            limit: None,
            term: self.status().term,
            command: wire::Command::CheckpointBytes(limit),
            reply: tx,
        }).map_err(|_| HostError::Unavailable("host stopped".into()))?;
        wait_setting(rx.recv().map_err(|_| HostError::Unknown)?.map_err(setting_error)?)
    }
    /// A replicated open may return before election. Only the server that
    /// wins this election orders its explicit open-time preference. Observing
    /// another leader discards the preference, including across later terms.
    pub fn checkpoint_bytes_on_open(&self, limit: u64) -> Result<(), HostError> {
        if limit == 0 {
            return Err(HostError::Unavailable("checkpoint bytes must be positive".into()));
        }
        self.shared.tx.send(runtime::Message::OpeningLimit(limit))
            .map_err(|_| HostError::Unavailable("host stopped".into()))
    }
    pub fn shutdown(&self) {
        let _ = self.shared.tx.send(runtime::Message::Shutdown);
        if let Some(thread) = self.shared.thread.lock().take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frozen_publication_expires_even_without_a_first_contact() {
        let now = Instant::now();
        let mut observed = PublishedStatus {
            value: Status {
                stalled: Some("disk pressure".into()),
                ..Status::default()
            },
            contact: None,
            expires: Some(now + Duration::from_secs(9)),
        };
        assert!(observed.observe(now).healthy());
        let expired = observed.observe(now + Duration::from_secs(9));
        assert!(!expired.healthy());
        assert_eq!(expired.contact_age_ms, None);
        let why = expired.stalled.unwrap();
        assert!(
            why.contains("leader")
                && why.contains("since startup")
                && why.contains("disk pressure")
        );
        observed.contact = Some(now);
        observed.value.is_leader = true;
        let timed_out = observed.observe(now + Duration::from_secs(14));
        assert!(!timed_out.healthy());
        assert_eq!(timed_out.contact_age_ms, Some(14_000));
        assert!(timed_out.stalled.unwrap().contains("majority"));
    }

    fn queued_host() -> (Host, mpsc::Receiver<runtime::Message>) {
        let (tx, queue) = mpsc::sync_channel(1);
        let host = Host {
            shared: Arc::new(Shared {
                tx,
                status: Default::default(),
                thread: Mutex::new(None),
                max_command_bytes: MAX_COMMAND_BYTES,
                payloads: srpc::request_queue::ByteBudget::new(MAX_COMMAND_BYTES),
                #[cfg(feature = "test-hooks")]
                isolation: Isolation::default(),
            }),
        };
        (host, queue)
    }

    #[test]
    fn membership_deadline_distinguishes_a_refusal_from_a_missing_admission_reply() {
        let (host, queue) = queued_host();
        let invalid = MembershipChange::AddLearner(Peer {
            id: 2,
            address: "server:4000".into(),
            endpoint: String::new(),
        });
        assert!(matches!(
            host.change_membership_before(1, 0, invalid, Instant::now() + Duration::from_millis(100)),
            Err(AdmissionError::InvalidMembership(why)) if why.contains("IPv4")
        ));
        assert!(matches!(queue.try_recv(), Err(mpsc::TryRecvError::Empty)));
        let change = |end| host.change_membership_before(1, 0, MembershipChange::Promote(2), end);
        assert!(matches!(
            change(Instant::now()),
            Err(AdmissionError::Unavailable(_))
        ));
        assert!(matches!(queue.try_recv(), Err(mpsc::TryRecvError::Empty)));
        for submitting in [false, true] {
            std::thread::scope(|scope| {
                let (done, result) = mpsc::channel();
                scope.spawn(move || {
                    let end = Instant::now() + Duration::from_millis(250);
                    let outcome = change(end);
                    done.send((end, outcome)).unwrap();
                });
                let request = queue.recv_timeout(Duration::from_secs(2)).unwrap();
                let runtime::Message::Membership {
                    limit: Some(limit),
                    reply,
                    ..
                } = request
                else {
                    panic!("expected bounded membership admission");
                };
                if submitting {
                    assert!(limit.admit());
                }
                // Keep the reply channel open until the caller's budget expires.
                let response = result.recv_timeout(Duration::from_secs(2));
                drop(reply);
                let (end, outcome) = response.expect("admission blocked on the owner");
                assert_eq!(limit.expires, end);
                assert!(Instant::now() >= end);
                if submitting {
                    assert!(matches!(outcome, Err(AdmissionError::Unknown)));
                } else {
                    assert!(matches!(outcome, Err(AdmissionError::Unavailable(why))
                        if why.contains("not submitted")));
                    assert!(!limit.cancel(), "the caller did not cancel");
                    assert!(!limit.admit(), "late submission after cancellation");
                }
            });
        }
    }

    #[test]
    fn a_timed_out_promotion_keeps_the_gap_only_before_submission() {
        let (host, queue) = queued_host();
        let gap = LearnerStatus {
            id: 2,
            matched: 0,
            last: 3,
            entries_behind: 3,
            bytes_behind: 128,
            offline: true,
            snapshot_required: true,
            installing_snapshot: false,
            ready: false,
        };
        for submitting in [false, true] {
            std::thread::scope(|scope| {
                let caller = scope.spawn(|| {
                    host.change_membership_at_until(
                        1,
                        0,
                        MembershipChange::Promote(2),
                        Instant::now() + Duration::from_millis(250),
                    )
                });
                let next = || {
                    let msg = queue.recv_timeout(Duration::from_secs(2)).unwrap();
                    let runtime::Message::Membership {
                        limit: Some(limit),
                        reply,
                        ..
                    } = msg
                    else {
                        panic!("expected bounded membership admission");
                    };
                    (limit, reply)
                };
                next()
                    .1
                    .send(Err(AdmissionError::LearnerNotCaughtUp(gap)))
                    .unwrap();
                let (limit, reply) = next();
                if submitting {
                    assert!(limit.admit());
                }
                let outcome = caller.join().unwrap().err();
                drop(reply);
                let expected = if submitting {
                    AdmissionError::Unknown
                } else {
                    AdmissionError::LearnerNotCaughtUp(gap)
                };
                assert_eq!(outcome, Some(expected));
                assert!(!limit.admit());
                assert!(matches!(queue.try_recv(), Err(mpsc::TryRecvError::Empty)));
            });
        }

        // No attempt answered. The publication must match both fences.
        {
            let mut status = host.shared.status.lock();
            status.value.is_leader = true;
            status.value.term = 1;
            status.value.membership.index = 3;
            status.value.learners.push(gap);
        }
        let expired = |term, index| {
            host.change_membership_at_until(
                term,
                index,
                MembershipChange::Promote(2),
                Instant::now(),
            )
            .err()
        };
        assert_eq!(expired(1, 3), Some(AdmissionError::LearnerNotCaughtUp(gap)));
        assert!(matches!(
            expired(2, 3),
            Some(AdmissionError::Unavailable(_))
        ));
        assert!(matches!(
            expired(1, 4),
            Some(AdmissionError::Unavailable(_))
        ));
        let _publishing = host.shared.status.lock();
        assert!(matches!(
            expired(1, 3),
            Some(AdmissionError::Unavailable(_))
        ));
    }

    #[test]
    fn an_expired_queued_removal_leaves_the_same_index_available() {
        use crate::offline::tests::Machine;
        let root = std::env::temp_dir().join(format!("raft-queued-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let local = LocalHost::start(
            LocalConfig {
                directory: root.join("log"),
                group: 1,
                initial_state: [0; 32],
                create: true,
                sync_writes: true,
            },
            Arc::new(Machine::default()),
        )
        .unwrap();
        let before = local.status();
        let host = local
            .add_first_learner(
                before.term,
                before.membership.index,
                "127.0.0.1:0".into(),
                mako_test_ports::address(),
                Peer {
                    id: 2,
                    address: mako_test_ports::address(),
                    endpoint: mako_test_ports::address(),
                },
            )
            .unwrap();
        let added = host.status();
        // The first election appends a no-op after the learner entry.
        let wait = Duration::from_secs(5);
        let tip = host.read_barrier(added.term, wait).unwrap();
        assert_eq!(tip.index, added.membership.index + 1);
        let remove = |timeout| {
            host.change_membership_before(
                added.term,
                added.membership.index,
                MembershipChange::Remove(2),
                Instant::now() + timeout,
            )
        };
        // A rendezvous reply stops the real owner one message before removal.
        let (reply, resume) = mpsc::sync_channel(0);
        host.shared
            .tx
            .send(runtime::Message::PromotionLimits(added.promotion, reply))
            .unwrap();
        assert!(matches!(
            remove(Duration::from_millis(100)),
            Err(AdmissionError::Unavailable(_))
        ));
        resume.recv_timeout(wait).unwrap().unwrap();
        // This retry is behind the expired request in the same FIFO.
        let proposal = remove(wait).unwrap();
        assert_eq!(proposal.position.index, tip.index + 1);
        assert_eq!(proposal.wait(wait), ProposalStatus::Applied);
        drop((host, local));
        std::fs::remove_dir_all(root).unwrap();
    }
}
