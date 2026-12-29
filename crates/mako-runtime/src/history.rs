//! Revocable HLC pins. A pin does not hold a worker, a RocksDB
//! sequence snapshot or a migration lease between pages. The transaction
//! permit covers registration, and each read rechecks its term and lifetime.
use crate::{
    storage::{CommitLog, Store},
    wire::{Error, ErrorCode, HistoryOptions, PinAction, ReadSnapshot, Result, ShardPin},
};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use sto_core::{
    clock::{distributed::global_distributed, MakoTimestamp},
    protocol::history::DEFAULT_MAX_SNAPSHOT_AGE_SECONDS,
};
mod shard;

#[cfg(feature = "logging")]
use crate::wire::{HistoryLimit, HistoryStatus, HistoryWindow};
#[cfg(feature = "logging")]
use std::time::SystemTime;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Retained {
    pub cutoff: MakoTimestamp,
    /// Live changes follow the log and survive both restart and election.
    pub options: HistoryOptions,
}

#[cfg(feature = "logging")]
impl Retained {
    // Other journal commands start with the binary wire version.
    pub const TAG: &'static [u8] = b"MAKO-HLC";

    pub fn command(self) -> Result<Vec<u8>> {
        Ok([Self::TAG, &crate::wire::encode(&self)?].concat())
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let record: Self = crate::wire::decode(bytes)?;
        record.validate()?;
        Ok(record)
    }

    fn validate(self) -> Result<()> {
        if self == Self::default() || self.cutoff == MakoTimestamp::MAX {
            return Err(Error::new(ErrorCode::Corruption, "invalid history record"));
        }
        self.options
            .validate(false)
            .map_err(|e| Error::new(ErrorCode::Corruption, e))
    }
}

/// One witness for the latest ordered history command. Even a settings-only
/// change at time zero can outlive its predecessor and every suffix receipt.
/// A checkpoint authenticates this record and the separate native receipt.
#[cfg(feature = "logging")]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedHistory {
    pub record: Retained,
    /// Dense position in this database, also used by the native mark.
    pub position: raft_host::Position,
    /// Only shared logs have an envelope. Keep the standalone receipt
    /// byte-for-byte unchanged. The shared term equals the local term.
    #[serde(skip)]
    pub route: Option<(u64, u64)>,
    pub previous: [u8; 32],
    pub digest: [u8; 32],
}

#[cfg(feature = "logging")]
impl SavedHistory {
    pub fn mark(self) -> mako_storage_api::HistoryMark {
        (self.record.cutoff, self.position.index)
    }

