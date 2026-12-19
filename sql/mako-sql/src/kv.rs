//! Borrowed SQL-format access to one owned shared-KV transaction or reader.
use mako_kv::staged::{RetainedSession, Savepoint, StagedSession};
use mako_kv::{AliasCapture, Bound, CatalogAlias, Error, ErrorKind, SqlScope};
use mako_sql_storage::{Id, Read, Rows, Write};

#[derive(Debug)]
pub(crate) enum Failure {
    Kv(Error),
    Sql(turso_core::LimboError),
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Kv(e) => e.fmt(f),
            Self::Sql(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for Failure {}

pub(crate) struct Writer {
    pub session: StagedSession,
    pub images: crate::session::snapshot::Images,
    pub table: u64,
    pub maximum_pages: u32,
    alias: Option<CatalogAlias>,
    next_object: u64,
    modified: std::collections::BTreeSet<Option<u64>>,
}
pub(crate) struct Reader {
    pub session: RetainedSession,
    pub alias: CatalogAlias,
    pub images: crate::session::snapshot::Images,
}
impl Writer {
    pub fn new(session: StagedSession, table: u64) -> Self {
        Self {
            session,
            images: Default::default(),
            table,
            maximum_pages: mako_sql_storage::MAX_PAGE_COUNT,
            alias: None,
            next_object: 0,
            modified: std::collections::BTreeSet::new(),
        }
    }
    pub fn capture(mut session: StagedSession, scope: SqlScope) -> mako_kv::Result<Self> {
        let id = session.id();
        let captured = session
            .capture_catalog_alias(scope)
            .and_then(|capture| match capture {
                AliasCapture::Ready(alias) => Ok(alias),
                AliasCapture::Blocked => {
                    Err(Error::new(ErrorKind::Busy, "SQL catalog alias is blocked")
                        .with_transaction(id))
                }
                AliasCapture::Capacity => Err(Error::new(
                    ErrorKind::TryAgain,
                    "SQL catalog alias is unavailable",
                )
                .with_transaction(id)),
            });
        match captured {
            Ok(alias) => Ok(Self::with_alias(session, alias)),
            Err(operation) => match session.rollback() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(Error::new(
                    cleanup.kind(),
                    format!("SQL alias capture failed: {operation}; cleanup failed: {cleanup}"),
                )
                .with_transaction(id)),
            },
        }
    }
    pub fn with_alias(session: StagedSession, alias: CatalogAlias) -> Self {
        let mut writer = Self::new(session, alias.scope().table());
        writer.alias = Some(alias);
        writer
    }
    pub fn alias(&self) -> &CatalogAlias {
        self.alias
            .as_ref()
            .expect("SQL execution owns a catalog alias")
    }
    /// Select an existing alias while retaining this transaction's allocator,
    /// undo state and completion identity. The provider validates the exact
    /// handle again on each data or admission operation.
    pub fn select_alias(&mut self, alias: CatalogAlias) -> mako_kv::Result<()> {
        if alias.transaction_id() != self.session.id() {
            return Err(Error::new(
                ErrorKind::InvalidArgument,
                "SQL alias belongs to another attempt",
            )
            .with_transaction(self.session.id()));
        }
        self.table = alias.scope().table();
        self.alias = Some(alias);
        Ok(())
    }
    pub fn admit_write(&mut self, mode: mako_kv::WriteMode) -> mako_kv::Result<()> {
        self.session.admit_alias_write(&self.alias().clone(), mode)
    }
    pub fn exclude_readers(&mut self) -> mako_kv::Result<mako_kv::ReaderExclusion> {
        self.session.exclude_alias_readers(&self.alias().clone())
    }
    pub fn exclude_connections(&mut self) -> mako_kv::Result<mako_kv::ReaderExclusion> {
        self.session
            .exclude_alias_connections(&self.alias().clone())
    }
    pub fn export_connection(
        &mut self,
    ) -> mako_kv::Result<std::sync::Arc<dyn mako_kv::ConnectionLease>> {
        self.session.export_alias_connection(&self.alias().clone())
    }
    pub fn bind_connection(
        &mut self,
        source: std::sync::Arc<dyn mako_kv::ConnectionLease>,
    ) -> mako_kv::Result<()> {
        self.session
            .bind_alias_connection(&self.alias().clone(), source)
    }
    pub fn is_modified(&self, alias: Option<&CatalogAlias>) -> bool {
        alias.is_none_or(|alias| alias.transaction_id() == self.session.id())
            && self.modified.contains(&alias.map(CatalogAlias::serial))
    }
}
impl Read for Writer {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        match &self.alias {
            Some(alias) => self.session.get_alias(alias, key),
            None => self.session.get(self.table, key),
        }
        .map_err(Failure::Kv)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Rows, Failure> {
        let lower = after.map_or_else(
            || Bound::Included(prefix.to_vec()),
            |key| Bound::Excluded(key.to_vec()),
        );
        let rows = match &self.alias {
            Some(alias) => self
                .session
                .scan_alias(alias, lower, upper(prefix), false, limit),
            None => self
                .session
                .scan(self.table, lower, upper(prefix), false, limit),
        }
        .map_err(Failure::Kv)?;
        Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
    }
    fn scan_prefix_batch(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        through: Option<&[u8]>,
    ) -> Result<Rows, Failure> {
        let Some(alias) = &self.alias else {
            let mut rows = self.scan_prefix_after(prefix, after, 16)?;
            if let Some(end) = through {
                rows.truncate(rows.partition_point(|(key, _)| key.as_slice() <= end));
            }
            return Ok(rows);
        };
        let lower = after.map_or_else(
            || Bound::Included(prefix.to_vec()),
            |key| Bound::Excluded(key.to_vec()),
        );
        // Consume a complete native page for small values. The byte cap
        // also permits old trees with unchunked record values.
        let limits = mako_kv::staged::PageLimits {
            rows: 64,
            bytes: 4 * 1024 * 1024,
        };
        let end = through.map_or_else(|| upper(prefix), |key| Bound::Included(key.to_vec()));
        let rows = self
            .session
            .scan_alias_batch(alias, lower, end, false, limits)
            .map_err(Failure::Kv)?;
        Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
    }
}
impl Read for Reader {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        self.session
            .get_alias(&self.alias, key)
            .map_err(Failure::Kv)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Rows, Failure> {
        let rows = self
            .session
            .scan_alias(
                &self.alias,
                after.map_or_else(
                    || Bound::Included(prefix.to_vec()),
                    |key| Bound::Excluded(key.to_vec()),
                ),
                upper(prefix),
                false,
                limit,
            )
            .map_err(Failure::Kv)?;
        Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
    }
}
impl Write for Writer {
    type Mark = Savepoint;
    fn maximum_pages(&self) -> u32 {
        self.maximum_pages
    }
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result<(), Failure> {
        match &self.alias {
            Some(alias) => self.session.put_alias(alias, key, value),
            None => self.session.put(self.table, key, value),
        }
        .map_err(Failure::Kv)?;
        self.modified
            .insert(self.alias.as_ref().map(CatalogAlias::serial));
        Ok(())
    }
    fn delete(&mut self, key: &[u8]) -> Result<(), Failure> {
        match &self.alias {
            Some(alias) => self.session.delete_alias(alias, key),
            None => self.session.delete(self.table, key),
        }
        .map_err(Failure::Kv)?;
        self.modified
            .insert(self.alias.as_ref().map(CatalogAlias::serial));
        Ok(())
    }
    fn allocate_id(&mut self) -> Result<Id, Failure> {
        self.next_object = self.next_object.checked_add(1).ok_or_else(|| {
            Failure::Kv(Error::new(
                ErrorKind::InvalidArgument,
                "SQL object identities exhausted",
            ))
        })?;
        let tx = self.session.id();
        let mut id = [0; 32];
        id[..4].copy_from_slice(&tx.coordinator.to_be_bytes());
        id[4..8].copy_from_slice(&tx.worker.to_be_bytes());
        id[8..16].copy_from_slice(&tx.incarnation.to_be_bytes());
        id[16..24].copy_from_slice(&tx.attempt.to_be_bytes());
        id[24..].copy_from_slice(&self.next_object.to_be_bytes());
        Ok(id)
    }
    fn savepoint(&mut self) -> Result<Savepoint, Failure> {
        self.session.savepoint().map_err(Failure::Kv)
    }
    fn rollback_to(&mut self, mark: Savepoint) -> Result<(), Failure> {
        self.session.rollback_to(mark).map_err(Failure::Kv)
    }
    fn release(&mut self, mark: Savepoint) -> Result<(), Failure> {
        self.session.release(mark).map_err(Failure::Kv)
    }
}
fn upper(prefix: &[u8]) -> Bound {
    let mut end = prefix.to_vec();
    while let Some(last) = end.pop() {
        if last < 255 {
            end.push(last + 1);
            return Bound::Excluded(end);
        }
    }
    Bound::Unbounded
}

pub(crate) fn sql_error(error: mako_sql_storage::Error<Failure>) -> turso_core::LimboError {
    use mako_sql_storage::Error as E;
    use turso_core::LimboError as L;
    match error {
        E::Backend(Failure::Sql(e)) => e,
        E::Backend(Failure::Kv(e)) => kv_error(e),
        E::Corrupt(message) => L::Corrupt(message.into()),
        E::Invalid(message) => L::InvalidArgument(message.into()),
        E::Limit(_) => L::TooBig,
        E::Full => L::DatabaseFull,
        E::OutOfMemory => L::OutOfMemory,
        E::MissingTree => L::Corrupt("logical SQL tree missing in retained view".into()),
        E::Cleanup { operation, cleanup } => L::LogicalCleanupFailure {
            operation: Box::new(sql_error(*operation)),
            cleanup: Box::new(sql_error(*cleanup)),
        },
    }
}
pub(crate) fn kv_error(error: Error) -> turso_core::LimboError {
    use turso_core::LimboError as L;
    match error.kind() {
        ErrorKind::Busy | ErrorKind::TryAgain => L::Busy,
        ErrorKind::InvalidArgument => L::InvalidArgument(error.to_string()),
        ErrorKind::Corruption => L::Corrupt(error.to_string()),
        _ => L::IoBackendUnavailable(error.to_string()),
    }
}
