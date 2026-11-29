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
    reader_exclusion::{self, ReadAdmission, ReaderId},
    write_reservations::{Acquisition, Claim, Id, Mode, Registry, MAX_WRITER_CLAIMS},
};

#[path = "scoped_reader.rs"]
mod scoped_reader;
pub(crate) use scoped_reader::Reader;

struct State {
    writers: Registry,
    readers: reader_exclusion::Registry,
    guards: BTreeMap<u64, Weak<Reader>>,
    failure: Option<Error>,
}

const LEASE_MILLIS: u64 = crate::prepared::IDLE_MILLIS;

pub(crate) struct Held {
    pub id: Id,
    pub claim: Claim,
    pub promotion_pending: bool,
}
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
                failure: None,
            }),
        })
    }
    fn with<T>(&self, f: impl FnOnce(&mut Registry, u64) -> Result<T>) -> Result<T> {
        let mut registry = self.registry.lock();
        if let Some(error) = &registry.failure {
            return Err(error.clone());
        }
        let now = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| Error::new(ErrorCode::Capacity, "writer claim clock exhausted"))?;
        f(&mut registry.writers, now)
    }
    pub(crate) fn begin_recovery(&self) -> Result<()> {
        let mut state = self.registry.lock();
        state.writers.begin_recovery()?;
        state.readers.begin_recovery()
    }
    pub(crate) fn finish_recovery(&self) -> Result<()> {
        let mut state = self.registry.lock();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        state.readers.finish_recovery()?;
        state.writers.finish_recovery()
    }
    pub(crate) fn restore(&self, origin: Origin, claim: Claim) -> Result<Held> {
        let id = self
            .registry
            .lock()
            .writers
            .restore(origin, claim.scope.clone(), claim.mode)?;
        Ok(Held {
            id,
            claim,
            promotion_pending: false,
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
        self.with(|r, now| r.revert_promotion(held.id, origin, now, true))?;
        held.claim.mode = Mode::Shared;
        held.promotion_pending = false;
        Ok(())
    }
    pub(crate) fn prepare(
        &self,
        held: &Held,
        origin: Origin,
        protection: &Protection,
    ) -> Result<()> {
        protection.check()?;
        self.with(|r, now| r.prepare(held.id, origin, now, true))
    }
    pub(crate) fn cancel(&self, held: &Held, origin: Origin, before_effects: bool) -> Result<()> {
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
        if !self.registry.lock().writers.finish(held.id, origin, true)? {
            return Err(Error::new(
                ErrorCode::Fatal,
                "completed participant lost its writer claim",
            ));
        }
        Ok(())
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
                ))
            }
            ReadAdmission::Capacity => {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "SQL reader capacity exhausted",
                ))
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
