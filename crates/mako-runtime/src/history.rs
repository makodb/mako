//! Local, revocable HLC pins. A pin does not hold a worker, a RocksDB
//! sequence snapshot or a migration lease between pages. The transaction
//! permit covers registration, and each read rechecks its term and lifetime.
use crate::{
    storage::{CommitLog, Store},
    wire::{Error, ErrorCode, HistoryOptions, ReadSnapshot, Result},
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

#[cfg(feature = "logging")]
use crate::wire::{HistoryLimit, HistoryStatus, HistoryWindow};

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
        if record == Self::default() || record.cutoff == MakoTimestamp::MAX {
            return Err(Error::new(ErrorCode::Corruption, "invalid history record"));
        }
        record
            .options
            .validate(false)
            .map_err(|e| Error::new(ErrorCode::Corruption, e))?;
        Ok(record)
    }

    /// Tie even a settings-only update at time zero to its ordered command.
    /// This is a direct DB position, never a composite group's local index.
    pub fn check(
        self,
        (cutoff, index): mako_storage_api::HistoryMark,
        applied: u64,
        receipt: impl FnOnce(u64) -> Result<(u64, [u8; 32])>,
    ) -> Result<()> {
        if self.cutoff != cutoff || (index == 0) != (self == Self::default()) {
            return Err(Error::new(
                ErrorCode::Corruption,
                "journal and storage history cutoffs disagree",
            ));
        }
        if index > applied {
            return Err(Error::new(
                ErrorCode::Corruption,
                "history mark beyond applied prefix",
            ));
        }
        if index != 0 {
            let (term, digest) = receipt(index)?;
            let command = self.command()?;
            let position = raft_host::Position { index, term };
            if term == 0
                || raft_host::OrderedEntry::local(Some(&command)).fingerprint(position, [0; 32])
                    != digest
            {
                return Err(Error::new(
                    ErrorCode::Corruption,
                    "history settings disagree with journal receipt",
                ));
            }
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
}

#[derive(Default)]
struct Book {
    scope: Scope,
    configured: HistoryOptions,
    applied: Retained,
    next: u64,
    pins: BTreeMap<u64, Pin>,
}

impl Book {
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

/// A relaxed read boundary and its registration. Retain this lease for the
/// entire logical read, including all pages and all copies of ReadOptions.
pub struct SnapshotLease {
    boundary: ReadSnapshot,
    registry: Arc<Registry>,
    log: Weak<dyn CommitLog>,
    owner: u32,
    id: u64,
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
    pub fn check(&self) -> Result<()> {
        let term = self
            .registry
            .0
            .lock()
            .active_term(self.id, self.timestamp)?;
        if let Some(term) = term {
            let log = self
                .log
                .upgrade()
                .ok_or_else(|| Error::new(ErrorCode::Closed, "snapshot owner closed"))?;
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
        Ok(())
    }
}

impl Store {
    pub(crate) fn check_snapshot_time(&self, timestamp: MakoTimestamp) -> Result<()> {
        self.history.0.lock().check_time(timestamp)
    }

    pub fn read_snapshot(&self) -> Result<SnapshotLease> {
        self.register_snapshot(None)
    }

    pub fn read_snapshot_at(&self, at: MakoTimestamp) -> Result<SnapshotLease> {
        if !at.is_valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid snapshot timestamp"));
        }
        // Even a replica that cannot coordinate must report a pruned timestamp.
        self.history.0.lock().check_time(at)?;
        self.register_snapshot(Some(at))
    }

    fn register_snapshot(&self, requested: Option<MakoTimestamp>) -> Result<SnapshotLease> {
        let protection = self.protect()?;
        let mut book = self.history.0.lock();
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
        book.check_time(timestamp)?;
        let id = book.next;
        book.next = id
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "snapshot IDs exhausted"))?;
        book.pins.insert(
            id,
            Pin {
                time: timestamp,
                term: protection.authority(),
                started: Instant::now(),
            },
        );
        let lease = SnapshotLease {
            boundary: ReadSnapshot {
                timestamp,
                routing_version: protection.routing_version(),
            },
            registry: self.history.clone(),
            log: Arc::downgrade(&self.log),
            owner: self.owner,
            id,
        };
        drop(book);
        protection.check()?;
        Ok(lease)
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
        book.expire();
    }

    pub fn change(&self, options: HistoryOptions) -> Result<Retained> {
        let book = self.0.lock();
        if book.scope == Scope::Disabled || options == HistoryOptions::default() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "history settings require an ordinary RocksDB database and at least one change",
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
        let window = if book.scope == Scope::Single {
            book.settings().window.unwrap_or_default()
        } else {
            HistoryWindow::KeepAll
        };
        let held_by = match book.scope {
            Scope::Disabled => HistoryLimit::Disabled,
            Scope::Multiple => HistoryLimit::SeveralShards,
            _ if !leader => HistoryLimit::Replica,
            _ if window == HistoryWindow::KeepAll => HistoryLimit::KeepAll,
            _ => {
                let limit = boundary(window).unwrap_or_default();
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

    pub fn advance(&self, term: u64, unfinished: Option<MakoTimestamp>) -> Option<Retained> {
        let mut book = self.0.lock();
        book.expire();
        book.pins.retain(|_, p| p.term.is_none_or(|t| t >= term));
        if book.scope != Scope::Single {
            return None;
        }
        let old = book.applied;
        let limit = match book.settings().window.unwrap_or_default() {
            HistoryWindow::Seconds(0) => global_distributed().reserve_after(old.cutoff).ok(),
            window => boundary(window),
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
    let limit = if seconds == 0 {
        Some(MakoTimestamp::MAX)
    } else {
        boundary(status.window)
    };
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

/// Use leader wall time for a positive window. Status uses the whole
/// microsecond for zero. Only the actual proposal reserves an HLC tick.
#[cfg(feature = "logging")]
fn boundary(window: HistoryWindow) -> Option<MakoTimestamp> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let HistoryWindow::Seconds(seconds) = window else {
        return None;
    };
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_micros(),
    )
    .ok()?;
    if seconds == 0 {
        MakoTimestamp::new(now, u32::MAX, u32::MAX)
    } else {
        MakoTimestamp::new(now.checked_sub(seconds.checked_mul(1_000_000)?)?, 0, 1)
    }
}
