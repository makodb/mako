//! Native participant ownership of the bounded writer reservation registry.
use crate::{storage::Protection, wire::*};
use parking_lot::Mutex;
use std::time::Instant;
use sto_core::protocol::{
    read_lease::Origin,
    write_reservations::{Acquisition, Claim, Id, Registry, MAX_WRITER_CLAIMS},
};

const LEASE_MILLIS: u64 = crate::prepared::IDLE_MILLIS;

pub(crate) struct Held {
    pub id: Id,
    pub claim: Claim,
}
pub(crate) struct Claims {
    started: Instant,
    registry: Mutex<Registry>,
}
impl Claims {
    pub(crate) fn new(owner: u32) -> Result<Self> {
        Ok(Self {
            started: Instant::now(),
            registry: Mutex::new(Registry::new(
                owner,
                crate::receiver::fresh_lease()?,
                MAX_WRITER_CLAIMS,
            )?),
        })
    }
    fn with<T>(&self, f: impl FnOnce(&mut Registry, u64) -> Result<T>) -> Result<T> {
        let mut registry = self.registry.lock();
        let now = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| Error::new(ErrorCode::Capacity, "writer claim clock exhausted"))?;
        f(&mut registry, now)
    }
    pub(crate) fn begin_recovery(&self) -> Result<()> {
        self.registry.lock().begin_recovery()
    }
    pub(crate) fn finish_recovery(&self) -> Result<()> {
        self.registry.lock().finish_recovery()
    }
    pub(crate) fn restore(&self, origin: Origin, claim: Claim) -> Result<Held> {
        let id = self
            .registry
            .lock()
            .restore(origin, claim.scope.clone(), claim.mode)?;
        Ok(Held { id, claim })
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
        if !self.registry.lock().finish(held.id, origin, true)? {
            return Err(Error::new(
                ErrorCode::Fatal,
                "completed participant lost its writer claim",
            ));
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "logging", feature = "rocksdb-engine"))]
#[path = "writer_claim_tests.rs"]
mod tests;
