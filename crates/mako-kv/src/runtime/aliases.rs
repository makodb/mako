use super::*;
use crate::{AliasCapture, CatalogAlias};

impl NativeSession {
    pub(super) fn export_alias_membership(
        &mut self,
        alias: &CatalogAlias,
    ) -> Result<Arc<dyn ConnectionLease>> {
        let native = self.checked_alias(alias)?;
        if let Some(connection) = self.alias_connections.get(&alias.serial()) {
            return Ok(connection.clone());
        }
        let Response::Connection(inner) = self.call(Command::ExportAliasConnection(native))? else {
            unreachable!()
        };
        self.readers.register_connection(&inner)?;
        let connection = Arc::new(NativeConnection {
            inner,
            shared: self.shared.clone(),
            access: TableScope::Sql(alias.scope().clone().into()),
            _maintenance: self.readers.clone(),
            _cleanup: self._cleanup.clone(),
            id: self.id,
        });
        self.alias_connections
            .insert(alias.serial(), connection.clone());
        Ok(connection)
    }

    pub(super) fn bind_alias_membership(
        &mut self,
        alias: &CatalogAlias,
        source: Arc<dyn ConnectionLease>,
    ) -> Result<()> {
        let native = self.checked_alias(alias)?;
        if let Some(prior) = self.alias_connection_sources.get(&alias.serial()) {
            return if Arc::ptr_eq(prior, &source) {
                Ok(())
            } else {
                Err(Error::invalid("alias connection source changed").with_transaction(self.id))
            };
        }
        let inner = (source.as_ref() as &dyn std::any::Any)
            .downcast_ref::<NativeConnection>()
            .ok_or_else(|| {
                Error::invalid("alias connection provider changed").with_transaction(self.id)
            })?;
        if !Arc::ptr_eq(&self.shared, &inner.shared)
            || !matches!(&inner.access, TableScope::Sql(scopes) if scopes.as_slice() == [alias.scope().clone()])
        {
            return Err(Error::invalid("alias connection runtime or scope changed")
                .with_transaction(self.id));
        }
        if self
            .alias_modes
            .keys()
            .any(|serial| self.aliases[serial].scope() == native.scope())
            || self.admitted.as_ref().is_some_and(|modes| {
                modes
                    .as_slice()
                    .iter()
                    .any(|(scope, _)| scope == alias.scope())
            })
        {
            return Err(
                Error::invalid("alias connection must precede catalog writer admission")
                    .with_transaction(self.id),
            );
        }
        inner.check()?;
        self.call(Command::BindAliasConnection(native, inner.inner.clone()))?;
        self.alias_connection_sources.insert(alias.serial(), source);
        Ok(())
    }

    pub(super) fn capture_alias(&mut self, scope: SqlScope) -> Result<AliasCapture> {
        let TableScope::Sql(scopes) = &self.access else {
            return Err(
                Error::unsupported("catalog aliases require SQL scopes").with_transaction(self.id)
            );
        };
        if !scopes.as_slice().contains(&scope) {
            return Err(
                Error::invalid("alias requires an exact authorized SQL scope")
                    .with_transaction(self.id),
            );
        }
        self.ensure_sql_read_view()?;
        let response = self.call(Command::CaptureAlias(scope.claim(WriteMode::Shared).scope))?;
        let Response::AliasCapture(capture) = response else {
            unreachable!()
        };
        Ok(match capture {
            client::CatalogCapture::Ready(view) => {
                if view.transaction_id() != self.id
                    || view.scope() != &scope.claim(WriteMode::Shared).scope
                    || self.aliases.contains_key(&view.serial())
                {
                    return Err(Error::new(
                        ErrorKind::IOError,
                        "provider changed catalog capture identity",
                    )
                    .with_transaction(self.id));
                }
                let alias = CatalogAlias::new(self.id, view.serial(), scope)?;
                self.aliases.insert(alias.serial(), view);
                AliasCapture::Ready(alias)
            }
            client::CatalogCapture::Blocked => AliasCapture::Blocked,
            client::CatalogCapture::Capacity => AliasCapture::Capacity,
        })
    }

    pub(super) fn checked_alias(&self, alias: &CatalogAlias) -> Result<client::CatalogReadView> {
        self.aliases
            .get(&alias.serial())
            .filter(|view| {
                alias.transaction_id() == self.id
                    && view.transaction_id() == self.id
                    && view.scope() == &alias.scope().claim(WriteMode::Shared).scope
            })
            .cloned()
            .ok_or_else(|| {
                Error::invalid("alias is not a confirmed capture in this transaction")
                    .with_transaction(self.id)
            })
    }

    pub(super) fn alias_point(
        &self,
        alias: &CatalogAlias,
        key: &[u8],
    ) -> Result<client::CatalogReadView> {
        let view = self.checked_alias(alias)?;
        alias
            .scope()
            .check_point(alias.scope().table(), key)
            .map_err(|e| e.with_transaction(self.id))?;
        Ok(view)
    }

    pub(super) fn admit_alias(
        &mut self,
        alias: &CatalogAlias,
        mode: WriteMode,
    ) -> Result<WriteAdmission> {
        let view = self.checked_alias(alias)?;
        let Response::Admission(admission) = self.call(Command::AdmitAlias(view, mode))? else {
            unreachable!()
        };
        if admission == WriteAdmission::Admitted {
            self.alias_modes
                .entry(alias.serial())
                .and_modify(|prior| {
                    if mode == WriteMode::Reserved {
                        *prior = mode;
                    }
                })
                .or_insert(mode);
        }
        Ok(admission)
    }

    pub(super) fn mutate_alias(
        &mut self,
        alias: &CatalogAlias,
        key: &[u8],
        value: Option<&[u8]>,
    ) -> Result<()> {
        let view = self.alias_point(alias, key)?;
        if value.is_some_and(|value| value.len() > sto_core::limits::MAX_VALUE) {
            return Err(
                Error::invalid("alias value exceeds native limit").with_transaction(self.id)
            );
        }
        let admission = self.admit_alias(alias, WriteMode::Shared)?;
        crate::scope::admission_result(admission).map_err(|e| e.with_transaction(self.id))?;
        let mutation = if value.is_some() {
            w::Mutation::Put
        } else {
            w::Mutation::Remove
        };
        // Native alias Remove records absence and returns false for a missing
        // row. It needs no separate existence request or duplicate mutation.
        self.call(Command::MutateAlias(
            view,
            mutation,
            key.to_vec(),
            value.unwrap_or_default().to_vec(),
        ))
        .map(|_| ())
    }
}
