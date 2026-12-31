//! The direct journal owns a prefix on disk. This FIFO owns only reusable
//! suffixes. No lock in this module may acquire a host or application lock.
use crate::{AdmissionError, HostError, Position};
use parking_lot::{Condvar, Mutex};
use raft_store::rocks::WalBarrier;
use std::{
    collections::VecDeque,
    mem::size_of,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, OnceLock,
    },
};

pub const DEFAULT_LOG_CACHE_BYTES: usize = 256 << 20;
pub const DEFAULT_LOG_CACHE_ENTRIES: usize = 256 << 10;

#[derive(Clone, Copy)]
struct Limits {
    bytes: usize,
    entries: usize,
}

/// Change the process-wide direct log cache. A shrink cannot revoke a
/// writer's reservation. Retry Busy after the outstanding applications finish.
pub fn set_log_cache_limits(bytes: usize, entries: usize) -> Result<(), HostError> {
    if bytes == 0 || entries == 0 {
        return Err(HostError::Unavailable(
            "log cache limits must be positive".into(),
        ));
    }
    pool().resize(Limits { bytes, entries })
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        Pool::new(Limits {
            bytes: DEFAULT_LOG_CACHE_BYTES,
            entries: DEFAULT_LOG_CACHE_ENTRIES,
        })
    })
}

#[cfg(test)]
pub(crate) fn occupancy() -> (usize, usize) {
    let ring = pool().ring.lock();
    (ring.bytes(), ring.count())
}

// An Arc identifies a single *open*, including when a restored copy has
// the same group number. No stale slot can alias a reopened database.
struct Owner {
    group: u64,
    wal: Option<WalBarrier>,
    applied: AtomicU64,
    synced: AtomicU64,
}

struct Slot {
    owner: Arc<Owner>,
    at: Position,
    digest: [u8; 32],
    raw: Vec<u8>,
}

struct Ring {
    limits: Limits,
    ready: VecDeque<Slot>,
    // Active writers reserve both payload capacity and one slot before
    // persistence. Their bytes are borrowed by apply, never on the FIFO.
    pinned: usize,
    failed: usize,
    payload: usize,
    ticket: u64,
    serving: u64,
}

impl Ring {
    fn count(&self) -> usize {
        self.ready.len() + self.pinned
    }

    fn bytes(&self) -> usize {
        self.payload + self.ready.capacity() * size_of::<Slot>()
    }

    /// Charge the actual allocation, including slack in the circular array.
    /// Grow geometrically when possible. A single legal command can occupy
    /// the cache by itself even if it exceeds the entire byte allowance.
    fn fit(&mut self, limits: Limits, new: Option<usize>) -> bool {
        let count = self.count() + usize::from(new.is_some());
        let payload = self.payload.saturating_add(new.unwrap_or_default());
        let room = (limits.bytes.saturating_sub(payload) / size_of::<Slot>()).min(limits.entries);
        let outstanding = new.is_some() || self.pinned == 1;
        if !crate::retention::cache_fits(count, room, limits.entries, outstanding) {
            return false;
        }
        let maximum = room.max(count);
        if self.ready.capacity() > maximum {
            self.ready.shrink_to(count.max(maximum / 2));
        }
        if self.ready.capacity() < count {
            let target = count.saturating_mul(2).min(maximum);
            self.ready.reserve_exact(target - self.ready.len());
        }
        true
    }

    fn remove(&mut self, owner: &Arc<Owner>, through: u64, mut take: impl FnMut(Slot)) {
        // Keep other databases' order intact. Walk the queue once on a
        // checkpoint, close or handoff, never on the append fast path.
        for _ in 0..self.ready.len() {
            let slot = self.ready.pop_front().unwrap();
            if Arc::ptr_eq(owner, &slot.owner) && slot.at.index <= through {
                self.payload -= slot.raw.capacity();
                take(slot);
            } else {
                self.ready.push_back(slot);
            }
        }
    }
}