    pub fn encode(self) -> Result<Vec<u8>> {
        #[cfg(feature = "rocksdb-engine")]
        if let Some((id, shared)) = self.route {
            return Ok(crate::log::group::envelope(
                id,
                &crate::wire::encode(&(shared, self))?,
            ));
        }
        crate::wire::encode(&self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        #[cfg(feature = "rocksdb-engine")]
        if bytes.starts_with(crate::log::group::TAG) {
            let (id, body) = crate::log::group::decode(bytes)
                .map_err(|e| Error::new(ErrorCode::Corruption, e))?;
            let (shared, mut saved): (u64, Self) = crate::wire::decode(body)?;
            saved.route = Some((id, shared));
            saved.record.validate()?;
            return Ok(saved);
        }
        let saved: Self = crate::wire::decode(bytes)?;
        saved.record.validate()?;
        Ok(saved)
    }

    #[cfg(feature = "rocksdb-engine")]
    pub fn belongs_to(self, id: u64, through: u64) -> bool {
        self == Self::default()
            || self.route.is_some_and(|(member, shared)| {
                sto_rocksdb::history::routed_receipt(
                    id,
                    member,
                    self.position.index,
                    shared,
                    through,
                )
            })
    }

    fn fingerprint(self) -> Result<[u8; 32]> {
        let command = self.record.command()?;
        #[cfg(feature = "rocksdb-engine")]
        if let Some((id, index)) = self.route {
            let envelope = crate::log::group::envelope(id, &command);
            let shared = raft_host::Position {
                index,
                term: self.position.term,
            };
            return Ok(
                raft_host::OrderedEntry::local(Some(&envelope)).fingerprint(shared, self.previous)
            );
        }
        Ok(
            raft_host::OrderedEntry::local(Some(&command))
                .fingerprint(self.position, self.previous),
        )
    }

    pub fn check(
        self,
        ((cutoff, index), native): mako_storage_api::HistoryEvidence,
        applied: raft_host::Position,
        base: u64,
        receipt: impl Fn(u64) -> Result<(u64, [u8; 32])>,
    ) -> Result<()> {
        if self.record.cutoff != cutoff || (index == 0) != (self == Self::default()) {
            return Err(Error::new(
                ErrorCode::Corruption,
                "journal and storage history cutoffs disagree",
            ));
        }
        if index > applied.index {
            return Err(Error::new(ErrorCode::Corruption, "history mark beyond applied prefix"));
        }
        let mismatch = || Error::new(
            ErrorCode::Corruption,
            "history settings disagree with journal receipt",
        );
        if index == 0 {
            return if native.is_none() { Ok(()) } else { Err(mismatch()) };
        }
        let expected = (self.position.term, self.digest);
        if self.position.index != index || self.position.term == 0 || self.position.term > applied.term
            || native != Some(expected)
            || self.fingerprint()? != self.digest
            || (index >= base && receipt(index)? != expected)
            || (index < base && self.position.term > receipt(base)?.0)
            || (index == 1 && self.previous != [0; 32])
            || (index > base.max(1) && receipt(index - 1)?.1 != self.previous)
        {
            return Err(mismatch());
        }
        Ok(())
    }
}

/// A later image may keep the same mark or contain a newer history
/// command strictly after the shorter image's entire prefix.
#[cfg(feature = "logging")]
pub(crate) fn compatible(
    live_position: u64,
    live: mako_storage_api::HistoryMark,
    image_position: u64,
    image: mako_storage_api::HistoryMark,
) -> bool {
    let (earlier_position, earlier, later) = if live_position <= image_position {
        (live_position, live, image)
    } else {
        (image_position, image, live)
    };
    live.1 <= live_position
        && image.1 <= image_position
        && (earlier == later || (later.1 > earlier_position && earlier.0 <= later.0))
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Scope {
    #[default]
    Disabled,
    #[cfg(feature = "logging")]
    Multiple,
    #[cfg(feature = "logging")]
    Single,
}

struct Pin {
    time: MakoTimestamp,
    term: Option<u64>,
    started: Instant,
    remote: Option<u64>,
}

#[derive(Default)]
struct Book {
    scope: Scope,
    configured: HistoryOptions,
    applied: Retained,
    next: u64,
    pins: BTreeMap<u64, Pin>,
    /// Rebuilt from existing final-copy receipts, never from the current
    /// time or from the presence of any particular migrated row.
    copies: BTreeMap<u64, MakoTimestamp>,
}

impl Book {
    fn sharded(&self) -> bool {
        #[cfg(feature = "logging")]
        {
            self.scope == Scope::Multiple
        }
        #[cfg(not(feature = "logging"))]
        {
            false
        }
    }

    fn register(&mut self, pin: Pin) -> Result<u64> {
        self.check_time(pin.time)?;
        let id = self.next;
        self.next = id
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "snapshot IDs exhausted"))?;
        self.pins.insert(id, pin);
        Ok(id)
    }

    fn check_grant(&self, generation: u64, at: MakoTimestamp) -> Result<()> {
        #[cfg(feature = "logging")]
        if self.sharded()
            && !sto_rocksdb::history::grant_readable(
                generation,
                self.copies.get(&generation).copied(),
                at,
            )
        {
            return Err(Error::new(
                ErrorCode::SnapshotTooOld,
                "snapshot predates the completed range copy",
            ));
        }
        #[cfg(not(feature = "logging"))]
        let _ = (generation, at);
        Ok(())
    }

