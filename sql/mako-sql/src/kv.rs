//! Borrowed SQL-format access to one owned shared-KV transaction or reader.
use mako_kv::staged::{RetainedSession, Savepoint, StagedSession};
use mako_kv::{Bound, Error, ErrorKind};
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
    pub table: u64,
    next_object: u64,
    modified: bool,
}
pub(crate) struct Reader {
    pub session: RetainedSession,
    pub table: u64,
}
impl Writer {
    pub fn new(session: StagedSession, table: u64) -> Self {
        Self {
            session,
            table,
            next_object: 0,
            modified: false,
        }
    }
    pub fn is_modified(&self) -> bool {
        self.modified
    }
}
impl Read for Writer {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        self.session.get(self.table, key).map_err(Failure::Kv)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Rows, Failure> {
        let rows = self
            .session
            .scan(
                self.table,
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
impl Read for Reader {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        self.session.get(self.table, key).map_err(Failure::Kv)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Rows, Failure> {
        let rows = self
            .session
            .scan(
                self.table,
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
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result<(), Failure> {
        self.session
            .put(self.table, key, value)
            .map_err(Failure::Kv)?;
        self.modified = true;
        Ok(())
    }
    fn delete(&mut self, key: &[u8]) -> Result<(), Failure> {
        self.session.delete(self.table, key).map_err(Failure::Kv)?;
        self.modified = true;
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
