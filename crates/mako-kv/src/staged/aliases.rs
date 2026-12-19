use super::*;
use crate::{AliasCapture, CatalogAlias};
use std::sync::Arc;

pub(super) struct AliasState {
    pub(super) handle: CatalogAlias,
    pub(super) mode: Option<WriteMode>,
    pub(super) predecessor: Option<CatalogAlias>,
}

impl StagedSession {
    /// Captures survive savepoint rollback. Only private mutations enter the
    /// undo stack; releasing a mark cannot refresh or discard a read dependency.
    pub fn capture_catalog_alias(&mut self, scope: SqlScope) -> Result<AliasCapture> {
        self.healthy()?;
        if self
            .scope
            .as_ref()
            .is_none_or(|scopes| !scopes.as_slice().contains(&scope))
        {
            return Err(
                Error::invalid("alias requires an exact authorized SQL scope")
                    .with_transaction(self.id),
            );
        }
        if self
            .changes
            .keys()
            .any(|(target, _)| matches!(target, Target::Table(_)))
        {
            return Err(
                Error::unsupported("catalog aliases cannot follow legacy staged effects")
                    .with_transaction(self.id),
            );
        }
        let bytes: usize = self
            .aliases
            .values()
            .map(|alias| 16 + alias.handle.scope().prefix().len())
            .sum();
        if self.aliases.len() >= sto_core::protocol::catalog_view::MAX_VIEWS
            || bytes.saturating_add(16 + scope.prefix().len())
                > sto_core::protocol::catalog_view::MAX_DESCRIPTOR_BYTES
        {
            return Ok(AliasCapture::Capacity);
        }
        let prior: Vec<_> = self.aliases.keys().copied().collect();
        let id = self.id;
        let capture = self.call(|inner| {
            let capture = inner.capture_catalog_alias(scope.clone())?;
            if let AliasCapture::Ready(alias) = &capture {
                if alias.transaction_id() != id
                    || alias.scope() != &scope
                    || prior.contains(&alias.serial())
                {
                    return Err(Error::invalid("provider changed catalog alias identity"));
                }
            }
            Ok(capture)
        })?;
        if let AliasCapture::Ready(alias) = &capture {
            self.aliases.insert(
                alias.serial(),
                AliasState {
                    handle: alias.clone(),
                    mode: None,
                    predecessor: None,
                },
            );
        }
        Ok(capture)
    }

    fn alias_target(&self, alias: &CatalogAlias) -> Result<Target> {
        self.healthy()?;
        if alias.transaction_id() != self.id
            || self
                .aliases
                .get(&alias.serial())
                .is_none_or(|state| &state.handle != alias)
        {
            return Err(
                Error::invalid("alias is not a confirmed capture in this staged session")
                    .with_transaction(self.id),
            );
        }
        Ok(Target::Alias {
            serial: alias.serial(),
            table: alias.scope().table(),
        })
    }

    /// Typed refusal preserves the original attempt, overlays and savepoints.
    /// Successful admission survives ROLLBACK TO even if it removes every write.
    pub fn admit_alias_write(&mut self, alias: &CatalogAlias, mode: WriteMode) -> Result<()> {
        self.alias_target(alias)?;
        if self.aliases[&alias.serial()]
            .mode
            .is_some_and(|prior| prior == mode || prior == WriteMode::Reserved)
        {
            return Ok(());
        }
        let admission = self.call(|inner| inner.admit_alias_write(alias, mode))?;
        crate::scope::admission_result(admission).map_err(|e| e.with_transaction(self.id))?;
        self.aliases
            .get_mut(&alias.serial())
            .expect("checked alias")
            .mode = Some(mode);
        self.drop_inherited_alias(alias.serial());
        Ok(())
    }

    /// Promote this alias and retain partial exclusion across retry and undo.
    pub fn exclude_alias_readers(
        &mut self,
        alias: &CatalogAlias,
    ) -> Result<crate::ReaderExclusion> {
        self.admit_alias_write(alias, WriteMode::Reserved)?;
        self.call(|inner| inner.exclude_alias_readers(alias))
    }

    pub fn export_alias_connection(
        &mut self,
        alias: &CatalogAlias,
    ) -> Result<std::sync::Arc<dyn crate::ConnectionLease>> {
        self.alias_target(alias)?;
        self.call(|inner| inner.export_alias_connection(alias))
    }
    pub fn bind_alias_connection(
        &mut self,
        alias: &CatalogAlias,
        source: std::sync::Arc<dyn crate::ConnectionLease>,
    ) -> Result<()> {
        self.alias_target(alias)?;
        self.call(|inner| inner.bind_alias_connection(alias, source))
    }
    pub fn exclude_alias_connections(
        &mut self,
        alias: &CatalogAlias,
    ) -> Result<crate::ReaderExclusion> {
        self.admit_alias_write(alias, WriteMode::Reserved)?;
        self.call(|inner| inner.exclude_alias_connections(alias))
    }

