use super::*;

impl Session {
    pub(super) fn checkpoint_catalog(&self, mode: turso_core::CheckpointMode) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        let catalog = state.catalog(self.catalog_id);
        if catalog.alias.is_some() || catalog.sql_write {
            return Err(LimboError::TableLocked);
        }
        if matches!(
            mode,
            turso_core::CheckpointMode::Passive {
                upper_bound_inclusive: Some(_)
            } | turso_core::CheckpointMode::Truncate {
                upper_bound_inclusive: Some(_)
            }
        ) {
            return Err(LimboError::InvalidArgument(
                "logical storage has no SQLite WAL frame boundary".into(),
            ));
        }
        let scope = SqlScope::new(self.database.table, self.database.catalog.scope_prefix())
            .map_err(kv_error)?;
        // Keep this connection's catalog ownership stable during maintenance.
        // The backend checkpoints shards without starting a SQL transaction.
        // Its recovery positions are not SQLite WAL frame counts.
        self.database
            .backend
            .checkpoint_sql(scope)
            .map(|_| ())
            .map_err(|error| {
                state.error(&error);
                kv_error(error)
            })
    }
}
