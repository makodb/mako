//! Immutable catalog authorization and shared ownership of all reader claims.
use super::*;
use crate::storage::shard_error;
use sto_core::protocol::{scope_set::ScopeSet, write_reservations::Scope};

#[derive(Clone)]
pub(crate) struct Readers {
    pub(super) scopes: ScopeSet,
    pub(super) guards: Vec<Arc<Reader>>,
}
impl Readers {
    pub(crate) fn single(reader: Arc<Reader>) -> Self {
        Self { scopes: reader.scope().clone().into(), guards: vec![reader] }
    }
    pub(crate) fn scopes(&self) -> &ScopeSet {
        &self.scopes
    }
    pub(crate) fn find(&self, scope: &Scope) -> Option<&Arc<Reader>> {
        self.guards.iter().find(|reader| reader.scope() == scope)
    }
    pub(crate) fn check(&self, protection: &Protection) -> Result<()> {
        for reader in &self.guards {
            reader.check(protection)?;
        }
        Ok(())
    }
    pub(crate) fn point(&self, access: &Access, key: &[u8]) -> Result<()> {
        if self
            .guards
            .iter()
            .any(|reader| reader.point(access, key).is_ok())
        {
            Ok(())
        } else {
            Err(outside())
        }
    }
    pub(crate) fn range(&self, access: &Access, lower: &Bound, upper: &Bound) -> Result<()> {
        if self
            .guards
            .iter()
            .any(|reader| reader.range(access, lower, upper).is_ok())
        {
            Ok(())
        } else {
            Err(outside())
        }
    }
    pub(crate) fn action(&self, action: &Action) -> Result<()> {
        match action {
            Action::Get { access, key } => self.point(access, key),
            Action::Scan {
                access,
                lower,
                upper,
                ..
            } => self.range(access, lower, upper),
            Action::ScanPage { access, request } => {
                let request = mako_sharding::full_scan_core::BoundRequest::decode(request)
                    .map_err(shard_error)?;
                self.range(
                    access,
                    &Bound::Included(request.bounds.lo),
                    &request.bounds.hi.map_or(Bound::Unbounded, Bound::Excluded),
                )
            }
            Action::Stage { writes } => {
                for write in writes {
                    self.point(&write.access, &write.key)?;
                }
                Ok(())
            }
            Action::AcquireWriter { claim, .. } | Action::PromoteWriter { claim, .. }
                if !self.scopes.contains_scope(&claim.scope) =>
            {
                Err(outside())
            }
            Action::ExcludeReaders { scope, .. } | Action::ExcludeConnections { scope, .. }
                if !self.scopes.contains_scope(scope) =>
            {
                Err(outside())
            }
            Action::CaptureScopedReadView { scope, .. }
                if self.scopes.as_slice() != [scope.clone()] =>
            {
                Err(outside())
            }
            Action::CaptureCatalogReadView { scopes, .. } if *scopes != self.scopes => {
                Err(outside())
            }
            // The legacy request cannot silently erase scoped authorization.
            Action::CaptureReadView { .. } => Err(outside()),
            _ => Ok(()),
        }
    }
}
fn outside() -> Error {
    Error::new(
        ErrorCode::Invalid,
        "operation is outside the captured SQL reader scopes",
    )
}
