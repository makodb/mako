//! Bounded writer claims for an opaque key prefix in a physical table.
//!
//! This registry does not admit a distributed transaction by itself. Its adapter
//! must bind requests to the original participant and authority, acquire every
//! required owner's claim before effects, and restore prepared claims before
//! completing recovery. Expired entries still conflict until their participant
//! is fenced. Prepared and uncertain claims require physical resolution.
use super::{
    read_lease::Origin,
    verified::{read_lease::allocate, write_reservation as core},
    wire::{Error, ErrorCode, Result},
};
use core::{Lease, Phase, Promotion};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use core::Mode;
pub const MAX_WRITER_CLAIMS: usize = 4096;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "WireScope")]
pub struct Scope {
    table: u64,
    prefix: Vec<u8>,
}

#[derive(Deserialize)]
struct WireScope {
    table: u64,
    prefix: Vec<u8>,
}
impl TryFrom<WireScope> for Scope {
    type Error = Error;
    fn try_from(scope: WireScope) -> Result<Self> {
        Self::new(scope.table, scope.prefix)
    }
}

// Keep serialization outside the verified decision module. Unknown tags must
// fail closed; they must never become a weaker writer mode.
impl Serialize for Mode {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_u8(match self {
            Self::Shared => 0,
            Self::Reserved => 1,
        })
    }
}
impl<'de> Deserialize<'de> for Mode {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        match u8::deserialize(deserializer)? {
            0 => Ok(Self::Shared),
            1 => Ok(Self::Reserved),
            _ => Err(serde::de::Error::custom("unknown writer claim mode")),
        }
    }
}

/// Frozen prepare metadata. Recovery obtains the original transaction, lease
/// and term from its enclosing journal entry, then allocates a fresh claim ID.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub scope: Scope,
    pub mode: Mode,
}
#[path = "write_reservations/claim_set.rs"]
mod claim_set;
pub use claim_set::ClaimSet;
impl Scope {
    /// An empty prefix covers the whole table. Prefixes have no SQL encoding
    /// here; the frontend and its KV scope enforce their meaning.
    pub fn new(table: u64, prefix: Vec<u8>) -> Result<Self> {
        if prefix.len() > crate::limits::MAX_KEY {
            return Err(invalid("writer scope prefix exceeds key limit"));
        }
        Ok(Self { table, prefix })
    }
    pub fn table(&self) -> u64 {
        self.table
    }
    pub fn prefix(&self) -> &[u8] {
        &self.prefix
    }
    fn overlaps(&self, other: &Self) -> bool {
        core::overlaps(self.table, &self.prefix, other.table, &other.prefix)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Id {
    pub owner: u32,
    pub incarnation: u64,
    pub serial: u64,
}

/// Contention and capacity are ordinary admission results. A caller can keep
/// its old read transaction healthy while undoing partial acquisition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Acquisition {
    Granted(Id),
    Conflict,
    Capacity,
}

/// Distributed admission result. A refusal preserves the original reader once
/// every partially acquired claim has been retracted. Errors mean cleanup or
/// authority failed and retain their normal transaction fencing requirements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Admitted,
    SnapshotChanged,
    WriterBusy,
    Capacity,
}