    fn settings(&self) -> HistoryOptions {
        self.configured.update(self.applied.options)
    }

    fn max_age(&self) -> Duration {
        Duration::from_secs(
            self.settings()
                .max_snapshot_age_seconds
                .unwrap_or(DEFAULT_MAX_SNAPSHOT_AGE_SECONDS),
        )
    }

    fn check_time(&self, at: MakoTimestamp) -> Result<()> {
        let cut = self.applied.cutoff;
        #[cfg(feature = "logging")]
        let readable = sto_rocksdb::history::readable(cut, at);
        #[cfg(not(feature = "logging"))]
        let readable = at >= cut;
        if !readable {
            return Err(Error::new(
                ErrorCode::SnapshotTooOld,
                format!("snapshot {at:?} precedes history cutoff {cut:?}"),
            ));
        }
        Ok(())
    }

    fn active_term(&mut self, id: u64, at: MakoTimestamp) -> Result<Option<u64>> {
        self.check_time(at)?;
        let expired = || Error::new(ErrorCode::SnapshotTooOld, "read snapshot expired");
        let pin = self.pins.get(&id).ok_or_else(expired)?;
        debug_assert_eq!(pin.time, at);
        if self.scope != Scope::Disabled && pin.started.elapsed() >= self.max_age() {
            self.pins.remove(&id);
            return Err(expired());
        }
        Ok(pin.term)
    }

    #[cfg(feature = "logging")]
    fn expire(&mut self) {
        let limit = self.max_age();
        if self.scope != Scope::Disabled {
            self.pins.retain(|_, pin| pin.started.elapsed() < limit);
        }
    }
}

#[derive(Default)]
pub(crate) struct Registry(Mutex<Book>);

impl Registry {
    pub(crate) fn copied(&self, generation: u64, at: MakoTimestamp) {
        self.0.lock().copies.insert(generation, at);
    }

    pub(crate) fn check_route(
        &self,
        access: &crate::wire::Access,
        at: MakoTimestamp,
    ) -> Result<()> {
        access.route.map_or(Ok(()), |route| {
            self.0.lock().check_grant(route.ownership_version, at)
        })
    }
}

/// An HLC read boundary and its registration. Retain this lease for the
/// entire logical read, including all pages and all copies of ReadOptions.
pub struct SnapshotLease {
    boundary: ReadSnapshot,
    registry: Arc<Registry>,
    log: Weak<dyn CommitLog>,
    owner: u32,
    id: u64,
    shards: Option<shard::Peers>,
}

impl std::ops::Deref for SnapshotLease {
    type Target = ReadSnapshot;
    fn deref(&self) -> &Self::Target {
        &self.boundary
    }
}

impl Drop for SnapshotLease {
    fn drop(&mut self) {
        self.registry.0.lock().pins.remove(&self.id);
    }
}

impl SnapshotLease {
    /// A batch using this lease must discard all results if it cannot
    /// establish the boundary on any participating shard.
    pub fn is_sharded(&self) -> bool {
        self.shards.is_some()
    }

    /// The HLC and routing coordinates, without the authority to read.
    pub fn boundary(&self) -> ReadSnapshot {
        self.boundary
    }

    pub(crate) fn belongs_to(&self, store: &Store) -> bool {
        Arc::ptr_eq(&self.registry, &store.history)
    }

    /// Validate the entire result, including rows already buffered locally.
    pub fn check(&self) -> Result<()> {
        self.check_pins(true)
    }

    /// Check pin lifetime and routing during setup or cleanup. This cannot
    /// authorize a result. Use `check` after gathering the rows.
    pub fn check_registration(&self) -> Result<()> {
        self.check_pins(false)
    }

