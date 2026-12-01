//! Native participant ownership of the bounded writer reservation registry.
use crate::{storage::Protection, wire::*};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::Instant,
};
use sto_core::protocol::{
    read_lease::Origin,
    reader_exclusion::{self, GateId, Phase, ReadAdmission, ReaderId},
    write_reservations::{Acquisition, Claim, Id, Mode, Registry, MAX_WRITER_CLAIMS},
};

#[path = "scoped_reader.rs"]
mod scoped_reader;
pub(crate) use scoped_reader::Reader;
#[path = "scoped_connection.rs"]
mod scoped_connection;
pub(crate) use scoped_connection::ConnectionClaim;

struct State {
    writers: Registry,
    readers: reader_exclusion::Registry,
    guards: BTreeMap<u64, Weak<Reader>>,
    connections: reader_exclusion::Registry,
    connection_guards: BTreeMap<u64, Weak<ConnectionClaim>>,
    failure: Option<Error>,
}

const LEASE_MILLIS: u64 = crate::prepared::IDLE_MILLIS;

pub(crate) struct Held {
    pub id: Id,
    pub claim: Claim,
    pub promotion_pending: bool,
    pub exclusion: Option<GateId>,
    pub exclusion_source: Option<sto_core::protocol::read_lease::Id>,
    pub connection_exclusion: Option<GateId>,
    pub connection_source: Option<ConnectionLeaseId>,
}
impl Held {
    pub(crate) fn frozen(&self) -> Result<sto_core::protocol::journal::writers::Writer> {
        self.check_exclusion_shape()?;
        if self.promotion_pending {
            return Err(Error::new(ErrorCode::Invalid, "writer promotion is not confirmed"));
        }
        sto_core::protocol::journal::writers::Writer::new(
            self.claim.clone(), self.exclusion.is_some(), self.connection_exclusion.is_some(),
        )
    }
    fn check_exclusion_shape(&self) -> Result<()> {
        if self.connection_exclusion.is_some() && self.exclusion.is_none() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "connection exclusion requires reader exclusion",
            ));
        }
        if (self.exclusion.is_some() || self.connection_exclusion.is_some())
            && (self.claim.mode != Mode::Reserved || self.promotion_pending)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "exclusion has no final Reserved writer",
            ));
        }
        Ok(())
    }
}
#[path = "connection_exclusion.rs"]
mod connection_exclusion;

