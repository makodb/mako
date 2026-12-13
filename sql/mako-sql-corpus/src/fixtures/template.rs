//! Clone qualified fixture objects into an unpublished SQL namespace.
//! Only successfully imported, unpublished SQL namespaces become templates.
use mako_kv::{Backend, Bound, ErrorKind, Row, Session, SqlScope};
use sqltest::BackendError;

const TABLE: u64 = 1;
const MAX_TEMPLATE_BYTES: usize = 64 * 1024 * 1024;
const COPY_BATCH_BYTES: usize = 4 * 1024 * 1024;
const COPY_BATCH_KEYS: usize = 1024;

pub(super) struct Template {
    // Namespace-relative keys and opaque logical storage values.
    rows: Vec<Row>,
    pub bytes: usize,
}
fn fixture(error: impl std::fmt::Display) -> BackendError {
    BackendError::CreateDatabase(format!("Mako fixture clone: {error}"))
}
fn scope(namespace: [u8; 16]) -> Result<SqlScope, BackendError> {
    SqlScope::new(
        TABLE,
        mako_sql_storage::Database::new(namespace).scope_prefix(),
    )
    .map_err(fixture)
}
pub(super) fn end(prefix: &[u8]) -> Bound {
    let mut key = prefix.to_vec();
    while key.last() == Some(&u8::MAX) {
        key.pop();
    }
    match key.last_mut() {
        Some(last) => {
            *last += 1;
            Bound::Excluded(key)
        }
        None => Bound::Unbounded,
    }
}
fn cancelled(session: Box<dyn Session>, operation: BackendError) -> BackendError {
    match session.rollback() {
        Ok(()) => operation,
        Err(cleanup) => fixture(format!("{operation}; cleanup failed: {cleanup}")),
    }
}
impl Template {
    #[cfg(all(test, feature = "native"))]
    pub(super) fn same_objects(&self, other: &Self) -> bool {
        self.rows
            .iter()
            .map(|r| (&r.key, &r.value))
            .eq(other.rows.iter().map(|r| (&r.key, &r.value)))
    }

    pub fn objects(&self) -> usize {
        self.rows.len()
    }
    pub fn capture(backend: &dyn Backend, namespace: [u8; 16]) -> Result<Self, BackendError> {
        let scope = scope(namespace)?;
        let prefix = scope.prefix().to_vec();
        let mut session = backend.begin_sql_scoped(scope).map_err(fixture)?;
        let result = (|| {
            session.capture_read_view().map_err(fixture)?;
            let mut lower = Bound::Included(prefix.clone());
            let upper = end(&prefix);
            let mut rows = Vec::new();
            let mut bytes = 0usize;
            loop {
                let page = session
                    .scan(TABLE, lower.clone(), upper.clone(), false, 1024)
                    .map_err(fixture)?;
                if page.is_empty() {
                    break;
                }
                for mut row in page {
                    if !row.key.starts_with(&prefix) || row.key.len() == prefix.len() {
                        return Err(fixture("template key is outside its namespace"));
                    }
                    let ordered = match &lower {
                        Bound::Included(key) => row.key >= *key,
                        Bound::Excluded(key) => row.key > *key,
                        Bound::Unbounded => false,
                    };
                    if !ordered {
                        return Err(fixture("template scan did not advance"));
                    }
                    lower = Bound::Excluded(row.key.clone());
                    row.key = row.key.split_off(prefix.len());
                    bytes = bytes
                        .checked_add(row.key.len() + row.value.len())
                        .ok_or_else(|| fixture("template byte count overflow"))?;
                    if bytes > MAX_TEMPLATE_BYTES {
                        return Err(fixture("template exceeds 64 MiB"));
                    }
                    rows.push(row);
                }
            }
            if rows.is_empty() {
                return Err(fixture("template namespace is empty"));
            }
            Ok(Self { rows, bytes })
        })();
        match result {
            Ok(template) => {
                session.commit().map_err(fixture)?;
                Ok(template)
            }
            Err(operation) => Err(cancelled(session, operation)),
        }
    }
    // The caller allocates a new namespace and never exposes it before success.
    // Failed copies retain their partial objects for diagnosis and are not reused.
    pub fn copy_to(&self, backend: &dyn Backend, namespace: [u8; 16]) -> Result<(), BackendError> {
        let scope = scope(namespace)?;
        let prefix = scope.prefix().to_vec();
        let mut offset = 0;
        while offset < self.rows.len() {
            let mut session = backend.begin_sql_scoped(scope.clone()).map_err(fixture)?;
            let id = session.id();
            let result = (|| {
                session.capture_read_view()?;
                if offset == 0
                    && !session
                        .scan(
                            TABLE,
                            Bound::Included(prefix.clone()),
                            end(&prefix),
                            false,
                            1,
                        )?
                        .is_empty()
                {
                    return Err(mako_kv::Error::new(
                        ErrorKind::InvalidArgument,
                        "clone destination is not empty",
                    )
                    .with_transaction(id));
                }
                let mut bytes = 0;
                let start = offset;
                while offset < self.rows.len() && offset - start < COPY_BATCH_KEYS {
                    let row = &self.rows[offset];
                    let size = prefix.len() + row.key.len() + row.value.len();
                    if size > COPY_BATCH_BYTES {
                        return Err(mako_kv::Error::new(
                            ErrorKind::InvalidArgument,
                            "fixture object exceeds clone batch budget",
                        )
                        .with_transaction(id));
                    }
                    if offset > start && bytes + size > COPY_BATCH_BYTES {
                        break;
                    }
                    let mut key = prefix.clone();
                    key.extend_from_slice(&row.key);
                    session.put(TABLE, &key, &row.value)?;
                    bytes += size;
                    offset += 1;
                }
                Ok(())
            })();
            if let Err(operation) = result {
                let uncertain = matches!(
                    operation.kind(),
                    ErrorKind::UnknownCommit | ErrorKind::CommittedFailure
                );
                let error = fixture(operation.with_transaction(id));
                return Err(if uncertain {
                    error
                } else {
                    cancelled(session, error)
                });
            }
            // Commit consumes the original attempt. Never replay a failed batch.
            session.commit().map_err(fixture)?;
        }
        Ok(())
    }
}