    fn check_pins(&self, confirm_leadership: bool) -> Result<()> {
        self.check_local()?;
        if let Some(peers) = &self.shards {
            let limit = peers.check()?;
            if confirm_leadership {
                // A partitioned coordinator can still think it leads. Like a
                // remote pin check, admit against a fresh quorum outside the
                // registry. The closed timestamp covers all internal pages.
                let permit = self.log()?.admit()?;
                permit.check()?;
                let mut book = self.registry.0.lock();
                if book.active_term(self.id, self.timestamp)? != permit.authority() {
                    book.pins.remove(&self.id);
                    return Err(Error::new(
                        ErrorCode::RouteChanged,
                        "snapshot authority changed",
                    ));
                }
            }
            // Both the peer calls and the local barrier count against the
            // lease. Recheck routing and lifetime after the last wait.
            self.check_local()?;
            self.check_remote_age(peers, limit)?;
        }
        Ok(())
    }

    fn log(&self) -> Result<Arc<dyn CommitLog>> {
        self.log
            .upgrade()
            .ok_or_else(|| Error::new(ErrorCode::Closed, "snapshot owner closed"))
    }

    pub(crate) fn check_local(&self) -> Result<()> {
        let term = self
            .registry
            .0
            .lock()
            .active_term(self.id, self.timestamp)?;
        if let Some(term) = term {
            let log = self.log()?;
            let status = log.replica_status(self.owner);
            if !status.healthy || !status.leader || status.term != term {
                // The first learner handoff holds admission exclusively until
                // the same single voter has carried its pins to the new term.
                // A check racing that handoff must wait for its outcome.
                let permit = log.admit().ok();
                let mut book = self.registry.0.lock();
                let current = book.active_term(self.id, self.timestamp)?;
                if !permit.as_ref().is_some_and(|p| p.authority() == current) {
                    book.pins.remove(&self.id);
                    return Err(Error::new(
                        ErrorCode::RouteChanged,
                        "snapshot authority changed",
                    ));
                }
            }
        }
        // A caller can inspect an already buffered page without starting
        // another transaction. It still belongs to the captured routing
        // generation and cannot continue across an ownership change.
        if let Some(version) = self.routing_version {
            let view = mako_sharding::runtime::runtime()
                .node(self.owner)
                .and_then(|node| node.admission_view())
                .map_err(crate::storage::shard_error)?;
            if !sto_core::protocol::verified::admission::historical_route(
                Some(version),
                Some(view.routing().version),
            ) {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    "snapshot routing generation changed; create a new snapshot",
                ));
            }
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn logged_history(&self) -> bool {
        self.history.0.lock().scope != Scope::Disabled
    }

    // Only a single shard can drop routing guards on a historical attempt.
    // A routed read still needs its epoch until the attempt finishes.
    pub(crate) fn local_history(&self) -> bool {
        #[cfg(feature = "logging")]
        {
            self.history.0.lock().scope == Scope::Single
        }
        #[cfg(not(feature = "logging"))]
        {
            false
        }
    }

    pub(crate) fn check_snapshot_time(&self, timestamp: MakoTimestamp) -> Result<()> {
        self.history.0.lock().check_time(timestamp)
    }

    pub fn read_snapshot(&self) -> Result<Arc<SnapshotLease>> {
        self.register_snapshot(None)
    }