pub(crate) struct Claims {
    started: Instant,
    registry: Mutex<State>,
}
impl Claims {
    pub(crate) fn new(owner: u32) -> Result<Self> {
        Ok(Self {
            started: Instant::now(),
            registry: Mutex::new(State {
                writers: Registry::new(owner, crate::receiver::fresh_lease()?, MAX_WRITER_CLAIMS)?,
                readers: reader_exclusion::Registry::new(
                    owner,
                    crate::receiver::fresh_lease()?,
                    reader_exclusion::MAX_READERS,
                    reader_exclusion::MAX_GATES,
                )?,
                guards: BTreeMap::new(),
                connections: reader_exclusion::Registry::new(
                    owner,
                    crate::receiver::fresh_lease()?,
                    reader_exclusion::MAX_READERS,
                    reader_exclusion::MAX_GATES,
                )?,
                connection_guards: BTreeMap::new(),
                failure: None,
            }),
        })
    }
    fn with<T>(&self, f: impl FnOnce(&mut Registry, u64) -> Result<T>) -> Result<T> {
        self.with_state(|state, now| f(&mut state.writers, now))
    }
    fn with_state<T>(&self, f: impl FnOnce(&mut State, u64) -> Result<T>) -> Result<T> {
        let mut registry = self.registry.lock();
        if let Some(error) = &registry.failure {
            return Err(error.clone());
        }
        let now = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| Error::new(ErrorCode::Capacity, "writer claim clock exhausted"))?;
        f(&mut registry, now)
    }
    pub(crate) fn begin_recovery(&self) -> Result<()> {
        let mut state = self.registry.lock();
        state.writers.begin_recovery()?;
        state.connections.begin_recovery()?;
        state.readers.begin_recovery()
    }
    pub(crate) fn finish_recovery(&self) -> Result<()> {
        let mut state = self.registry.lock();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        state.readers.finish_recovery()?;
        state.connections.finish_recovery()?;
        state.writers.finish_recovery()
    }
    pub(crate) fn restore(
        &self,
        origin: Origin,
        claim: Claim,
        reader_exclusion: bool,
        connection_exclusion: bool,
    ) -> Result<Held> {
        self.with_state(|state, _| {
            let result = (|| {
                if connection_exclusion && !reader_exclusion {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "connection exclusion requires reader exclusion",
                    ));
                }
                if reader_exclusion && claim.mode != Mode::Reserved {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "reader exclusion requires a Reserved writer",
                    ));
                }
                let id = state
                    .writers
                    .restore(origin, claim.scope.clone(), claim.mode)?;
                let exclusion = if reader_exclusion {
                    Some(state.readers.restore(origin, claim.scope.clone())?)
                } else {
                    None
                };
                let connection_exclusion = if connection_exclusion {
                    Some(state.connections.restore(origin, claim.scope.clone())?)
                } else {
                    None
                };
                Ok(Held {
                    id,
                    claim,
                    promotion_pending: false,
                    exclusion,
                    exclusion_source: None,
                    connection_exclusion,
                    connection_source: None,
                })
            })();
            if let Err(error) = &result {
                // A partial restore must not reopen either admission registry.
                state.failure = Some(error.clone());
            }
            result
        })
    }
    pub(crate) fn acquire(
        &self,
        origin: Origin,
        claim: &Claim,
        protection: &Protection,
    ) -> Result<Acquisition> {
        protection.check()?;
        self.with(|r, now| {
            r.acquire(
                origin,
                claim.scope.clone(),
                claim.mode,
                now,
                LEASE_MILLIS,
                true,
            )
        })
    }
    pub(crate) fn renew(&self, held: &Held, origin: Origin, protection: &Protection) -> Result<()> {
        protection.check()?;
        self.with(|r, now| r.renew(held.id, origin, now, LEASE_MILLIS, true))
    }
    pub(crate) fn promote(
        &self,
        held: &mut Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<Acquisition> {
        protection.check()?;
        if held.exclusion.is_some() || held.connection_exclusion.is_some() {
            return Err(Error::new(
                ErrorCode::Conflict,
                "reader exclusion fixes Reserved ownership",
            ));
        }
        let acquisition =
            self.with(|r, now| r.promote(held.id, origin, now, LEASE_MILLIS, true))?;
        if let Acquisition::Granted(id) = acquisition {
            // Own the replacement before any later fallible check or reply.
            held.id = id;
            held.claim.mode = Mode::Reserved;
            held.promotion_pending = true;
        }
        Ok(acquisition)
    }
    pub(crate) fn confirm_promotion(
        &self,
        held: &mut Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<()> {
        protection.check()?;
        self.with(|r, now| r.confirm_promotion(held.id, origin, now, true))?;
        held.promotion_pending = false;
        Ok(())
    }
    pub(crate) fn revert_promotion(
        &self,
        held: &mut Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<()> {
        protection.check()?;
        if held.exclusion.is_some() || held.connection_exclusion.is_some() {
            return Err(Error::new(
                ErrorCode::Conflict,
                "reader exclusion fixes Reserved ownership",
            ));
        }
        self.with(|r, now| r.revert_promotion(held.id, origin, now, true))?;
        held.claim.mode = Mode::Shared;
        held.promotion_pending = false;
        Ok(())
    }
    pub(crate) fn exclude(
        &self,
        held: &mut Held,
        origin: Origin,
        source: Option<sto_core::protocol::read_lease::Id>,
        reader: Option<&Reader>,
        protection: &Protection,
    ) -> Result<reader_exclusion::Admission> {
        use reader_exclusion::{Admission, Exclusion};
        protection.check()?;
        self.with_state(|state, now| {
            if held.claim.mode != Mode::Reserved || held.promotion_pending {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "reader exclusion requires final Reserved ownership",
                ));
            }
            state
                .writers
                .renew(held.id, origin, now, LEASE_MILLIS, true)?;
            state
                .writers
                .check_reserved(held.id, origin, &held.claim.scope, now, true)?;
            let result = if let Some(gate) = held.exclusion {
                if held.exclusion_source != source {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "reader exclusion source changed",
                    ));
                }
                state.readers.advance(gate, origin, true, true)?
            } else {
                let exemption = match (source, reader) {
                    (None, None) => None,
                    (Some(_), Some(reader)) => {
                        Some(reader.source_under(&state.readers, &held.claim.scope)?)
                    }
                    _ => {
                        return Err(Error::new(
                            ErrorCode::Invalid,
                            "reader exclusion source is not confirmed",
                        ))
                    }
                };
                state
                    .readers
                    .request(origin, held.claim.scope.clone(), exemption, true, true)?
            };
            match result {
                Exclusion::Pending(gate) | Exclusion::Granted(gate) => {
                    // Own partial admission before any later check or reply.
                    held.exclusion = Some(gate);
                    held.exclusion_source = source;
                    Ok(if matches!(result, Exclusion::Granted(_)) {
                        Admission::Granted
                    } else {
                        Admission::Pending
                    })
                }
                Exclusion::Capacity => Ok(Admission::Capacity),
                Exclusion::Blocked => Err(Error::new(
                    ErrorCode::Conflict,
                    "Reserved writer conflicts with another reader gate",
                )),
            }
        })
    }

    pub(crate) fn prepare(
        &self,
        held: &Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<()> {
        protection.check()?;
        self.with_state(|state, now| {
            held.check_exclusion_shape()?;
            // Refusal must not freeze just one domain. Validate all gates
            // before changing writer or exclusion ownership.
            for (gate, registry) in [
                (held.exclusion, &state.readers),
                (held.connection_exclusion, &state.connections),
            ] {
                if let Some(gate) = gate {
                    let saved = registry.state(gate, origin)?;
                    if !saved.granted || saved.phase == Phase::Uncertain {
                        return Err(Error::new(ErrorCode::Busy, "exclusion is not granted"));
                    }
                }
            }
            // A failed writer prepare has not changed ownership. Once it
            // succeeds, any later failure fences all admission until repair.
            state.writers.prepare(held.id, origin, now, true)?;
            let result: Result<()> = (|| {
                for (gate, registry) in [
                    (held.exclusion, &mut state.readers),
                    (held.connection_exclusion, &mut state.connections),
                ] {
                    if let Some(gate) = gate {
                        if registry.state(gate, origin)?.phase != Phase::Prepared {
                            registry.prepare(gate, origin, true, true)?;
                        }
                    }
                }
                Ok(())
            })();
            if let Err(error) = &result {
                state.failure = Some(error.clone());
            }
            result
        })
    }
    pub(crate) fn before_lock(
        &self,
        held: &Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<()> {
        protection.check()?;
        self.with_state(|state, now| {
            held.check_exclusion_shape()?;
            state
                .writers
                .renew(held.id, origin, now, LEASE_MILLIS, true)?;
            for (gate, registry) in [
                (held.exclusion, &state.readers),
                (held.connection_exclusion, &state.connections),
            ] {
                if let Some(gate) = gate {
                    let saved = registry.state(gate, origin)?;
                    if !saved.granted || saved.phase != Phase::Active {
                        return Err(Error::new(
                            ErrorCode::Busy,
                            "exclusion must be granted before locking",
                        ));
                    }
                }
            }
            Ok(())
        })
    }
    pub(crate) fn cancel(&self, held: &Held, origin: Origin, before_effects: bool) -> Result<()> {
        if held.exclusion.is_some() || held.connection_exclusion.is_some() {
            return Err(Error::new(
                ErrorCode::Conflict,
                "reader exclusion requires physical abort",
            ));
        }
        if !self
            .registry
            .lock()
            .writers
            .cancel_before_effects(held.id, origin, before_effects)?
        {
            return Err(Error::new(
                ErrorCode::Conflict,
                "writer claim cannot be retracted",
            ));
        }
        Ok(())
    }
    pub(crate) fn finish(&self, held: &Held, origin: Origin) -> Result<()> {
        let mut state = self.registry.lock();
        let result = (|| {
            held.check_exclusion_shape()?;
            if let Some(gate) = held.exclusion {
                state.readers.state(gate, origin)?;
            }
            if let Some(gate) = held.connection_exclusion {
                state.connections.state(gate, origin)?;
            }
            if !state.writers.finish(held.id, origin, true)? {
                return Err(Error::new(
                    ErrorCode::Fatal,
                    "completed participant lost its writer claim",
                ));
            }
            if let Some(gate) = held.exclusion {
                if !state.readers.finish(gate, origin, true)? {
                    return Err(Error::new(
                        ErrorCode::Fatal,
                        "completed participant lost reader exclusion",
                    ));
                }
            }
            if let Some(gate) = held.connection_exclusion {
                if !state.connections.finish(gate, origin, true)? {
                    return Err(Error::new(
                        ErrorCode::Fatal,
                        "completed participant lost connection exclusion",
                    ));
                }
            }
            Ok(())
        })();
        if let Err(error) = &result {
            // No capture or writer admission may observe a partial release.
            state.failure.get_or_insert_with(|| error.clone());
        }
        result
    }

    /// A single Arc owns each claim. Duplicate capture shares that Arc; it must
    /// never create independently dropping guards for one registry identity.
    pub(crate) fn capture_reader(
        self: &Arc<Self>,
        origin: Origin,
        scope: &sto_core::protocol::write_reservations::Scope,
        protection: &Protection,
    ) -> Result<Arc<Reader>> {
        protection.check()?;
        let mut state = self.registry.lock();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        if !state.writers.is_ready() {
            return Err(Error::new(
                ErrorCode::Busy,
                "writer admission recovery incomplete",
            ));
        }
        let id = match state.readers.acquire_reader(origin, scope.clone(), true)? {
            ReadAdmission::Granted(id) => id,
            ReadAdmission::Blocked => {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "SQL scope excludes new readers",
                ));
            }
            ReadAdmission::Capacity => {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "SQL reader capacity exhausted",
                ));
            }
        };
        if let Some(prior) = state.guards.get(&id.serial) {
            return prior
                .upgrade()
                .ok_or_else(|| Error::new(ErrorCode::Busy, "previous reader is finishing"));
        }
        let reader = Arc::new(Reader::new(self.clone(), id, origin, scope.clone()));
        state.guards.insert(id.serial, Arc::downgrade(&reader));
        Ok(reader)
    }

    fn check_reader(&self, id: ReaderId, origin: Origin) -> Result<()> {
        let state = self.registry.lock();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        state
            .readers
            .check_reader(id, origin, state.writers.is_ready())
            .map(|_| ())
    }

    pub(crate) fn capture_connection(
        self: &Arc<Self>,
        origin: Origin,
        reader: &Reader,
        protection: &Protection,
    ) -> Result<Arc<ConnectionClaim>> {
        protection.check()?;
        self.with_state(|state, _| {
            if reader.origin != origin {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "connection seed participant changed",
                ));
            }
            state
                .readers
                .check_reader(reader.id, origin, state.writers.is_ready())?;
            let id = match state
                .connections
                .acquire_reader(origin, reader.scope().clone(), true)?
            {
                ReadAdmission::Granted(id) => id,
                ReadAdmission::Blocked => {
                    return Err(Error::new(
                        ErrorCode::Busy,
                        "SQL scope excludes new connections",
                    ))
                }
                ReadAdmission::Capacity => {
                    return Err(Error::new(
                        ErrorCode::Capacity,
                        "SQL connection capacity exhausted",
                    ))
                }
            };
            if let Some(prior) = state.connection_guards.get(&id.serial) {
                return prior.upgrade().ok_or_else(|| {
                    Error::new(ErrorCode::Busy, "previous connection is finishing")
                });
            }
            let claim = Arc::new(ConnectionClaim {
                claims: self.clone(),
                id,
                origin,
            });
            state
                .connection_guards
                .insert(id.serial, Arc::downgrade(&claim));
            Ok(claim)
        })
    }

    fn check_connection(&self, id: ReaderId, origin: Origin) -> Result<()> {
        self.with_state(|state, _| {
            state
                .connections
                .check_reader(id, origin, state.writers.is_ready())
                .map(|_| ())
        })
    }

    fn release_connection(&self, id: ReaderId, origin: Origin) {
        let mut state = self.registry.lock();
        let result = state.connections.release_reader(id, origin, true);
        state.connection_guards.remove(&id.serial);
        if !matches!(result, Ok(true)) {
            state.failure.get_or_insert_with(|| {
                result.err().unwrap_or_else(|| {
                    Error::new(ErrorCode::Fatal, "connection lost its admission claim")
                })
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn connection_count(&self) -> usize {
        self.registry.lock().connections.reader_count()
    }

    fn release_reader(&self, id: ReaderId, origin: Origin) {
        let mut state = self.registry.lock();
        // Called only from the last Arc's Drop. Exported views and requests
        // clone the same Arc, so no borrower can still use this claim.
        let result = state.readers.release_reader(id, origin, true);
        state.guards.remove(&id.serial);
        if !matches!(result, Ok(true)) {
            state.failure.get_or_insert_with(|| {
                result.err().unwrap_or_else(|| {
                    Error::new(ErrorCode::Fatal, "physical reader lost its admission claim")
                })
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn reader_count(&self) -> usize {
        self.registry.lock().readers.reader_count()
    }
}

#[cfg(all(test, feature = "logging", feature = "rocksdb-engine"))]
#[path = "writer_claim_tests.rs"]
mod tests;