struct Pool {
    ring: Mutex<Ring>,
    changed: Condvar,
}

impl Pool {
    fn new(limits: Limits) -> Self {
        Self {
            ring: Mutex::new(Ring {
                limits,
                ready: VecDeque::new(),
                pinned: 0,
                failed: 0,
                payload: 0,
                ticket: 0,
                serving: 0,
            }),
            changed: Condvar::new(),
        }
    }

    /// Never hold the budget lock over disk I/O. One sync covers all
    /// entries already applied by this writer when the sync began.
    fn evict(&self, ring: &mut parking_lot::MutexGuard<'_, Ring>) -> std::io::Result<bool> {
        let Some(slot) = ring.ready.front() else {
            return Ok(false);
        };
        if let Some(wal) = &slot.owner.wal {
            if slot.at.index > slot.owner.synced.load(Ordering::Acquire) {
                let owner = slot.owner.clone();
                let through = owner.applied.load(Ordering::Acquire);
                let wal = wal.clone();
                parking_lot::MutexGuard::unlocked(ring, || wal.sync())?;
                owner.synced.fetch_max(through, Ordering::Release);
                // A concurrent trim may have removed this owner entirely.
                return Ok(true);
            }
        }
        let applied = slot.owner.applied.load(Ordering::Acquire);
        let durable = slot.owner.synced.load(Ordering::Acquire);
        if !crate::retention::may_evict(slot.at.index, durable, applied) {
            return Err(std::io::Error::other("log cache entry not durably applied"));
        }
        let old = ring.ready.pop_front().unwrap();
        ring.payload -= old.raw.capacity();
        crate::runtime::checkpoint_point(old.owner.group, "direct.evicted");
        Ok(true)
    }

    fn resize(&self, limits: Limits) -> Result<(), HostError> {
        let mut ring = self.ring.lock();
        while !ring.fit(limits, None) {
            if !self.evict(&mut ring)? {
                return Err(HostError::Busy(
                    "log cache pinned by outstanding writes".into(),
                ));
            }
        }
        ring.limits = limits;
        self.changed.notify_all();
        Ok(())
    }
}

pub(super) struct Cache {
    pool: &'static Pool,
    owner: Arc<Owner>,
    forcing: Mutex<()>,
    waiting: AtomicUsize,
    // A failed apply fences this journal. Do not evict its command or
    // make another database wait forever for an apply that cannot finish.
    failed: Mutex<Option<Vec<u8>>>,
}

pub(super) const WAITING: &str = "log limit reached, waiting for durable application";