    pub fn read_snapshot_at(&self, at: MakoTimestamp) -> Result<Arc<SnapshotLease>> {
        if !at.is_valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid snapshot timestamp"));
        }
        // Even a replica that cannot coordinate must report a pruned timestamp.
        self.history.0.lock().check_time(at)?;
        self.register_snapshot(Some(at))
    }

    fn register_snapshot(&self, requested: Option<MakoTimestamp>) -> Result<Arc<SnapshotLease>> {
        let protection = self.protect()?;
        let book = self.history.0.lock();
        // A caller selects from history already reached by this clock.
        // Never let an untrusted timestamp move the allocator into the future.
        let now = global_distributed()
            .reserve_after(book.applied.cutoff)
            .map_err(|e| Error::new(ErrorCode::Capacity, e.to_string()))?;
        let timestamp = requested.unwrap_or(now);
        if timestamp > now {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot timestamp is in the future",
            ));
        }
        let sharded = book.sharded();
        // Keep the admission permit, but never take the log gate under
        // the pin registry. Apply takes those locks in the opposite order.
        drop(book);
        if sharded {
            protection.close_history(timestamp)?;
        }
        let started = Instant::now();
        let id = self.history.0.lock().register(Pin {
            time: timestamp,
            term: protection.authority(),
            started,
            remote: None,
        })?;
        let lease = SnapshotLease {
            boundary: ReadSnapshot {
                timestamp,
                routing_version: protection.routing_version(),
            },
            registry: self.history.clone(),
            log: Arc::downgrade(&self.log),
            owner: self.owner,
            id,
            shards: sharded.then(|| shard::Peers::new(started)),
        };
        protection.check()?;
        Ok(Arc::new(lease))
    }
}

#[cfg(feature = "logging")]
impl Registry {
    pub fn configure(&self, scope: Scope, options: HistoryOptions) {
        let mut book = self.0.lock();
        book.scope = scope;
        book.configured = options;
    }

    pub fn restore(&self, state: Retained) -> Result<()> {
        let mut book = self.0.lock();
        if state.cutoff < book.applied.cutoff {
            return Err(Error::new(
                ErrorCode::Corruption,
                "history cutoff regressed on restore",
            ));
        }
        book.pins.clear();
        book.applied = state;
        global_distributed().observe(state.cutoff);
        Ok(())
    }

    pub fn apply(&self, state: Retained) {
        let mut book = self.0.lock();
        // Expiry is irreversible even if the next command raises the age.
        book.expire();
        book.applied = state;
        global_distributed().observe(state.cutoff);
        book.expire();
    }

    pub fn change(&self, options: HistoryOptions) -> Result<Retained> {
        let book = self.0.lock();
        if book.scope == Scope::Disabled || options == HistoryOptions::default() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "history settings require a logged RocksDB image and at least one change",
            ));
        }
        options
            .validate(book.scope == Scope::Multiple)
            .map_err(|e| Error::new(ErrorCode::Invalid, e))?;
        Ok(Retained {
            cutoff: book.applied.cutoff,
            options: book.applied.options.update(options),
        })
    }

    /// The direct singleton and the new Raft singleton are the same sole
    /// voter. The admission and coordinator guards span both barriers.
    pub fn handoff(&self, from: u64, to: u64) {
        let mut book = self.0.lock();
        book.expire();
        for pin in book.pins.values_mut() {
            if pin.term == Some(from) {
                pin.term = Some(to);
            }
        }
    }

    pub fn status(
        &self,
        leader: bool,
        term: u64,
        unfinished: Option<MakoTimestamp>,
        active: bool,
    ) -> HistoryStatus {
        let mut book = self.0.lock();
        book.expire();
        // Status may race an in-place singleton handoff. Only a leader
        // holding admission can discard registrations from previous terms.
        let valid = book
            .pins
            .values()
            .filter(|p| p.term.is_none_or(|t| leader && t == term));
        let open_snapshots = valid.clone().count() as u64;
        let oldest = valid.min_by_key(|p| (p.time, p.started));
        let window = if book.scope != Scope::Disabled {
            book.settings().window.unwrap_or_default()
        } else {
            HistoryWindow::KeepAll
        };
        let held_by = match book.scope {
            Scope::Disabled => HistoryLimit::Disabled,
            _ if !leader => HistoryLimit::Replica,
            _ if window == HistoryWindow::KeepAll => HistoryLimit::KeepAll,
            _ => {
                let limit = boundary(window, SystemTime::now()).unwrap_or_default();
                let pin = oldest.map_or(limit, |p| p.time.min(limit));
                if unfinished.is_some_and(|t| t <= pin) {
                    HistoryLimit::UnfinishedTransaction
                } else if oldest.is_some_and(|p| p.time <= limit) {
                    HistoryLimit::OpenSnapshot
                } else if active {
                    HistoryLimit::ActiveTransaction
                } else {
                    HistoryLimit::Window
                }
            }
        };
        HistoryStatus {
            cutoff: book.applied.cutoff,
            window,
            max_snapshot_age_seconds: book.max_age().as_secs(),
            oldest_snapshot: oldest.map(|p| p.time),
            oldest_snapshot_age_seconds: oldest.map(|p| p.started.elapsed().as_secs()),
            open_snapshots,
            oldest_unfinished: unfinished,
            held_by,
        }
    }

    pub fn advance(
        &self,
        term: u64,
        unfinished: Option<MakoTimestamp>,
        now: SystemTime,
    ) -> Option<Retained> {
        let mut book = self.0.lock();
        book.expire();
        book.pins.retain(|_, p| p.term.is_none_or(|t| t >= term));
        if book.scope == Scope::Disabled {
            return None;
        }
        let old = book.applied;
        let limit = match book.settings().window.unwrap_or_default() {
            HistoryWindow::Seconds(0) => global_distributed().reserve_after(old.cutoff).ok(),
            window => boundary(window, now),
        };
        let pin = book.pins.values().map(|p| p.time).min();
        let cutoff = sto_rocksdb::history::choose_cutoff(old.cutoff, limit, pin, unfinished);
        (cutoff > old.cutoff).then_some(Retained { cutoff, ..old })
    }
}

