//! Shared SQL execution, result conversion, deadlines and cleanup for corpus providers.
use async_trait::async_trait;
use mako_kv::ErrorKind;
use mako_sql::{Connection, Numeric, Value};
use serde_json::json;
use sqltest::backends::{BackendError, DatabaseFileHandle, DatabaseInstance, QueryResult};
use std::{
    io::Write,
    time::{Duration, Instant},
};

pub(crate) fn open_error(error: mako_sql::OpenError) -> BackendError {
    let message = match error.storage {
        Some(storage) => format!("{}; {storage}", error.sql),
        None => error.sql.to_string(),
    };
    BackendError::CreateDatabase(message)
}
pub(crate) struct Instance {
    pub(crate) connection: Connection,
    pub(crate) log: Box<dyn Write + Send + Sync>,
    pub(crate) timeout: Duration,
}

impl Instance {
    fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, mako_sql::LimboError> {
        // Match the upstream Rust runner's statement boundaries. Indentation
        // between statements would otherwise appear in the JSON plan's SQL.
        // Let Turso parse the body, including comments and trigger blocks.
        let mut remaining = sql.trim_ascii_start();
        let mut rows = Vec::new();
        while let Some((mut statement, consumed)) = self.connection.consume_stmt(remaining)? {
            assert!(consumed > 0 && consumed <= remaining.len());
            while let Some(row) = statement.run_one_step_blocking(|| Ok(()), || Ok(()))? {
                rows.push(row.get_values().map(value).collect::<Result<_, _>>()?);
            }
            remaining = remaining[consumed..].trim_ascii_start();
        }
        Ok(rows)
    }
}
pub(crate) fn value(value: &Value) -> Result<String, mako_sql::LimboError> {
    Ok(match value {
        Value::Null => String::new(),
        Value::Numeric(Numeric::Integer(n)) => n.to_string(),
        Value::Numeric(Numeric::Float(n)) => sqltest::format_real::format_real(f64::from(*n)),
        Value::Text(text) => text.as_str()?.to_owned(),
        Value::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Value::ZeroBlob(length) => {
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(*length as usize)
                .map_err(|_| mako_sql::LimboError::OutOfMemory)?;
            bytes.resize(*length as usize, 0);
            String::from_utf8(bytes).expect("zero bytes are valid UTF-8")
        }
    })
}
pub(crate) fn framework_error(
    storage: Option<mako_kv::Error>,
    elapsed: Duration,
    timeout: Duration,
) -> Option<BackendError> {
    // Resolution needs the original identity even when the query deadline has
    // elapsed. A timeout must not replace an uncertain or failed completion.
    if let Some(error) = storage.filter(|e| {
        matches!(
            e.kind(),
            ErrorKind::UnknownCommit
                | ErrorKind::IOError
                | ErrorKind::Corruption
                | ErrorKind::Incomplete
                | ErrorKind::CommittedFailure
        )
    }) {
        return Some(BackendError::Execute(error.to_string()));
    }
    (elapsed >= timeout).then_some(BackendError::Timeout(timeout))
}
#[async_trait]
impl DatabaseInstance for Instance {
    async fn execute(&mut self, sql: &str) -> Result<QueryResult, BackendError> {
        writeln!(self.log, "{}", json!({"sql":sql}))
            .map_err(|e| BackendError::Execute(e.to_string()))?;
        let started = Instant::now();
        let timeout = self.timeout;
        self.connection
            .set_progress_handler(10000, Some(Box::new(move || started.elapsed() >= timeout)));
        let result = self.query(sql);
        self.connection.set_progress_handler(0, None);
        if let Some(error) = framework_error(
            self.connection.last_storage_error(),
            started.elapsed(),
            timeout,
        ) {
            writeln!(self.log, "{}", json!({"framework_error":error.to_string()})).map_err(
                |log| BackendError::Execute(format!("{error}; recording error failed: {log}")),
            )?;
            return Err(error);
        }
        let result = match result {
            Ok(rows) => QueryResult::success(rows),
            Err(error) => QueryResult::error(error.to_string()),
        };
        writeln!(
            self.log,
            "{}",
            json!({"rows":result.rows.len(),"error":result.error})
        )
        .map_err(|e| BackendError::Execute(e.to_string()))?;
        Ok(result)
    }
    async fn close(self: Box<Self>) -> Result<DatabaseFileHandle, BackendError> {
        if let Some(error) = self
            .connection
            .last_storage_error()
            .filter(|e| e.kind() == ErrorKind::UnknownCommit)
        {
            return Err(BackendError::Close(error.to_string()));
        }
        if !self.connection.get_auto_commit() {
            self.connection.execute("ROLLBACK").map_err(|error| {
                let message = match self.connection.last_storage_error() {
                    Some(storage) => format!("{error}; {storage}"),
                    None => error.to_string(),
                };
                BackendError::Close(message)
            })?;
        }
        // The runner receives no fictitious SQLite file. Native data and input
        // histories remain in the explicitly selected artifact directory.
        Ok(DatabaseFileHandle::none())
    }
}

#[cfg(test)]
mod zero_blob_output {
    use super::*;

    #[test]
    fn lazy_blob_text_matches_materialized_blob() {
        for length in [0, 1, 16, 257, 8192] {
            let bytes = vec![0; length as usize];
            let materialized = Value::from_slice(&bytes).unwrap();
            assert_eq!(
                value(&Value::ZeroBlob(length)).unwrap(),
                value(&materialized).unwrap()
            );
        }
    }
}