impl Cache {
    pub fn new(group: u64, wal: Option<WalBarrier>) -> Self {
        Self {
            pool: pool(),
            owner: Arc::new(Owner {
                group,
                wal,
                applied: AtomicU64::new(0),
                synced: AtomicU64::new(0),
            }),
            waiting: AtomicUsize::new(0),
            forcing: Mutex::new(()),
            failed: Mutex::new(None),
        }
    }

    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Acquire) != 0
    }

    /// Snapshot the requested prefix before joining the queue. A single
    /// SyncWAL covers all the callers already waiting when it starts. New
    /// appends can proceed during the sync and join the next one.
    pub fn force(&self) -> std::io::Result<()> {
        let wanted = self.owner.applied.load(Ordering::Acquire);
        let _forcing = self.forcing.lock();
        if self.owner.synced.load(Ordering::Acquire) < wanted {
            let applied = self.owner.applied.load(Ordering::Acquire);
            let wal = self.owner.wal.as_ref().expect("deferred journal");
            wal.sync_live()?;
            self.owner.synced.fetch_max(applied, Ordering::Release);
        }
        Ok(())
    }

    pub fn reserve(&self, bytes: usize) -> Result<Reservation<'_>, AdmissionError> {
        let mut ring = self.pool.ring.lock();
        let ticket = ring.ticket;
        ring.ticket = ticket.wrapping_add(1);
        let mut waiting = false;
        let result = loop {
            if ticket == ring.serving {
                let limits = ring.limits;
                if ring.fit(limits, Some(bytes)) {
                    ring.pinned += 1;
                    ring.payload += bytes;
                    break Ok(Reservation {
                        cache: self,
                        bytes,
                        active: true,
                    });
                }
                match self.pool.evict(&mut ring) {
                    Ok(true) => continue,
                    Err(error) => break Err(AdmissionError::Unavailable(error.to_string())),
                    Ok(false) if ring.failed != 0 && ring.failed == ring.pinned => {
                        break Err(AdmissionError::Unavailable(
                            "log cache pinned by a failed application, recovery required".into(),
                        ))
                    }
                    Ok(false) => {}
                }
            }
            if !waiting {
                self.waiting.fetch_add(1, Ordering::Release);
                waiting = true;
            }
            self.pool.changed.wait(&mut ring);
        };
        if waiting {
            self.waiting.fetch_sub(1, Ordering::Release);
        }
        ring.serving = ticket.wrapping_add(1);
        self.pool.changed.notify_all();
        result
    }

    pub fn fingerprint(&self, at: Position) -> Option<[u8; 32]> {
        let ring = self.pool.ring.lock();
        ring.ready
            .iter()
            .rev()
            .find(|slot| slot.at == at && Arc::ptr_eq(&self.owner, &slot.owner))
            .map(|slot| slot.digest)
    }

    pub fn trim(&self, through: u64) {
        self.pool.ring.lock().remove(&self.owner, through, drop);
        self.pool.changed.notify_all();
    }

    pub fn take(&self, last: u64) -> Result<Vec<(u64, Vec<u8>)>, HostError> {
        let mut suffix = Vec::new();
        let mut end = None;
        let mut gap = false;
        self.pool.ring.lock().remove(&self.owner, u64::MAX, |slot| {
            gap |= end.is_some_and(|i| slot.at.index != i + 1);
            end = Some(slot.at.index);
            suffix.push((slot.at.term, slot.raw));
        });
        self.pool.changed.notify_all();
        if gap || end.is_some_and(|i| i != last) {
            return Err(HostError::Corruption(
                "non-contiguous direct log cache".into(),
            ));
        }
        Ok(suffix)
    }

    // Limit the temporary dense representation used only by the Raft
    // restore path. A tighter user budget should force an earlier cut.
    pub fn needs_cut(&self, bytes: u64, entries: u64) -> bool {
        let limits = self.pool.ring.lock().limits;
        bytes > limits.bytes.min(16 << 20) as u64 || entries > limits.entries.min(16 << 10) as u64
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        let mut ring = self.pool.ring.lock();
        ring.remove(&self.owner, u64::MAX, drop);
        if let Some(raw) = self.failed.get_mut().take() {
            ring.pinned -= 1;
            ring.failed -= 1;
            ring.payload -= raw.capacity();
            if ring.count() == 0 && ring.bytes() > ring.limits.bytes {
                ring.ready.shrink_to_fit();
            }
        }
        self.pool.changed.notify_all();
    }
}

pub(super) struct Reservation<'a> {
    cache: &'a Cache,
    bytes: usize,
    active: bool,
}

