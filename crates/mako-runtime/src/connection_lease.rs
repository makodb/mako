//! SQL connection membership without a physical snapshot or admission pin.
use crate::{
    storage::{ConnectionAuthority, Protection, Store},
    wire::*,
    writer_claims::{ConnectionClaim, Readers},
};
use parking_lot::Mutex;
use std::{sync::Arc, time::Instant};
use sto_core::protocol::{
    journal::Outcome,
    read_lease::{self, Origin, Registry, MAX_READ_LEASES},
};

pub(crate) const LEASE_MILLIS: u64 = 30_000;

pub(crate) struct Connection {
    authority: ConnectionAuthority,
    claims: Vec<Arc<ConnectionClaim>>,
    scopes: sto_core::protocol::scope_set::ScopeSet,
}
impl Connection {
    pub(crate) fn claim(&self, scope: &sto_core::protocol::write_reservations::Scope) -> Result<&ConnectionClaim> {
        self.scopes.as_slice().iter().position(|saved| saved == scope)
            .map(|index| self.claims[index].as_ref())
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "connection source scope changed"))
    }

    fn check(&self) -> Result<()> {
        self.authority.check()?;
        for claim in &self.claims { claim.check()?; }
        self.authority.check()
    }
}

pub(crate) struct Connections {
    started: Instant,
    registry: Mutex<Registry<Arc<Connection>>>,
    #[cfg(test)]
    offset: std::sync::atomic::AtomicU64,
}
impl Connections {
    pub(crate) fn new(owner: u32) -> Result<Self> {
        Ok(Self {
            started: Instant::now(),
            registry: Mutex::new(Registry::new(
                owner,
                crate::receiver::fresh_lease()?,
                MAX_READ_LEASES,
            )?),
            #[cfg(test)]
            offset: std::sync::atomic::AtomicU64::new(0),
        })
    }

    // Lease -> Claims is the only lock order. Dropping a registry reference can
    // release its membership claim, so this mutex must be separate from Claims.
    fn with<T>(
        &self,
        f: impl FnOnce(&mut Registry<Arc<Connection>>, u64) -> Result<T>,
    ) -> Result<T> {
        let mut registry = self.registry.lock();
        let now = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| Error::new(ErrorCode::Capacity, "connection lease clock exhausted"))?;
        #[cfg(test)]
        let now = now
            .checked_add(self.offset.load(std::sync::atomic::Ordering::Acquire))
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "test connection clock exhausted"))?;
        f(&mut registry, now)
    }

    /// The participant must have completed its original scoped capture. Its
    /// data-reader claim prevents a policy change during this registration.
    pub(crate) fn export(
        &self,
        store: &Store,
        protection: &Protection,
        origin: Origin,
        reader: &Readers,
    ) -> Result<ConnectionLeaseId> {
        let authority = store.connection_authority(protection)?;
        let claims = store
            .writer_claims
            .capture_connections(origin, reader, protection)?;
        let payload = Arc::new(Connection { authority, claims, scopes: reader.scopes().clone() });
        self.with(|registry, now| {
            payload.check()?;
            registry.reserve(origin, payload, now, LEASE_MILLIS).map(id)
        })
    }

    pub(crate) fn export_alias(
        &self,
        store: &Store,
        protection: &Protection,
        origin: Origin,
        scope: sto_core::protocol::write_reservations::Scope,
        claim: Arc<ConnectionClaim>,
    ) -> Result<ConnectionLeaseId> {
        let authority = store.connection_authority(protection)?;
        let payload = Arc::new(Connection { authority, claims: vec![claim], scopes: scope.into() });
        self.with(|registry, now| {
            payload.check()?;
            registry.reserve(origin, payload, now, LEASE_MILLIS).map(id)
        })
    }

    // Only confirmed physical completion activates membership for later SQL
    // transactions. Lease loss never changes an already known source outcome.
    pub(crate) fn complete(
        &self,
        id: ConnectionLeaseId,
        origin: Origin,
        outcome: Outcome,
    ) -> Result<()> {
        self.with(|registry, now| registry.complete(raw(id), origin, outcome, now, true))
    }
    pub(crate) fn get(&self, id: ConnectionLeaseId) -> Result<Arc<Connection>> {
        let connection = self.with(|registry, now| registry.get(raw(id), now, true).cloned())?;
        connection.check()?;
        Ok(connection)
    }
    pub(crate) fn renew(&self, id: ConnectionLeaseId) -> Result<()> {
        self.with(|registry, now| {
            registry.renew_with(raw(id), now, LEASE_MILLIS, |connection| connection.check())
        })
    }
    pub(crate) fn close(&self, id: ConnectionLeaseId) -> Result<()> {
        self.with(|registry, now| registry.close(raw(id), now).map(|_| ()))
    }
    pub(crate) fn sweep(&self) -> Result<()> {
        self.with(|registry, now| registry.sweep(now).map(|_| ()))
    }
    pub(crate) fn clear(&self) {
        self.registry.lock().clear();
    }
    #[cfg(test)]
    pub(crate) fn elapse(&self, millis: u64) {
        self.offset
            .fetch_add(millis, std::sync::atomic::Ordering::AcqRel);
    }
}

fn raw(id: ConnectionLeaseId) -> read_lease::Id {
    read_lease::Id {
        owner: id.owner,
        incarnation: id.incarnation,
        serial: id.serial,
    }
}
fn id(id: read_lease::Id) -> ConnectionLeaseId {
    ConnectionLeaseId {
        owner: id.owner,
        incarnation: id.incarnation,
        serial: id.serial,
    }
}

pub(crate) fn process(store: &Store, request: ConnectionLeaseRequest) -> ConnectionLeaseResponse {
    let result = if request.id.owner != store.owner {
        Err(Error::new(
            ErrorCode::Invalid,
            "connection lease physical owner mismatch",
        ))
    } else {
        match request.action {
            ConnectionLeaseAction::Check => store.connections.get(request.id).map(|_| ()),
            ConnectionLeaseAction::Renew => store.connections.renew(request.id),
            // Release does not require old leadership or authority to survive.
            ConnectionLeaseAction::Close => store.connections.close(request.id),
        }
    };
    ConnectionLeaseResponse {
        id: request.id,
        result,
    }
}
