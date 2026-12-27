//! One admission claim shared by a participant, exported views and their users.
use super::{Claims, Origin, ReaderId};
use crate::{
    storage::Protection,
    wire::*,
};
use std::sync::Arc;
use sto_core::protocol::write_reservations::Scope;

pub(crate) struct Reader {
    claims: Arc<Claims>,
    pub(super) id: ReaderId,
    pub(super) origin: Origin,
    pub(super) alias: Option<u64>,
    scope: Scope,
}
impl Reader {
    pub(super) fn new(claims: Arc<Claims>, id: ReaderId, origin: Origin, scope: Scope) -> Self {
        Self {
            claims,
            id,
            origin,
            alias: None,
            scope,
        }
    }
    pub(super) fn new_alias(claims: Arc<Claims>, id: ReaderId, origin: Origin, scope: Scope, alias: u64) -> Self {
        let mut reader = Self::new(claims, id, origin, scope);
        reader.alias = Some(alias);
        reader
    }
    pub(crate) fn scope(&self) -> &Scope {
        &self.scope
    }
    // Called only under the common Claims mutex, after the source View has
    // confirmed its original physical completion and is retained by the caller.
    pub(super) fn source_under(
        &self,
        registry: &sto_core::protocol::reader_exclusion::Registry,
        scope: &Scope,
    ) -> Result<sto_core::protocol::reader_exclusion::Source> {
        registry.completed_source(self.id, self.origin, scope, true, true)
    }
    pub(crate) fn check(&self, protection: &Protection) -> Result<()> {
        protection.check()?;
        self.claims.check_reader(self.id, self.origin)
    }
    fn table(&self, table: TableKey) -> bool {
        table.table == self.scope.table() && table.warehouse == 0
    }
    pub(crate) fn point(&self, access: &Access, key: &[u8]) -> Result<()> {
        if !self.table(access.table) || key.len() > MAX_KEY || !key.starts_with(self.scope.prefix())
        {
            return Err(outside());
        }
        Ok(())
    }
    pub(crate) fn range(&self, access: &Access, lower: &Bound, upper: &Bound) -> Result<()> {
        let prefix = self.scope.prefix();
        let mut end = prefix.to_vec();
        while end.last() == Some(&u8::MAX) {
            end.pop();
        }
        let end = if let Some(last) = end.last_mut() {
            *last += 1;
            Some(end)
        } else {
            None
        };
        let low = match lower {
            Bound::Unbounded => prefix.is_empty(),
            Bound::Included(key) | Bound::Excluded(key) => key.starts_with(prefix),
        };
        let high = match upper {
            Bound::Unbounded => end.is_none(),
            Bound::Included(key) => key.starts_with(prefix),
            Bound::Excluded(key) => key.starts_with(prefix) || end.as_ref() == Some(key),
        };
        if !self.table(access.table) || !low || !high {
            return Err(outside());
        }
        Ok(())
    }

}
impl Drop for Reader {
    fn drop(&mut self) {
        self.claims.release_reader(self.id, self.origin);
    }
}
fn outside() -> Error {
    Error::new(
        ErrorCode::Invalid,
        "operation is outside the captured SQL reader scope",
    )
}
