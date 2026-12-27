//! Bounded ownership of exports, activated by their original participant's
//! completion and independent of 2PC lanes. Callers provide monotone ticks and
//! the payload's authority checks. Data views retain their snapshot and routing
//! protection; connection membership uses a separate registry without data pins.
//! This registry never recaptures storage or decides a transaction. Each server
//! and export domain must use a fresh, nonzero incarnation.
use super::{
    journal::{Outcome, TransactionId},
    verified::read_lease::{self as core, Lease, Phase},
    wire::{Error, ErrorCode, Result},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_READ_LEASES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Id {
    pub owner: u32,
    pub incarnation: u64,
    pub serial: u64,
}

/// The exact participant that supplied this base. Only completion of this
/// attempt may activate it, even if the owning transaction lane was reused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Origin {
    pub transaction: TransactionId,
    pub participant_lease: u64,
    pub term: u32,
}

struct Entry<T> {
    origin: Origin,
    lease: Lease,
    payload: T,
}

pub struct Registry<T> {
    owner: u32,
    incarnation: u64,
    next: u64,
    capacity: usize,
    now: u64,
    entries: BTreeMap<u64, Entry<T>>,
}

impl<T> Registry<T> {
    pub fn new(owner: u32, incarnation: u64, capacity: usize) -> Result<Self> {
        if incarnation == 0 || capacity == 0 || capacity > MAX_READ_LEASES {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid read-lease registry",
            ));
        }
        Ok(Self {
            owner,
            incarnation,
            next: 1,
            capacity,
            now: 0,
            entries: BTreeMap::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Shutdown releases all registry references without recycling serials.
    pub fn clear(&mut self) -> usize {
        let count = self.entries.len();
        self.entries.clear();
        count
    }

    /// Expiration drops registry ownership only. An in-flight read may retain
    /// its own shared payload, and must retain its protection until it finishes.
    pub fn sweep(&mut self, now: u64) -> Result<usize> {
        if now < self.now {
            return Err(Error::new(ErrorCode::Invalid, "read-lease clock regressed"));
        }
        self.now = now;
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| core::live(entry.lease, self.incarnation, entry.lease.serial, now));
        Ok(before - self.entries.len())
    }

    pub fn reserve(&mut self, origin: Origin, payload: T, now: u64, ttl: u64) -> Result<Id> {
        self.sweep(now)?;
        let deadline = deadline(now, ttl)?;
        if origin.transaction.incarnation == 0
            || origin.transaction.attempt == 0
            || origin.participant_lease == 0
            || origin.term >= 10
        {
            return Err(Error::new(ErrorCode::Invalid, "invalid read-view origin"));
        }
        let next =
            core::allocate(self.next, self.entries.len(), self.capacity).ok_or_else(|| {
                Error::new(
                    ErrorCode::Capacity,
                    "read-lease capacity or serial exhausted",
                )
            })?;
        let id = Id {
            owner: self.owner,
            incarnation: self.incarnation,
            serial: self.next,
        };
        let lease = Lease {
            incarnation: self.incarnation,
            serial: self.next,
            deadline,
            phase: Phase::Pending,
        };
        self.entries.insert(
            self.next,
            Entry {
                origin,
                lease,
                payload,
            },
        );
        self.next = next;
        Ok(id)
    }

    fn check_id(&self, id: Id) -> Result<()> {
        if id.owner != self.owner || id.incarnation != self.incarnation || id.serial == 0 {
            return Err(Error::new(
                ErrorCode::Conflict,
                "read-view owner or incarnation changed",
            ));
        }
        Ok(())
    }

    fn entry(&mut self, id: Id) -> Result<&mut Entry<T>> {
        self.check_id(id)?;
        self.entries
            .get_mut(&id.serial)
            .ok_or_else(|| Error::new(ErrorCode::Conflict, "read view expired or closed"))
    }

    /// `confirmed` means physical participant cleanup/install and its required
    /// outcome authority have succeeded. Unknown outcomes leave the view pending.
    /// Completion never renews an expired lease or replaces the captured payload.
    pub fn complete(
        &mut self,
        id: Id,
        origin: Origin,
        outcome: Outcome,
        now: u64,
        confirmed: bool,
    ) -> Result<()> {
        self.sweep(now)?;
        let entry = self.entry(id)?;
        if entry.origin != origin {
            return Err(Error::new(
                ErrorCode::Conflict,
                "read-view completion belongs to another attempt",
            ));
        }
        let decision = match outcome {
            Outcome::Commit => Phase::Committed,
            Outcome::Abort => Phase::Aborted,
        };
        let lease = core::complete(
            entry.lease,
            id.incarnation,
            id.serial,
            now,
            decision,
            confirmed,
        )
        .ok_or_else(|| {
            Error::new(
                ErrorCode::Unknown,
                "read-view completion is unconfirmed or conflicts",
            )
        })?;
        entry.lease = lease;
        Ok(())
    }

    pub fn renew(&mut self, id: Id, now: u64, ttl: u64, healthy: bool) -> Result<()> {
        self.renew_with(id, now, ttl, |_| {
            if healthy {
                Ok(())
            } else {
                Err(Error::new(
                    ErrorCode::Conflict,
                    "read-view authority unavailable",
                ))
            }
        })
    }

    /// Check retained authority before renewing a pending or completed entry.
    /// The callback must not use a pending payload for application reads.
    pub fn renew_with(
        &mut self,
        id: Id,
        now: u64,
        ttl: u64,
        check: impl FnOnce(&T) -> Result<()>,
    ) -> Result<()> {
        self.sweep(now)?;
        let deadline = deadline(now, ttl)?;
        let entry = self.entry(id)?;
        check(&entry.payload)?;
        let lease = core::renew(entry.lease, id.incarnation, id.serial, now, deadline, true)
            .ok_or_else(|| Error::new(ErrorCode::Conflict, "read-view renewal refused"))?;
        entry.lease = lease;
        Ok(())
    }

    /// This does not implicitly renew. Busy readers need explicit bounded
    /// renewal just as idle readers do; health must cover original authority.
    pub fn get(&mut self, id: Id, now: u64, healthy: bool) -> Result<&T> {
        self.sweep(now)?;
        let entry = self.entry(id)?;
        if !healthy {
            return Err(Error::new(
                ErrorCode::Fatal,
                "read-view authority unavailable",
            ));
        }
        if !core::may_read(entry.lease, id.incarnation, id.serial, now, healthy) {
            return Err(Error::new(
                ErrorCode::Busy,
                "read-view participant is not complete",
            ));
        }
        Ok(&entry.payload)
    }

    pub fn close(&mut self, id: Id, now: u64) -> Result<bool> {
        self.sweep(now)?;
        self.check_id(id)?;
        if self
            .entries
            .get(&id.serial)
            .is_some_and(|entry| core::may_close(entry.lease, id.incarnation, id.serial))
        {
            self.entries.remove(&id.serial);
            return Ok(true);
        }
        Ok(false)
    }
}