/// A cheap scheduling hint, never used for application. Recompute the
/// actual boundary under admission and the current term's read barrier.
/// Space out MANIFEST edits for a long window, but catch up immediately
/// after shortening it and when we reach the last known write.
#[cfg(feature = "logging")]
pub(crate) fn due(status: HistoryStatus, clock: MakoTimestamp) -> bool {
    let HistoryWindow::Seconds(seconds) = status.window else {
        return false;
    };
    if clock <= status.cutoff {
        return false;
    }
    let limit = boundary(status.window, SystemTime::now());
    let next = sto_rocksdb::history::choose_cutoff(
        status.cutoff,
        limit,
        status.oldest_snapshot,
        status.oldest_unfinished,
    );
    let step_us = (seconds / 20).min(30) * 1_000_000;
    next > status.cutoff
        && (next >= clock
            || status.cutoff.is_zero()
            || next.physical_us() - status.cutoff.physical_us() >= step_us)
}

/// Positive windows use leader wall time. A zero window imposes no
/// wall-clock limit, even after a backward jump. Only the actual proposal
/// reserves an HLC tick, so the MAX hint can never become a cutoff.
#[cfg(feature = "logging")]
fn boundary(window: HistoryWindow, now: SystemTime) -> Option<MakoTimestamp> {
    let HistoryWindow::Seconds(seconds) = window else {
        return None;
    };
    if seconds == 0 {
        return Some(MakoTimestamp::MAX);
    }
    let now = u64::try_from(now.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_micros()).ok()?;
    MakoTimestamp::new(now.checked_sub(seconds.checked_mul(1_000_000)?)?, 0, 1)
}

#[cfg(all(test, feature = "logging"))]
mod tests {
    use super::*;

