use super::*;
use catalog_alias::{capacity, Operation};

impl Attempt<'_> {
    pub(super) fn check_table_binding(&self, table: u64, logical: u16) -> api::Result<()> {
        if logical == 0 || logical >= 0x8000 {
            return Err(api::Error::invalid("invalid journal table ID"));
        }
        if self.tables.get(&table).is_some_and(|old| *old != logical)
            || self
                .tables
                .iter()
                .any(|(id, old)| *id != table && *old == logical)
        {
            return Err(api::Error::invalid("conflicting logical table binding"));
        }
        Ok(())
    }
    pub(super) fn catalog(&mut self, operation: Operation) -> api::Result<Response> {
        match operation {
            Operation::Bind(view) => Ok(Response::CatalogAlias(
                self.active()?.bind_catalog_view(view).map_err(error)?,
            )),
            Operation::Stage(alias, attempt) => Ok(Response::CatalogAdmission(
                self.active()?
                    .stage_catalog_writer(&alias, attempt)
                    .map_err(error)?,
            )),
            Operation::Confirm(alias, attempt) => {
                self.active()?
                    .confirm_catalog_writer(&alias, attempt)
                    .map_err(error)?;
                Ok(Response::Unit)
            }
            Operation::Cancel(alias, attempt) => {
                self.active()?
                    .cancel_catalog_writer(&alias, attempt)
                    .map_err(error)?;
                Ok(Response::Unit)
            }
            Operation::Get(alias, key) => {
                let row = self.active()?.catalog_get(&alias, &key).map_err(error)?;
                if row
                    .value
                    .as_ref()
                    .is_some_and(|value| value.len() > sto_core::limits::MAX_VALUE)
                {
                    return Err(capacity("catalog value limit"));
                }
                self.dependency = self.dependency.max(row.commit_time.timestamp());
                Ok(Response::Value(api::VersionedValue {
                    value: row.value,
                    commit_time: row.commit_time,
                }))
            }
            Operation::Mutate(alias, logical, mutation, key, value) => {
                self.check_table_binding(alias.table(), logical)?;
                if !alias.is_writable() {
                    return Err(api::Error::invalid("catalog alias is read-only"));
                }
                let tx = self.active()?;
                let old = tx.catalog_get(&alias, &key).map_err(error)?;
                let changed = match mutation {
                    api::Mutation::Insert if old.value.is_some() => false,
                    api::Mutation::Remove if old.value.is_none() => false,
                    api::Mutation::Remove => {
                        tx.catalog_delete(&alias, &key).map_err(error)?;
                        true
                    }
                    _ => {
                        tx.catalog_put(&alias, &key, &value).map_err(error)?;
                        true
                    }
                };
                self.dependency = self.dependency.max(old.commit_time.timestamp());
                if changed {
                    self.tables.insert(alias.table(), logical);
                }
                Ok(Response::Bool(changed))
            }
            Operation::Scan(alias, lower, upper, reverse, limit) => {
                let lower = lower.as_ref().map(Vec::as_slice);
                let upper = upper.as_ref().map(Vec::as_slice);
                let tx = self.active()?;
                let rows = tx
                    .catalog_scan(&alias, lower, upper, reverse, limit)
                    .map_err(error)?;
                let dependency = tx
                    .catalog_range_dependency(&alias, lower, upper)
                    .map_err(error)?;
                let mut bytes = 0usize;
                let mut result = Vec::with_capacity(rows.len());
                for row in rows {
                    let value = row
                        .value
                        .ok_or_else(|| api::Error::invalid("catalog scan returned a tombstone"))?;
                    bytes = bytes
                        .saturating_add(row.key.len())
                        .saturating_add(value.len())
                        .saturating_add(16);
                    if value.len() > sto_core::limits::MAX_VALUE
                        || bytes > sto_core::limits::MAX_MESSAGE_BYTES
                    {
                        return Err(capacity("catalog scan byte limit"));
                    }
                    result.push(api::VersionedRow {
                        key: row.key,
                        value,
                        commit_time: row.commit_time,
                    });
                }
                self.dependency = self.dependency.max(dependency);
                Ok(Response::Scan(api::VersionedScan {
                    rows: result,
                    read_dependency: dependency,
                }))
            }
        }
    }
}