struct Entry {
    origin: Origin,
    scope: Scope,
    mode: Mode,
    lease: Lease,
    promotion: Promotion,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Recovery {
    Loading,
    Ready,
    Failed,
}

pub struct Registry {
    owner: u32,
    incarnation: u64,
    next: u64,
    capacity: usize,
    now: u64,
    recovery: Recovery,
    entries: BTreeMap<u64, Entry>,
}
impl Registry {
    /// Use a fresh incarnation whenever participant authority is reconstructed.
    /// A new registry refuses admission until finish_recovery succeeds.
    pub fn new(owner: u32, incarnation: u64, capacity: usize) -> Result<Self> {
        if incarnation == 0 || capacity == 0 || capacity > MAX_WRITER_CLAIMS {
            return Err(invalid("invalid writer reservation registry"));
        }
        Ok(Self {
            owner,
            incarnation,
            next: 1,
            capacity,
            now: 0,
            recovery: Recovery::Loading,
            entries: BTreeMap::new(),
        })
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn is_ready(&self) -> bool {
        self.recovery == Recovery::Ready
    }

    /// Close admission for authority recovery without forgetting any live or
    /// uncertain owner. Physical cleanup can still release an existing claim.
    pub fn begin_recovery(&mut self) -> Result<()> {
        if self.recovery == Recovery::Failed {
            return Err(Error::new(
                ErrorCode::Fatal,
                "writer reservation recovery failed",
            ));
        }
        self.recovery = Recovery::Loading;
        Ok(())
    }

    pub fn finish_recovery(&mut self) -> Result<()> {
        if self.recovery == Recovery::Failed {
            return Err(Error::new(
                ErrorCode::Fatal,
                "writer reservation recovery failed",
            ));
        }
        self.recovery = Recovery::Ready;
        Ok(())
    }

    /// Restore only frozen durable claims. A conflicting or malformed replay
    /// poisons recovery, so partial restoration cannot later become ready.
    pub fn restore(&mut self, origin: Origin, scope: Scope, mode: Mode) -> Result<Id> {
        if self.recovery != Recovery::Loading {
            return Err(invalid("writer claims restore only during recovery"));
        }
        let result = self.restore_inner(origin, scope, mode);
        if result.is_err() {
            self.recovery = Recovery::Failed;
        }
        result
    }
    fn restore_inner(&mut self, origin: Origin, scope: Scope, mode: Mode) -> Result<Id> {
        self.validate_origin(origin)?;
        if let Some((&serial, entry)) = self
            .entries
            .iter()
            .find(|(_, entry)| entry.origin == origin && entry.scope == scope)
        {
            return if entry.mode == mode
                && entry.lease.phase != Phase::Active
                && core::promotion_is_final(entry.promotion)
            {
                Ok(self.id(serial))
            } else {
                Err(invalid(
                    "durable writer claim changed mode or was not frozen",
                ))
            };
        }
        if !self.compatible(origin, &scope, mode) {
            return Err(Error::new(
                ErrorCode::Fatal,
                "conflicting durable writer claims",
            ));
        }
        self.insert(origin, scope, mode, 0, Phase::Prepared)
    }

    pub fn acquire(
        &mut self,
        origin: Origin,
        scope: Scope,
        mode: Mode,
        now: u64,
        ttl: u64,
        healthy: bool,
    ) -> Result<Acquisition> {
        self.tick(now)?;
        if !self.is_ready() {
            return Err(Error::new(
                ErrorCode::Busy,
                "writer reservation recovery is incomplete",
            ));
        }
        if !healthy {
            return Err(conflict("writer reservation authority lost"));
        }
        self.validate_origin(origin)?;
        let until = deadline(now, ttl)?;
        let prior = self
            .entries
            .iter()
            .find(|(_, entry)| entry.origin == origin && entry.scope == scope)
            .map(|(&serial, entry)| (serial, entry.mode, entry.lease, entry.promotion));
        let effective = if let Some((serial, current, lease, promotion)) = prior {
            if !core::promotion_is_final(promotion) {
                return Err(conflict("writer promotion is not confirmed"));
            }
            if !core::may_change(lease, self.incarnation, serial, now, healthy) {
                return Err(conflict("writer claim expired or is frozen"));
            }
            core::stronger(current, mode)
        } else {
            mode
        };
        if !self.compatible(origin, &scope, effective) {
            return Ok(Acquisition::Conflict);
        }
        if let Some((serial, current, lease, _)) = prior {
            let updated = core::renew(
                lease,
                self.incarnation,
                serial,
                now,
                until.max(lease.deadline),
                healthy,
            )
            .expect("checked active claim");
            let entry = self.entries.get_mut(&serial).expect("existing claim");
            if effective != current {
                // The original single-owner acquire upgrades directly. It must
                // invalidate any token left by an earlier reverted promotion.
                entry.promotion = Promotion::None;
            }
            entry.mode = effective;
            entry.lease = updated;
            return Ok(Acquisition::Granted(self.id(serial)));
        }
        if allocate(self.next, self.entries.len(), self.capacity).is_none() {
            return Ok(Acquisition::Capacity);
        }
        self.insert(origin, scope, mode, until, Phase::Active)
            .map(Acquisition::Granted)
    }

    pub fn renew(
        &mut self,
        id: Id,
        origin: Origin,
        now: u64,
        ttl: u64,
        healthy: bool,
    ) -> Result<()> {
        self.tick(now)?;
        let until = deadline(now, ttl)?;
        let entry = self.entry(id, origin)?;
        entry.lease = core::renew(
            entry.lease,
            id.incarnation,
            id.serial,
            now,
            until.max(entry.lease.deadline),
            healthy,
        )
        .ok_or_else(|| conflict("writer claim cannot renew"))?;
        Ok(())
    }

    /// Establish the exact live Reserved fact for reader exclusion under the
    /// caller's common writer/reader mutex. Provisional promotions do not qualify.
    pub fn check_reserved(
        &mut self,
        id: Id,
        origin: Origin,
        scope: &Scope,
        now: u64,
        healthy: bool,
    ) -> Result<()> {
        self.tick(now)?;
        self.promotion_ready()?;
        let entry = self.entry(id, origin)?;
        if entry.scope != *scope
            || entry.mode != Mode::Reserved
            || !core::promotion_is_final(entry.promotion)
            || !core::may_change(entry.lease, id.incarnation, id.serial, now, healthy)
        {
            return Err(conflict(
                "reader exclusion requires exact live Reserved ownership",
            ));
        }
        Ok(())
    }
    /// Provisionally strengthen an existing Shared claim without releasing its
    /// ownership. The returned fresh ID replaces the old claim ID and identifies
    /// this promotion. Confirm on every owner before exposing Reserved admission;
    /// on typed refusal, revert every provisional success to Shared instead.
    pub fn promote(
        &mut self,
        id: Id,
        origin: Origin,
        now: u64,
        ttl: u64,
        healthy: bool,
    ) -> Result<Acquisition> {
        self.tick(now)?;
        self.promotion_ready()?;
        let until = deadline(now, ttl)?;
        let entry = self.entry(id, origin)?;
        if !core::may_promote(
            entry.lease,
            id.incarnation,
            id.serial,
            entry.mode,
            entry.promotion,
            now,
            healthy,
        ) {
            return Err(conflict("writer claim cannot promote"));
        }
        let scope = entry.scope.clone();
        let lease = core::renew(
            entry.lease,
            id.incarnation,
            id.serial,
            now,
            until.max(entry.lease.deadline),
            healthy,
        )
        .expect("checked active promotion");
        let repeated = entry.promotion == Promotion::Pending;
        if !self.compatible(origin, &scope, Mode::Reserved) {
            return Ok(Acquisition::Conflict);
        }
        if repeated {
            self.entry(id, origin)?.lease = lease;
            return Ok(Acquisition::Granted(id));
        }
        // Replacement uses one occupied slot, including at full capacity. The
        // serial still advances, so an old revert cannot target a later attempt.
        let Some(next) = allocate(self.next, self.entries.len() - 1, self.capacity) else {
            return Ok(Acquisition::Capacity);
        };
        let promoted = self.id(self.next);
        let mut entry = self.entries.remove(&id.serial).expect("original claim");
        entry.lease = Lease {
            serial: promoted.serial,
            ..lease
        };
        entry.mode = Mode::Reserved;
        entry.promotion = Promotion::Pending;
        self.entries.insert(promoted.serial, entry);
        self.next = next;
        Ok(Acquisition::Granted(promoted))
    }
    /// After confirmation, only physical completion can release Reserved
    /// ownership. A lost confirmation response must fence the original attempt;
    /// it cannot be treated as a healthy promotion refusal.
    pub fn confirm_promotion(
        &mut self,
        id: Id,
        origin: Origin,
        now: u64,
        healthy: bool,
    ) -> Result<()> {
        self.tick(now)?;
        self.promotion_ready()?;
        let entry = self.entry(id, origin)?;
        if !core::may_confirm_promotion(
            entry.lease,
            id.incarnation,
            id.serial,
            entry.mode,
            entry.promotion,
            now,
            healthy,
        ) {
            return Err(conflict("writer promotion cannot confirm"));
        }
        entry.promotion = Promotion::Confirmed;
        Ok(())
    }
    /// Restore Shared ownership without discarding private effects or releasing
    /// the claim. Exact repetition is allowed; confirmation or a later promotion
    /// permanently invalidates this rollback operation.
    pub fn revert_promotion(
        &mut self,
        id: Id,
        origin: Origin,
        now: u64,
        healthy: bool,
    ) -> Result<()> {
        self.tick(now)?;
        self.promotion_ready()?;
        let entry = self.entry(id, origin)?;
        if !core::may_revert_promotion(
            entry.lease,
            id.incarnation,
            id.serial,
            entry.mode,
            entry.promotion,
            now,
            healthy,
        ) {
            return Err(conflict("writer promotion cannot revert"));
        }
        entry.mode = Mode::Shared;
        entry.promotion = Promotion::Reverted;
        Ok(())
    }
    fn promotion_ready(&self) -> Result<()> {
        if self.is_ready() {
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::Busy,
                "writer reservation recovery is incomplete",
            ))
        }
    }