    pub fn get_alias(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let target = self.alias_target(alias)?;
        self.get_from(target, key)
    }
    /// Private metadata cannot stand in for the provider's authority check.
    pub fn validate_catalog_alias(&mut self, alias: &CatalogAlias) -> Result<bool> {
        self.alias_target(alias)?;
        self.call(|inner| inner.validate_catalog_alias(alias))
    }
    /// This identifies the provider's base only. The caller must separately
    /// account for private writes and inherited committed overlays.
    pub fn catalog_snapshot(&mut self, alias: &CatalogAlias) -> Result<crate::CatalogSnapshot> {
        self.alias_target(alias)?;
        self.call(|inner| inner.catalog_snapshot(alias))
    }
    pub fn track_catalog_publication(
        &mut self,
        alias: &CatalogAlias,
    ) -> Result<Option<Arc<dyn crate::CatalogPublication>>> {
        self.alias_target(alias)?;
        self.call(|inner| inner.track_catalog_publication(alias))
    }
    pub fn put_alias(&mut self, alias: &CatalogAlias, key: &[u8], value: &[u8]) -> Result<()> {
        let target = self.alias_target(alias)?;
        self.mutate_target(target, key, Some(value))
    }
    pub fn delete_alias(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<()> {
        let target = self.alias_target(alias)?;
        self.mutate_target(target, key, None)
    }
    pub fn scan_alias(
        &mut self,
        alias: &CatalogAlias,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        let target = self.alias_target(alias)?;
        self.scan_from(target, lower, upper, reverse, limit)
    }
    /// Read a nonempty prefix of the visible rows when any remain. Stop
    /// before exceeding the byte budget. If even the first row cannot fit,
    /// return Incomplete. Resume strictly beyond the last returned key.
    /// A short nonempty batch does not establish range exhaustion.
    pub fn scan_alias_batch(
        &mut self,
        alias: &CatalogAlias,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limits: PageLimits,
    ) -> Result<Vec<Row>> {
        let target = self.alias_target(alias)?;
        if limits.rows == 0
            || limits.rows > 4096
            || limits.bytes == 0
            || limits.bytes > sto_core::limits::MAX_TRANSACTION_BYTES
        {
            return Err(Error::invalid("invalid alias batch budget"));
        }
        self.collect_range(target, lower, upper, reverse, limits.rows, Some(limits.bytes))
    }
    pub fn alias_cursor(
        &self,
        alias: &CatalogAlias,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Cursor> {
        self.target_cursor(self.alias_target(alias)?, lower, upper, reverse)
    }

    pub(super) fn check_target_point(&self, target: Target, key: &[u8]) -> Result<()> {
        match target {
            Target::Table(table) => self.check_point(table, key),
            Target::Alias { serial, table } => self.aliases[&serial]
                .handle
                .scope()
                .check_point(table, key)
                .map_err(|e| e.with_transaction(self.id)),
        }
    }
    pub(super) fn check_target_range(
        &self,
        target: Target,
        lower: &Bound,
        upper: &Bound,
    ) -> Result<()> {
        match target {
            Target::Table(table) => self.check_range(table, lower, upper),
            Target::Alias { serial, table } => self.aliases[&serial]
                .handle
                .scope()
                .check_range(table, lower, upper)
                .map_err(|e| e.with_transaction(self.id)),
        }
    }
    pub(super) fn base_get(&mut self, target: Target, key: &[u8]) -> Result<Option<Vec<u8>>> {
        match target {
            Target::Table(table) => self.call(|inner| inner.get(table, key)),
            Target::Alias { serial, .. } => {
                let alias = self.aliases[&serial].handle.clone();
                self.call(|inner| inner.get_alias(&alias, key))
            }
        }
    }
    pub(super) fn base_page(
        &mut self,
        target: Target,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        match target {
            Target::Table(table) => {
                self.call(|inner| inner.scan_captured_page(table, lower, upper, reverse))
            }
            Target::Alias { serial, .. } => {
                let alias = self.aliases[&serial].handle.clone();
                self.call(|inner| inner.scan_alias_page(&alias, lower, upper, reverse))
            }
        }
    }
    pub(super) fn flush_changes(&self, inner: &mut dyn Session) -> Result<()> {
        for ((target, key), value) in &self.changes {
            match target {
                Target::Table(table) => match value {
                    Some(value) => inner.put(*table, key, value)?,
                    None => inner.delete(*table, key)?,
                },
                Target::Alias { serial, .. } => {
                    let alias = &self.aliases[serial].handle;
                    match value {
                        Some(value) => inner.put_alias(alias, key, value)?,
                        None => inner.delete_alias(alias, key)?,
                    }
                }
            }
        }
        Ok(())
    }
}
