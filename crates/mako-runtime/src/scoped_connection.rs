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
    pub(crate) fn check(&self) -> Result<()> {
        self.claims.check_connection(self.id, self.origin)
    }
}
impl Drop for ConnectionClaim {
    fn drop(&mut self) {
        self.claims.release_connection(self.id, self.origin);
    }
}