    /// The caller must persist the frozen claim before acknowledging prepare.
    /// Persistence uncertainty freezes the claim through uncertain().
    pub fn prepare(&mut self, id: Id, origin: Origin, now: u64, healthy: bool) -> Result<()> {
        self.tick(now)?;
        let entry = self.entry(id, origin)?;
        if !core::promotion_is_final(entry.promotion) {
            return Err(conflict(
                "writer promotion must be confirmed before prepare",
            ));
        }
        if entry.lease.phase == Phase::Prepared && healthy {
            return Ok(());
        }
        entry.lease = core::prepare(entry.lease, id.incarnation, id.serial, now, healthy)
            .ok_or_else(|| conflict("writer claim cannot prepare"))?;
        Ok(())
    }

    pub fn uncertain(&mut self, id: Id, origin: Origin) -> Result<()> {
        let entry = self.entry(id, origin)?;
        entry.lease = core::uncertain(entry.lease, id.incarnation, id.serial)
            .expect("checked claim identity");
        Ok(())
    }

    /// Undo a refused multi-owner admission before exposing private effects.
    /// The adapter supplies that fact; prepared claims cannot use this path.
    pub fn cancel_before_effects(
        &mut self,
        id: Id,
        origin: Origin,
        before_effects: bool,
    ) -> Result<bool> {
        self.check_id(id)?;
        if self.entries.contains_key(&id.serial)
            && self.entry(id, origin)?.promotion != Promotion::None
        {
            // Promotion inherited an admitted Shared owner. Refusal must restore
            // that owner, not use initial-admission cancellation to remove it.
            return Ok(false);
        }
        self.remove_if(id, origin, |lease| {
            core::may_cancel(lease, id.incarnation, id.serial, before_effects)
        })
    }
    pub fn expire(
        &mut self,
        id: Id,
        origin: Origin,
        now: u64,
        participant_cancelled: bool,
    ) -> Result<bool> {
        self.tick(now)?;
        self.remove_if(id, origin, |lease| {
            core::may_expire(lease, id.incarnation, id.serial, now, participant_cancelled)
        })
    }
    pub fn finish(&mut self, id: Id, origin: Origin, physically_confirmed: bool) -> Result<bool> {
        self.remove_if(id, origin, |lease| {
            core::may_finish(lease, id.incarnation, id.serial, physically_confirmed)
        })
    }