fn deadline(now: u64, ttl: u64) -> Result<u64> {
    now.checked_add(ttl)
        .filter(|deadline| *deadline > now)
        .ok_or_else(|| {
            Error::new(
                ErrorCode::Capacity,
                "read-lease deadline exhausted or empty",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn origin() -> Origin {
        Origin {
            transaction: TransactionId {
                coordinator: 2,
                worker: 3,
                incarnation: 4,
                attempt: 5,
            },
            participant_lease: 6,
            term: 0,
        }
    }

    #[test]
    fn clearing_ownership_never_recycles_a_serial() {
        let mut registry = Registry::new(1, 90, 2).unwrap();
        let payload = Arc::new(17);
        let weak = Arc::downgrade(&payload);
        let old = registry.reserve(origin(), payload, 0, 10).unwrap();
        assert_eq!(registry.clear(), 1);
        assert!(weak.upgrade().is_none());
        assert_eq!(registry.clear(), 0);
        let next = registry.reserve(origin(), Arc::new(18), 1, 10).unwrap();
        assert!(next.serial > old.serial);
        assert!(!registry.close(old, 1).unwrap());
        registry
            .complete(next, origin(), Outcome::Commit, 1, true)
            .unwrap();
        assert_eq!(**registry.get(next, 1, true).unwrap(), 18);
    }

    #[test]
    fn pending_renewal_checks_the_original_payload_without_exposing_it() {
        let mut registry = Registry::new(1, 90, 1).unwrap();
        let id = registry.reserve(origin(), 17, 0, 10).unwrap();
        registry
            .renew_with(id, 5, 10, |value| {
                assert_eq!(*value, 17);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            registry.get(id, 11, true).unwrap_err().code,
            ErrorCode::Busy
        );
        let error = Error::new(ErrorCode::Fatal, "original permit failed");
        assert_eq!(
            registry
                .renew_with(id, 12, 50, |_| Err(error.clone()))
                .unwrap_err(),
            error
        );
        registry
            .complete(id, origin(), Outcome::Commit, 14, true)
            .unwrap();
        assert_eq!(*registry.get(id, 14, true).unwrap(), 17);
        assert!(
            registry.get(id, 15, true).is_err(),
            "failed validation must not extend retention"
        );
    }

    #[test]
    fn only_the_exact_confirmed_terminal_attempt_can_expose_the_original_payload() {
        let mut registry = Registry::new(1, 90, 2).unwrap();
        let payload = Arc::new(vec![17]);
        let id = registry.reserve(origin(), payload.clone(), 10, 30).unwrap();
        assert_eq!(
            registry.get(id, 10, true).unwrap_err().code,
            ErrorCode::Busy
        );
        assert!(registry
            .complete(id, origin(), Outcome::Commit, 10, false)
            .is_err());
        assert_eq!(
            registry.get(id, 10, true).unwrap_err().code,
            ErrorCode::Busy
        );
        let mut wrong = origin();
        wrong.transaction.attempt += 1;
        assert!(registry
            .complete(id, wrong, Outcome::Commit, 10, true)
            .is_err());
        wrong = origin();
        wrong.participant_lease += 1;
        assert!(registry
            .complete(id, wrong, Outcome::Commit, 10, true)
            .is_err());
        wrong = origin();
        wrong.term += 1;
        assert!(registry
            .complete(id, wrong, Outcome::Commit, 10, true)
            .is_err());
        registry
            .complete(id, origin(), Outcome::Commit, 11, true)
            .unwrap();
        registry
            .complete(id, origin(), Outcome::Commit, 11, true)
            .unwrap();
        assert!(registry
            .complete(id, origin(), Outcome::Abort, 11, true)
            .is_err());
        assert_eq!(
            registry.get(id, 11, false).unwrap_err().code,
            ErrorCode::Fatal
        );
        assert!(Arc::ptr_eq(registry.get(id, 11, true).unwrap(), &payload));
        registry.renew(id, 12, 40, true).unwrap();
        assert!(Arc::ptr_eq(registry.get(id, 51, true).unwrap(), &payload));
        assert!(registry.get(id, 52, true).is_err());
        assert!(
            registry.renew(id, 52, 30, true).is_err(),
            "renewal cannot revive expiration"
        );
        assert!(registry
            .complete(id, origin(), Outcome::Commit, 52, true)
            .is_err());
        assert_eq!(Arc::strong_count(&payload), 1);
    }

    #[test]
    fn closed_or_expired_handles_cannot_read_renew_or_release_successors() {
        for close in [false, true] {
            let mut registry = Registry::new(1, 90, 1).unwrap();
            let first = registry.reserve(origin(), "old", 0, 10).unwrap();
            registry
                .complete(first, origin(), Outcome::Abort, 0, true)
                .unwrap();
            assert_eq!(registry.get(first, 0, true).unwrap(), &"old");
            if close {
                assert!(registry.close(first, 1).unwrap());
            } else {
                assert_eq!(registry.sweep(10).unwrap(), 1);
            }
            let next = registry.reserve(origin(), "new", 11, 10).unwrap();
            assert_ne!(first, next);
            assert!(next.serial > first.serial);
            registry
                .complete(next, origin(), Outcome::Commit, 11, true)
                .unwrap();
            assert!(!registry.close(first, 11).unwrap());
            assert!(registry.renew(first, 11, 100, true).is_err());
            assert!(registry.get(first, 11, true).is_err());
            assert!(registry
                .complete(first, origin(), Outcome::Abort, 11, true)
                .is_err());
            assert_eq!(registry.get(next, 11, true).unwrap(), &"new");
        }
    }

    #[test]
    fn restart_owner_and_serial_changes_never_adopt_another_live_view() {
        let mut registry = Registry::new(1, 90, 2).unwrap();
        let id = registry.reserve(origin(), 17, 0, 30).unwrap();
        registry
            .complete(id, origin(), Outcome::Commit, 0, true)
            .unwrap();
        for wrong in [
            Id { owner: 2, ..id },
            Id {
                incarnation: 91,
                ..id
            },
            Id {
                serial: id.serial + 1,
                ..id
            },
        ] {
            assert!(registry.get(wrong, 0, true).is_err());
            assert!(registry.renew(wrong, 0, 30, true).is_err());
            assert!(!registry.close(wrong, 0).unwrap_or(false));
            assert_eq!(*registry.get(id, 0, true).unwrap(), 17);
        }
        let mut restarted = Registry::new(1, 91, 2).unwrap();
        let new = restarted.reserve(origin(), 18, 0, 30).unwrap();
        assert_eq!(new.serial, id.serial);
        restarted
            .complete(new, origin(), Outcome::Commit, 0, true)
            .unwrap();
        assert!(restarted.get(id, 0, true).is_err());
        assert!(restarted.close(id, 0).is_err());
        assert_eq!(*restarted.get(new, 0, true).unwrap(), 18);
    }

    #[test]
    fn unhealthy_or_late_renewals_do_not_extend_a_reader() {
        let mut registry = Registry::new(1, 90, 1).unwrap();
        let id = registry.reserve(origin(), 17, 10, 10).unwrap();
        assert!(registry.renew(id, 11, 30, false).is_err());
        assert!(
            registry.renew(id, 12, 1, true).is_err(),
            "renewal cannot shorten a deadline"
        );
        registry
            .complete(id, origin(), Outcome::Abort, 19, true)
            .unwrap();
        assert_eq!(*registry.get(id, 19, true).unwrap(), 17);
        assert!(
            registry.get(id, 20, true).is_err(),
            "completion and reads do not renew implicitly"
        );
        assert!(registry.renew(id, 20, 30, true).is_err());
    }

    #[test]
    fn capacity_deadline_and_serial_exhaustion_leave_existing_views_intact() {
        let mut registry = Registry::new(1, 90, 1).unwrap();
        let id = registry.reserve(origin(), 17, 10, 10).unwrap();
        assert_eq!(
            registry.reserve(origin(), 18, 10, 10).unwrap_err().code,
            ErrorCode::Capacity
        );
        assert_eq!(
            registry
                .reserve(origin(), 18, 10, u64::MAX)
                .unwrap_err()
                .code,
            ErrorCode::Capacity
        );
        assert!(registry.sweep(9).is_err());
        registry
            .complete(id, origin(), Outcome::Abort, 10, true)
            .unwrap();
        assert_eq!(*registry.get(id, 10, true).unwrap(), 17);
        assert!(registry.close(id, 10).unwrap());
        registry.next = u64::MAX;
        assert_eq!(
            registry.reserve(origin(), 18, 10, 10).unwrap_err().code,
            ErrorCode::Capacity
        );
        assert_eq!(registry.next, u64::MAX);
        assert!(registry.is_empty());
    }

    #[test]
    fn release_drops_registry_ownership_but_an_inflight_reader_keeps_its_protection() {
        let mut registry = Registry::new(1, 90, 1).unwrap();
        let payload = Arc::new("snapshot and original epoch pin");
        let weak = Arc::downgrade(&payload);
        let id = registry.reserve(origin(), payload, 0, 10).unwrap();
        registry
            .complete(id, origin(), Outcome::Commit, 0, true)
            .unwrap();
        let inflight = registry.get(id, 1, true).unwrap().clone();
        assert_eq!(registry.sweep(10).unwrap(), 1);
        assert!(registry.is_empty());
        assert!(weak.upgrade().is_some());
        drop(inflight);
        assert!(weak.upgrade().is_none());
    }
}
