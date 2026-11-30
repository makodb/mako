//! A membership claim cannot perform data reads or retain an admission pin.
use super::{Claims, Origin, ReaderId};
use crate::wire::*;
use std::sync::Arc;

pub(crate) struct ConnectionClaim {
    pub(super) claims: Arc<Claims>,
    pub(super) id: ReaderId,
    pub(super) origin: Origin,
}
impl ConnectionClaim {
    // Only Connections::get supplies a completed source. Its borrowed Arc
    // keeps this identity alive while the common Claims mutex is held.
    pub(super) fn source_under(
        &self,
        registry: &sto_core::protocol::reader_exclusion::Registry,
        scope: &sto_core::protocol::write_reservations::Scope,
    ) -> Result<sto_core::protocol::reader_exclusion::Source> {
        registry.completed_source(self.id, self.origin, scope, true, true)
    }

    pub(crate) fn check(&self) -> Result<()> {
        self.claims.check_connection(self.id, self.origin)
    }
}
impl Drop for ConnectionClaim {
    fn drop(&mut self) {
        self.claims.release_connection(self.id, self.origin);
    }
}