    fn remove_if(
        &mut self,
        id: Id,
        origin: Origin,
        predicate: impl FnOnce(Lease) -> bool,
    ) -> Result<bool> {
        self.check_id(id)?;
        if !self.entries.contains_key(&id.serial) {
            return Ok(false);
        }
        let entry = self.entry(id, origin)?;
        if !predicate(entry.lease) {
            return Ok(false);
        }
        self.entries.remove(&id.serial);
        Ok(true)
    }
    fn compatible(&self, origin: Origin, scope: &Scope, mode: Mode) -> bool {
        // Expired active claims still count until the old participant is fenced.
        self.entries.values().all(|entry| {
            core::compatible(
                entry.mode,
                mode,
                entry.origin == origin,
                entry.scope.overlaps(scope),
            )
        })
    }
    fn validate_origin(&self, origin: Origin) -> Result<()> {
        if origin.transaction.incarnation == 0
            || origin.transaction.attempt == 0
            || origin.participant_lease == 0
            || origin.term >= 10
        {
            return Err(invalid("invalid writer claim origin"));
        }
        if self
            .entries
            .values()
            .any(|entry| entry.origin.transaction == origin.transaction && entry.origin != origin)
        {
            return Err(conflict("writer claim participant identity changed"));
        }
        Ok(())
    }
    fn insert(
        &mut self,
        origin: Origin,
        scope: Scope,
        mode: Mode,
        deadline: u64,
        phase: Phase,
    ) -> Result<Id> {
        let next = allocate(self.next, self.entries.len(), self.capacity).ok_or_else(|| {
            Error::new(
                ErrorCode::Capacity,
                "writer claim capacity or serial exhausted",
            )
        })?;
        let id = self.id(self.next);
        let lease = Lease {
            incarnation: self.incarnation,
            serial: id.serial,
            deadline,
            phase,
        };
        self.entries.insert(
            id.serial,
            Entry {
                origin,
                scope,
                mode,
                lease,
                promotion: Promotion::None,
            },
        );
        self.next = next;
        Ok(id)
    }
    fn id(&self, serial: u64) -> Id {
        Id {
            owner: self.owner,
            incarnation: self.incarnation,
            serial,
        }
    }
    fn check_id(&self, id: Id) -> Result<()> {
        if id.owner != self.owner || id.incarnation != self.incarnation || id.serial == 0 {
            return Err(conflict("writer claim owner or incarnation changed"));
        }
        Ok(())
    }
    fn entry(&mut self, id: Id, origin: Origin) -> Result<&mut Entry> {
        self.check_id(id)?;
        let entry = self
            .entries
            .get_mut(&id.serial)
            .ok_or_else(|| conflict("writer claim is missing"))?;
        if entry.origin != origin {
            return Err(conflict("writer claim origin changed"));
        }
        Ok(entry)
    }
    fn tick(&mut self, now: u64) -> Result<()> {
        if now < self.now {
            return Err(invalid("writer claim clock regressed"));
        }
        self.now = now;
        Ok(())
    }
}
fn deadline(now: u64, ttl: u64) -> Result<u64> {
    if ttl == 0 {
        return Err(invalid("writer claim requires positive lifetime"));
    }
    now.checked_add(ttl)
        .ok_or_else(|| invalid("writer claim deadline overflow"))
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
fn conflict(message: &str) -> Error {
    Error::new(ErrorCode::Conflict, message)
}
