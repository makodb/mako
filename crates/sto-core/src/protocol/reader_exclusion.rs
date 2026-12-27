//! Bounded scoped reader ownership and pending/granted exclusion.
//!
//! The native binding must serialize this registry with writer admission.
//! Reserved ownership and authority facts must describe the original owner
//! under that same lock. Read claims outlive every operation that can return
//! data, including exported views. This registry never expires them by time.
//! Recovery blocks existing reads and new admission until old readers drain.
use super::{
    read_lease::Origin,
    verified::{read_lease::allocate, reader_exclusion as core, write_reservation::overlaps},
    wire::{Error, ErrorCode, Result},
    write_reservations::Scope,
};
use std::collections::BTreeMap;

pub use super::verified::write_reservation::Phase;
pub const MAX_READERS: usize = 4096;
pub const MAX_GATES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReaderId {
    pub owner: u32,
    pub incarnation: u64,
    pub serial: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GateId {
    pub owner: u32,
    pub incarnation: u64,
    pub serial: u64,
}

/// Constructed only after checking an owned, completed source. The native
/// caller must retain that source while requesting its successor's gate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    id: ReaderId,
    origin: Origin,
    scope: Scope,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadAdmission {
    Granted(ReaderId),
    Blocked,
    Capacity,
}
#[path = "reader_exclusion/scopes.rs"]
mod scopes;
pub use scopes::{AcquiredReader, ReadSetAdmission};
#[path = "reader_exclusion/aliases.rs"]
mod aliases;
pub use aliases::AliasReadAdmission;
/// A participant's exclusion reply. Registry gate identities remain owned by
/// that participant until its original transaction physically completes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Admission {
    Granted,
    Pending,
    Capacity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exclusion {
    Pending(GateId),
    Granted(GateId),
    Blocked,
    Capacity,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GateState {
    pub granted: bool,
    pub phase: Phase,
}
struct Reader {
    origin: Origin,
    scope: Scope,
    alias: Option<u64>,
}
struct Gate {
    origin: Origin,
    scope: Scope,
    alias: Option<u64>,
    source: Option<Source>,
    state: GateState,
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
    reader_capacity: usize,
    gate_capacity: usize,
    recovery: Recovery,
    readers: BTreeMap<u64, Reader>,
    gates: BTreeMap<u64, Gate>,
}
impl Registry {
    pub fn new(owner: u32, incarnation: u64, readers: usize, gates: usize) -> Result<Self> {
        if incarnation == 0
            || readers == 0
            || readers > MAX_READERS
            || gates == 0
            || gates > MAX_GATES
        {
            return Err(invalid("invalid reader exclusion capacity or incarnation"));
        }
        Ok(Self {
            owner,
            incarnation,
            next: 1,
            reader_capacity: readers,
            gate_capacity: gates,
            recovery: Recovery::Loading,
            readers: BTreeMap::new(),
            gates: BTreeMap::new(),
        })
    }
    pub fn reader_count(&self) -> usize {
        self.readers.len()
    }
    pub fn gate_count(&self) -> usize {
        self.gates.len()
    }
    pub fn is_ready(&self) -> bool {
        self.recovery == Recovery::Ready
    }

    /// Do not erase old holders. The native owner must fence and drain them;
    /// release remains available while recovery blocks all reads/admission.
    pub fn begin_recovery(&mut self) -> Result<()> {
        if self.recovery == Recovery::Failed {
            return Err(failed_recovery());
        }
        self.recovery = Recovery::Loading;
        Ok(())
    }
    pub fn finish_recovery(&mut self) -> Result<()> {
        if self.recovery == Recovery::Failed {
            return Err(failed_recovery());
        }
        if self.is_ready() {
            return Ok(());
        }
        if !self.readers.is_empty() {
            return Err(Error::new(
                ErrorCode::Busy,
                "old reader holders have not drained",
            ));
        }
        self.recovery = Recovery::Ready;
        Ok(())
    }

    /// Re-entry returns the original capture's claim. It does not authorize a
    /// fresh snapshot under that identity while a pending gate blocks admission.
    pub fn acquire_reader(
        &mut self,
        origin: Origin,
        scope: Scope,
        healthy: bool,
    ) -> Result<ReadAdmission> {
        use super::scope_set::ScopeSet;
        Ok(match self.acquire_readers(origin, &ScopeSet::from(scope), healthy)? {
            ReadSetAdmission::Granted(readers) => ReadAdmission::Granted(readers[0].id),
            ReadSetAdmission::Blocked => ReadAdmission::Blocked,
            ReadSetAdmission::Capacity => ReadAdmission::Capacity,
        })
    }
    /// Check before and after accessing an existing view. Pending exclusion
    /// permits these readers to finish; recovery and authority loss do not.
    pub fn check_reader(&self, id: ReaderId, origin: Origin, healthy: bool) -> Result<&Scope> {
        self.ready(healthy)?;
        Ok(&self.reader(id, origin)?.scope)
    }
    pub fn completed_source(
        &self,
        id: ReaderId,
        origin: Origin,
        scope: &Scope,
        completed: bool,
        healthy: bool,
    ) -> Result<Source> {
        self.ready(healthy)?;
        let reader = self.reader(id, origin)?;
        if !core::may_exempt(self.is_ready(), healthy, reader.scope == *scope, completed) {
            return Err(conflict(
                "reader source is not an exact confirmed completion",
            ));
        }
        Ok(Source {
            id,
            origin,
            scope: scope.clone(),
        })
    }

    /// Reserved must be a checked fact for this original origin and scope on
    /// every required owner. Pending is retained ownership, even on SQL BUSY.
    pub fn request(
        &mut self,
        origin: Origin,
        scope: Scope,
        source: Option<Source>,
        reserved: bool,
        healthy: bool,
    ) -> Result<Exclusion> {
        self.request_owner(origin, scope, source, None, reserved, healthy)
    }
    fn request_owner(
        &mut self, origin: Origin, scope: Scope, source: Option<Source>,
        alias: Option<u64>, reserved: bool, healthy: bool,
    ) -> Result<Exclusion> {
        self.ready(healthy)?;
        self.validate_origin(origin)?;
        if !reserved {
            return Err(conflict(
                "reader exclusion requires live reserved writer ownership",
            ));
        }
        let prior = self
            .gates
            .iter()
            .find(|(_, gate)| gate.origin == origin && gate.scope == scope)
            .map(|(&id, _)| id);
        if let Some(serial) = prior {
            let gate = &self.gates[&serial];
            if gate.source != source || gate.alias != alias || gate.state.phase != Phase::Active {
                return Err(conflict("exclusion source changed or ownership is frozen"));
            }
            return self.advance(self.gate_id(serial), origin, reserved, healthy);
        }
        if let Some(source) = &source {
            if source.scope != scope || self.reader(source.id, source.origin)?.scope != scope {
                return Err(conflict("successor source scope changed"));
            }
        }
        let competing = self
            .gates
            .values()
            .any(|gate| overlap(&gate.scope, &scope) && gate.origin != origin);
        if !core::may_request(self.is_ready(), healthy, reserved, competing) {
            return Ok(Exclusion::Blocked);
        }
        let Some(next) = allocate(self.next, self.gates.len(), self.gate_capacity) else {
            return Ok(Exclusion::Capacity);
        };
        let id = self.gate_id(self.next);
        self.gates.insert(
            id.serial,
            Gate {
                origin,
                scope,
                source,
                alias,
                state: GateState {
                    granted: false,
                    phase: Phase::Active,
                },
            },
        );
        self.next = next;
        self.advance(id, origin, reserved, healthy)
    }
    pub fn advance(
        &mut self,
        id: GateId,
        origin: Origin,
        reserved: bool,
        healthy: bool,
    ) -> Result<Exclusion> {
        self.ready(healthy)?;
        let gate = self.gate(id, origin)?;
        if !reserved || gate.state.phase != Phase::Active {
            return Err(conflict(
                "exclusion owner lost its reservation or is frozen",
            ));
        }
        let foreign = self
            .readers
            .iter()
            .filter(|(serial, reader)| {
                let source = gate
                    .source
                    .as_ref()
                    .is_some_and(|source| source.id == self.reader_id(**serial));
                core::is_foreign_alias_reader(
                    overlap(&gate.scope, &reader.scope),
                    gate.origin == reader.origin,
                    reader.alias.unwrap_or(0),
                    gate.alias.unwrap_or(0),
                    source,
                )
            })
            .count();
        if core::may_grant(gate.state.phase, healthy, reserved, foreign) {
            self.gates
                .get_mut(&id.serial)
                .expect("checked gate")
                .state
                .granted = true;
            Ok(Exclusion::Granted(id))
        } else {
            Ok(Exclusion::Pending(id))
        }
    }
    pub fn state(&self, id: GateId, origin: Origin) -> Result<GateState> {
        Ok(self.gate(id, origin)?.state)
    }
    pub fn prepare(
        &mut self,
        id: GateId,
        origin: Origin,
        reserved: bool,
        healthy: bool,
    ) -> Result<()> {
        self.ready(healthy)?;
        let gate = self.gate(id, origin)?;
        if !core::may_prepare(gate.state.phase, gate.state.granted, healthy, reserved) {
            return Err(conflict("only granted active exclusion can prepare"));
        }
        self.gates
            .get_mut(&id.serial)
            .expect("checked gate")
            .state
            .phase = Phase::Prepared;
        Ok(())
    }
    pub fn uncertain(&mut self, id: GateId, origin: Origin) -> Result<()> {
        self.gate(id, origin)?;
        self.gates
            .get_mut(&id.serial)
            .expect("checked gate")
            .state
            .phase = Phase::Uncertain;
        Ok(())
    }

    pub fn release_reader(
        &mut self,
        id: ReaderId,
        origin: Origin,
        borrowers_finished: bool,
    ) -> Result<bool> {
        self.check_id(id.owner, id.incarnation, id.serial)?;
        let Some(reader) = self.readers.get(&id.serial) else {
            return Ok(false);
        };
        if reader.origin != origin {
            return Err(conflict("reader owner changed"));
        }
        if !core::may_release(reader.origin == origin, borrowers_finished) {
            return Ok(false);
        }
        self.readers.remove(&id.serial);
        Ok(true)
    }
    pub fn finish(
        &mut self,
        id: GateId,
        origin: Origin,
        physically_finished: bool,
    ) -> Result<bool> {
        self.check_id(id.owner, id.incarnation, id.serial)?;
        let Some(gate) = self.gates.get(&id.serial) else {
            return Ok(false);
        };
        if gate.origin != origin {
            return Err(conflict("exclusion owner changed"));
        }
        if !core::may_release(gate.origin == origin, physically_finished) {
            return Ok(false);
        }
        self.gates.remove(&id.serial);
        Ok(true)
    }

    /// Restore only final durable exclusion. New admission remains closed, and
    /// finish_recovery also waits for every old reader holder to be released.
    pub fn restore(&mut self, origin: Origin, scope: Scope) -> Result<GateId> {
        if self.recovery != Recovery::Loading {
            return Err(invalid("exclusion restore requires recovery"));
        }
        let result = self.restore_inner(origin, scope);
        if result.is_err() {
            self.recovery = Recovery::Failed;
        }
        result
    }
    fn restore_inner(&mut self, origin: Origin, scope: Scope) -> Result<GateId> {
        self.validate_origin(origin)?;
        if let Some((&serial, gate)) = self
            .gates
            .iter()
            .find(|(_, gate)| gate.origin == origin && gate.scope == scope)
        {
            if gate.state.phase != Phase::Active && gate.state.granted {
                return Ok(self.gate_id(serial));
            }
            return Err(invalid("restored exclusion was not frozen and granted"));
        }
        if self
            .gates
            .values()
            .any(|gate| overlap(&gate.scope, &scope) && gate.origin != origin)
        {
            return Err(Error::new(
                ErrorCode::Fatal,
                "conflicting durable reader exclusion",
            ));
        }
        let next = allocate(self.next, self.gates.len(), self.gate_capacity).ok_or_else(|| {
            Error::new(ErrorCode::Capacity, "exclusion recovery capacity exhausted")
        })?;
        let id = self.gate_id(self.next);
        self.gates.insert(
            id.serial,
            Gate {
                origin,
                scope,
                source: None,
                // Restart drains all old readers before admission reopens.
                // Durable exclusion needs its original scope and completion,
                // not an exemption for an ephemeral alias that no longer runs.
                alias: None,
                state: GateState {
                    granted: true,
                    phase: Phase::Prepared,
                },
            },
        );
        self.next = next;
        Ok(id)
    }

    fn ready(&self, healthy: bool) -> Result<()> {
        if self.recovery == Recovery::Failed {
            return Err(failed_recovery());
        }
        if !self.is_ready() {
            return Err(Error::new(
                ErrorCode::Busy,
                "reader exclusion recovery incomplete",
            ));
        }
        if !healthy {
            return Err(conflict("reader exclusion authority lost"));
        }
        Ok(())
    }
    fn validate_origin(&self, origin: Origin) -> Result<()> {
        if origin.transaction.incarnation == 0
            || origin.transaction.attempt == 0
            || origin.participant_lease == 0
            || origin.term >= 10
        {
            return Err(invalid("invalid reader exclusion origin"));
        }
        if self
            .readers
            .values()
            .map(|r| r.origin)
            .chain(self.gates.values().map(|g| g.origin))
            .any(|old| old.transaction == origin.transaction && old != origin)
        {
            return Err(conflict("reader exclusion participant identity changed"));
        }
        Ok(())
    }
    fn reader_id(&self, serial: u64) -> ReaderId {
        ReaderId {
            owner: self.owner,
            incarnation: self.incarnation,
            serial,
        }
    }
    fn gate_id(&self, serial: u64) -> GateId {
        GateId {
            owner: self.owner,
            incarnation: self.incarnation,
            serial,
        }
    }
    fn check_id(&self, owner: u32, incarnation: u64, serial: u64) -> Result<()> {
        if owner != self.owner || incarnation != self.incarnation || serial == 0 {
            return Err(conflict("reader exclusion owner or incarnation changed"));
        }
        Ok(())
    }
    fn reader(&self, id: ReaderId, origin: Origin) -> Result<&Reader> {
        self.check_id(id.owner, id.incarnation, id.serial)?;
        let reader = self
            .readers
            .get(&id.serial)
            .ok_or_else(|| conflict("reader claim is missing"))?;
        if reader.origin != origin {
            return Err(conflict("reader owner changed"));
        }
        Ok(reader)
    }
    fn gate(&self, id: GateId, origin: Origin) -> Result<&Gate> {
        self.check_id(id.owner, id.incarnation, id.serial)?;
        let gate = self
            .gates
            .get(&id.serial)
            .ok_or_else(|| conflict("exclusion claim is missing"))?;
        if gate.origin != origin {
            return Err(conflict("exclusion owner changed"));
        }
        Ok(gate)
    }
}
fn overlap(left: &Scope, right: &Scope) -> bool {
    overlaps(left.table(), left.prefix(), right.table(), right.prefix())
}
fn invalid(message: &'static str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
fn conflict(message: &'static str) -> Error {
    Error::new(ErrorCode::Conflict, message)
}
fn failed_recovery() -> Error {
    Error::new(ErrorCode::Fatal, "reader exclusion recovery failed")
}
