//! Preserve view catalog rows in an unpublished fixture namespace.
use mako_kv::{
    staged::{Limits, Savepoint, StagedSession},
    Backend, Bound, Error, ErrorKind, SqlScope,
};
use mako_sql_storage::{Database, Id, Read, Rows, Write};
use sqltest::BackendError;
use turso_core::{
    types::{ImmutableRecord, Text},
    Value,
};

pub(super) struct ViewRow {
    pub name: String,
    pub table: String,
    pub sql: Vec<u8>,
}

fn fixture(error: impl std::fmt::Display) -> BackendError {
    BackendError::CreateDatabase(format!("SQLite fixture catalog: {error}"))
}

// The caller has not published this namespace and opens a fresh SQL connection
// afterward. Do not execute or normalize legacy view definitions while importing.
pub(super) fn append_views(
    backend: &dyn Backend,
    namespace: [u8; 16],
    page_size: u32,
    views: &[ViewRow],
) -> Result<(), BackendError> {
    if views.is_empty() {
        return Ok(());
    }
    let records = views
        .iter()
        .map(|view| {
            let values = [
                Value::from_text("view"),
                Value::from_text(view.name.clone()),
                Value::from_text(view.table.clone()),
                Value::from_i64(0),
                Value::Text(Text::from_bytes(view.sql.clone())),
            ];
            ImmutableRecord::from_values(values.iter(), values.len()).map_err(fixture)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let database = Database::new(namespace);
    let scope = SqlScope::new(1, database.scope_prefix()).map_err(fixture)?;
    let mut writer = Writer {
        session: StagedSession::begin_sql_scoped(backend, scope, Limits::default())
            .map_err(fixture)?,
        next_object: 0,
    };
    let id = writer.session.id();
    let operation = (|| {
        // A view-only fixture has no table DDL to choose its initial format.
        database.materialize_page_size(&mut writer, page_size)?;
        let tree = database.catalog();
        let mut rowid = tree
            .last(&mut writer)?
            .map(|row| mako_sql_storage::decode_rowid(&row.key))
            .transpose()?
            .unwrap_or(0);
        for record in records {
            rowid = rowid
                .checked_add(1)
                .ok_or(mako_sql_storage::Error::Limit("fixture catalog rowid"))?;
            let key = mako_sql_storage::rowid_key(rowid);
            let inserted =
                tree.put(&mut writer, &key, record.get_payload(), |a, b| Ok(a.cmp(b)))?;
            if !inserted {
                return Err(mako_sql_storage::Error::Corrupt(
                    "fixture catalog rowid reused",
                ));
            }
        }
        let cookie = database.read_cookie(&mut writer, 1)?;
        database.write_cookie(&mut writer, 1, (cookie as i32).wrapping_add(1).into())
    })();
    if let Err(operation) = operation {
        let message = format!("{operation}; transaction {id:?}");
        if uncertain(&operation) {
            return Err(fixture(message));
        }
        return Err(match writer.session.rollback() {
            Ok(()) => fixture(message),
            Err(cleanup) => fixture(format!("{message}; cleanup failed: {cleanup}")),
        });
    }
    // Commit consumes this attempt. Never repeat an uncertain catalog import.
    writer.session.commit().map_err(fixture)
}

fn uncertain(error: &mako_sql_storage::Error<Error>) -> bool {
    match error {
        mako_sql_storage::Error::Backend(error) => matches!(
            error.kind(),
            ErrorKind::UnknownCommit | ErrorKind::CommittedFailure
        ),
        mako_sql_storage::Error::Cleanup { operation, cleanup } => {
            uncertain(operation) || uncertain(cleanup)
        }
        _ => false,
    }
}

struct Writer {
    session: StagedSession,
    next_object: u64,
}
impl Read for Writer {
    type Error = Error;
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        self.session.get(1, key)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Rows, Error> {
        let lower = after.map_or_else(
            || Bound::Included(prefix.to_vec()),
            |key| Bound::Excluded(key.to_vec()),
        );
        self.session
            .scan(1, lower, super::template::end(prefix), false, limit)
            .map(|rows| rows.into_iter().map(|row| (row.key, row.value)).collect())
    }
}
impl Write for Writer {
    type Mark = Savepoint;
    fn put(&mut self, key: &[u8], value: &[u8]) -> Result<(), Error> {
        self.session.put(1, key, value)
    }
    fn delete(&mut self, key: &[u8]) -> Result<(), Error> {
        self.session.delete(1, key)
    }
    fn allocate_id(&mut self) -> Result<Id, Error> {
        let tx = self.session.id();
        self.next_object = self.next_object.checked_add(1).ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidArgument,
                "fixture object identities exhausted",
            )
            .with_transaction(tx)
        })?;
        let mut id = [0; 32];
        id[..4].copy_from_slice(&tx.coordinator.to_be_bytes());
        id[4..8].copy_from_slice(&tx.worker.to_be_bytes());
        id[8..16].copy_from_slice(&tx.incarnation.to_be_bytes());
        id[16..24].copy_from_slice(&tx.attempt.to_be_bytes());
        id[24..].copy_from_slice(&self.next_object.to_be_bytes());
        Ok(id)
    }
    fn savepoint(&mut self) -> Result<Savepoint, Error> {
        self.session.savepoint()
    }
    fn rollback_to(&mut self, mark: Savepoint) -> Result<(), Error> {
        self.session.rollback_to(mark)
    }
    fn release(&mut self, mark: Savepoint) -> Result<(), Error> {
        self.session.release(mark)
    }
}