    #[cfg(feature = "rocksdb-engine")]
    #[test]
    fn standalone_and_routed_receipts_have_disjoint_encodings() {
        let mut saved = SavedHistory {
            record: Retained {
                cutoff: MakoTimestamp::new(u64::from_be_bytes(*crate::log::group::TAG), 0, 22)
                    .unwrap(),
                options: HistoryOptions {
                    window: Some(HistoryWindow::Seconds(300)),
                    max_snapshot_age_seconds: Some(600),
                },
            },
            position: raft_host::Position { index: 1, term: 1 },
            ..Default::default()
        };
        saved.digest = saved.fingerprint().unwrap();
        let standalone = saved.encode().unwrap();
        // Even a cutoff whose first bytes match the group tag follows
        // the existing wire version in a standalone database.
        assert!(standalone
            .strip_prefix(&crate::wire::VERSION.to_le_bytes())
            .unwrap()
            .starts_with(crate::log::group::TAG));
        assert!(!standalone.starts_with(crate::log::group::TAG));
        assert_eq!(
            standalone,
            crate::wire::encode(&(saved.record, saved.position, saved.previous, saved.digest))
                .unwrap()
        );
        assert_eq!(SavedHistory::decode(&standalone).unwrap(), saved);

        // Even the largest standalone receipt is shorter than the
        // smallest routed one. Both encodings must consume all bytes.
        saved.record.options = HistoryOptions::default();
        saved.route = Some((22, 7));
        saved.digest = saved.fingerprint().unwrap();
        let routed = saved.encode().unwrap();
        assert!(routed.len() > standalone.len());
        assert!(routed.starts_with(crate::log::group::TAG));
        assert!(crate::wire::decode::<SavedHistory>(&routed).is_err());
        assert_eq!(SavedHistory::decode(&routed).unwrap(), saved);
    }

    #[test]
    fn zero_window_reports_protections_even_if_the_clock_went_back() {
        let registry = Registry::default();
        registry.configure(
            Scope::Single,
            HistoryOptions {
                window: Some(HistoryWindow::Seconds(0)),
                max_snapshot_age_seconds: Some(u64::MAX),
            },
        );
        // An existing registration and vote can be ahead of today's wall
        // clock after a correction. The zero-window allocator observes both.
        let future = MakoTimestamp::new(u64::MAX - 1, 0, 1).unwrap();
        registry.0.lock().pins.insert(
            1,
            Pin {
                time: future,
                term: Some(1),
                started: Instant::now(),
                remote: None,
            },
        );
        let status = registry.status(true, 1, None, false);
        assert_eq!(status.open_snapshots, 1);
        assert_eq!(status.max_snapshot_age_seconds, u64::MAX);
        assert_eq!(status.held_by, HistoryLimit::OpenSnapshot);
        assert_eq!(
            registry.status(true, 1, Some(future), false).held_by,
            HistoryLimit::UnfinishedTransaction
        );
    }

    #[test]
    fn forward_clock_step_expires_unpinned_history_and_correction_cannot_restore_it() {
        let registry = Registry::default();
        registry.configure(Scope::Single, HistoryOptions::default());
        let wall = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let time = |seconds: u64| MakoTimestamp::new(seconds * 1_000_000, 0, 1).unwrap();
        let initial = registry.advance(1, None, wall(1000)).unwrap();
        assert_eq!(initial.cutoff, time(700));
        registry.apply(initial);
        registry.0.lock().pins.insert(
            1,
            Pin {
                time: time(950),
                term: Some(1),
                started: Instant::now(),
                remote: None,
            },
        );
        let pinned = registry.advance(1, None, wall(4600)).unwrap();
        assert_eq!(pinned.cutoff, time(950));
        registry.apply(pinned);
        registry.0.lock().pins.remove(&1);
        let ahead = registry.advance(1, None, wall(4600)).unwrap();
        assert_eq!(ahead.cutoff, time(4300));
        registry.apply(ahead);
        // A corrected clock or slower successor cannot reverse the advance.
        for seconds in [1000, 4599, 4600] {
            assert!(registry.advance(2, None, wall(seconds)).is_none());
        }
        assert!(registry.0.lock().check_time(time(1000)).is_err());
        assert_eq!(
            registry.advance(2, None, wall(4601)).unwrap().cutoff,
            time(4301)
        );
    }
}