impl Reservation<'_> {
    pub fn applied(mut self, at: Position, raw: Vec<u8>, digest: [u8; 32]) -> Result<(), String> {
        let mut ring = self.cache.pool.ring.lock();
        debug_assert_eq!(raw.capacity(), self.bytes);
        self.cache.owner.applied.store(at.index, Ordering::Release);
        // A solitary oversize write must not leave us over budget after
        // apply. Keep the pin across the weak writer's durability barrier.
        if let Some(wal) = &self.cache.owner.wal {
            if ring.bytes() > ring.limits.bytes {
                if let Err(error) = parking_lot::MutexGuard::unlocked(&mut ring, || wal.sync()) {
                    drop(ring);
                    self.fence(raw);
                    return Err(error.to_string());
                }
                self.cache.owner.synced.store(at.index, Ordering::Release);
            }
        } else {
            self.cache.owner.synced.store(at.index, Ordering::Release);
        }
        ring.pinned -= 1;
        ring.ready.push_back(Slot {
            owner: self.cache.owner.clone(),
            at,
            digest,
            raw,
        });
        self.active = false;
        // Don't retain an oversize synced entry past its only required use.
        if ring.bytes() > ring.limits.bytes {
            self.cache
                .pool
                .evict(&mut ring)
                .expect("synced oversize entry");
            if ring.bytes() > ring.limits.bytes {
                ring.ready.shrink_to_fit();
            }
        }
        self.cache.pool.changed.notify_all();
        Ok(())
    }

    pub fn fence(mut self, raw: Vec<u8>) {
        let mut ring = self.cache.pool.ring.lock();
        *self.cache.failed.lock() = Some(raw);
        ring.failed += 1;
        self.active = false;
        self.cache.pool.changed.notify_all();
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut ring = self.cache.pool.ring.lock();
            ring.pinned -= 1;
            ring.payload -= self.bytes;
            if ring.count() == 0 && ring.bytes() > ring.limits.bytes {
                ring.ready.shrink_to_fit();
            }
            self.cache.pool.changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(pool: &'static Pool, group: u64) -> Cache {
        let mut cache = Cache::new(group, None);
        cache.pool = pool;
        cache
    }

    fn write(cache: &Cache, index: u64, bytes: usize) {
        let mut raw = Vec::with_capacity(bytes);
        raw.push(index as u8);
        let at = Position { index, term: 1 };
        cache
            .reserve(raw.capacity())
            .unwrap()
            .applied(at, raw, [index as u8; 32])
            .unwrap();
    }

    #[test]
    fn charges_capacity_and_slots_and_keeps_newest_per_open() {
        static POOL: OnceLock<Pool> = OnceLock::new();
        let bytes = 3 * (size_of::<Slot>() + 32);
        let pool = POOL.get_or_init(|| {
            Pool::new(Limits {
                bytes,
                entries: 100,
            })
        });
        // Equal group labels do not grant access to another handle's rows.
        let a = cache(pool, 7);
        let b = cache(pool, 7);
        for i in 1..=5000 {
            write(&a, i, 32);
            write(&b, i, 32);
            let ring = pool.ring.lock();
            assert_eq!(ring.count(), 3.min(2 * i as usize));
            assert!(ring.bytes() <= bytes);
            assert_eq!(ring.payload, 32 * ring.count());
        }
        let at = Position {
            index: 4999,
            term: 1,
        };
        assert_eq!(a.fingerprint(at), None);
        assert_eq!(b.fingerprint(at), Some([4999_u64 as u8; 32]));
        assert_eq!(a.take(5000).unwrap(), vec![(1, vec![5000_u64 as u8])]);
        pool.resize(Limits { bytes, entries: 1 }).unwrap();
        assert_eq!(b.fingerprint(at), None);
        assert_eq!(pool.ring.lock().count(), 1);
        write(&a, 5001, bytes * 2);
        assert_eq!(pool.ring.lock().count(), 0);
        assert!(pool.ring.lock().bytes() <= bytes);
        write(&a, 5002, 32);
        a.trim(5002);
        assert_eq!(pool.ring.lock().count(), 0);
        pool.resize(Limits {
            bytes: 1,
            entries: 1,
        })
        .unwrap();
        drop(a.reserve(1024).unwrap());
        assert_eq!(pool.ring.lock().bytes(), 0);
    }

    #[test]
    fn pressure_cannot_revoke_a_pin_or_wait_forever_on_failed_apply() {
        static POOL: OnceLock<Pool> = OnceLock::new();
        let pool = POOL.get_or_init(|| {
            Pool::new(Limits {
                bytes: 4096,
                entries: 2,
            })
        });
        let a = cache(pool, 3);
        let b = cache(pool, 4);
        let first = a.reserve(113).unwrap();
        let other = b.reserve(113).unwrap();
        assert!(matches!(
            pool.resize(Limits {
                bytes: 4096,
                entries: 1
            }),
            Err(HostError::Busy(_))
        ));
        assert_eq!(pool.ring.lock().bytes(), 226 + 2 * size_of::<Slot>());
        drop(other);
        pool.resize(Limits {
            bytes: 4096,
            entries: 1,
        })
        .unwrap();
        first.fence(vec![0; 113]);
        assert!(matches!(
            b.reserve(113),
            Err(AdmissionError::Unavailable(_))
        ));
        assert_eq!(pool.ring.lock().pinned, 1);
        drop(a);
        write(&b, 1, 113);
        assert_eq!(pool.ring.lock().pinned, 0);
    }

    #[test]
    fn concurrent_barriers_cover_one_prefix_and_never_credit_a_failed_sync() {
        use raft_store::{
            base::{Base, Op},
            rocks::RocksBase,
        };
        static POOL: OnceLock<Pool> = OnceLock::new();
        let path = std::env::temp_dir().join(format!("raft-local-sync-{}", std::process::id()));
        let mut disk = RocksBase::open_journal(&path, true, true).unwrap();
        let mut cache = Cache::new(1, disk.local_wal());
        cache.pool = POOL.get_or_init(|| {
            Pool::new(Limits {
                bytes: 4096,
                entries: 16,
            })
        });
        for i in 1..=8 {
            disk.append_unforced(&[Op::Put(vec![i], vec![i; 32])])
                .unwrap();
            write(&cache, u64::from(i), 32);
        }
        assert_eq!(cache.owner.synced.load(Ordering::Acquire), 0);
        let ready = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    ready.wait();
                    cache.force().unwrap();
                    assert_eq!(cache.owner.synced.load(Ordering::Acquire), 8);
                });
            }
        });

        disk.append_unforced(&[Op::Put(vec![9], vec![9; 32])])
            .unwrap();
        write(&cache, 9, 32);
        drop(disk);
        // Cache eviction can release a closed owner's memory. A writer
        // waiting for a newer acknowledgement must still get an error.
        assert!(cache.force().is_err());
        assert_eq!(cache.owner.synced.load(Ordering::Acquire), 8);
        drop(cache);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn async_pressure_syncs_the_oldest_owner_before_eviction() {
        use raft_store::{
            base::{Base, Op},
            rocks::RocksBase,
        };
        static POOL: OnceLock<Pool> = OnceLock::new();
        let pool = POOL.get_or_init(|| {
            Pool::new(Limits {
                bytes: 4096,
                entries: 2,
            })
        });
        let path = std::env::temp_dir().join(format!("raft-wal-barrier-{}", std::process::id()));
        let mut disk = RocksBase::open_journal(&path, true, false).unwrap();
        let mut a = Cache::new(1, disk.pending_wal());
        assert!(a.owner.wal.is_some());
        a.pool = pool;
        let b = cache(pool, 2);
        for i in 1..=2 {
            disk.persist(&[Op::Put(vec![i], vec![i; 32])]).unwrap();
            write(&a, i as u64, 32);
        }
        assert_eq!(a.owner.synced.load(Ordering::Acquire), 0);
        write(&b, 1, 32);
        assert_eq!(a.owner.synced.load(Ordering::Acquire), 2);
        assert!(a.fingerprint(Position { index: 1, term: 1 }).is_none());
        assert!(a.fingerprint(Position { index: 2, term: 1 }).is_some());
        pool.resize(Limits {
            bytes: 1,
            entries: 1,
        })
        .unwrap();
        disk.persist(&[Op::Put(vec![3], vec![3; 32])]).unwrap();
        write(&a, 3, 32);
        assert_eq!(a.owner.synced.load(Ordering::Acquire), 3);
        assert_eq!(pool.ring.lock().bytes(), 0);
        drop(a);
        drop(disk);
        std::fs::remove_dir_all(path).unwrap();
    }
}
