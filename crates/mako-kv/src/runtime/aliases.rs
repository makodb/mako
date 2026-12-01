use super::*;
use crate::{AliasCapture, CatalogAlias};

impl NativeSession {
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
