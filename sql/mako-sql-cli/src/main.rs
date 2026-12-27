//! Embedded SQL application. The library owns SQL storage and transactions.
#![forbid(unsafe_code)]
mod args;
use args::{Args, Mode};
use mako_kv::{runtime::RuntimeBackend, Backend, ErrorKind, Outcome, TransactionId};
use mako_sql::{Connection, Database, LimboError, Numeric, Value};
use serde_json::json;
use std::{
    io::{self, BufRead, Read, Write},
    sync::Arc,
    time::Duration,
};
use turso_parser::complete::CompletionScanner;

const MAX_SQL_BYTES: usize = 32 * 1024 * 1024;

fn main() {
    srpc::logging::Log::set_level(srpc::logging::Log::WARN);
    let result = run();
    if let Err(error) = result {
        let _ = writeln!(io::stderr().lock(), "{}", error.json());
        std::process::exit(error.exit_code());
    }
}
fn run() -> Result<(), Failure> {
    let Some(args) = Args::parse().map_err(Failure::usage)? else {
        return Ok(());
    };
    let mut config: mako_runtime::node::Config = mako_runtime::configuration::read(args.config)
        .map_err(|e| Failure::usage(e.to_string()))?;
    if matches!(&args.mode, Mode::Resolve(_)) {
        // A missing authority is not an empty journal in which the old attempt
        // can be declared aborted. Resolution must only reopen durable state.
        if let Some(persistence) = &mut config.persistence {
            persistence.create = false;
        }
        if let Some(replication) = &mut config.replication {
            replication.create = false;
        }
    }
    // Validate the resolved schema before opening files or listeners.
    let backend = Arc::new(
        RuntimeBackend::open_config_checked(config, |config| {
            if let Mode::Sql { table, .. } = &args.mode {
                if !config.tables.iter().any(|spec| {
                    spec.id == *table && spec.access == mako_runtime::migration::TableAccess::Sql
                }) {
                    return Err(mako_kv::Error::invalid(
                        "--table must select a configured SQL-owned table",
                    ));
                }
            }
            Ok(())
        })
        .map_err(Failure::storage)?,
    );
    backend
        .wait_ready(Duration::from_secs(30))
        .map_err(Failure::storage)?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    match args.mode {
        Mode::Resolve(id) => {
            let outcome = backend.resolve(id).map_err(Failure::storage)?;
            emit(
                &mut output,
                json!({"type":"outcome", "transaction":identity(id), "outcome":match outcome { Outcome::Commit=>"commit", Outcome::Abort=>"abort" }}),
            )
        }
        Mode::Sql {
            table,
            namespace,
            initialize,
            journal_policy,
            execute,
        } => {
            let db = Database::new(backend, table, namespace);
            if initialize {
                match journal_policy {
                    Some(policy) => db.initialize_with_policy(policy),
                    None => db.initialize(),
                }
                .map_err(Failure::open)?;
            }
            let conn = db.connect().map_err(Failure::open)?;
            emit(&mut output, json!({"type":"ready"}))?;
            let mut result = if let Some(sql) = execute {
                execute_sql(&conn, &sql, &mut output)
            } else {
                input(&conn, io::stdin().lock(), &mut output)
            };
            if let Err(error) = &mut result {
                // A statement's Drop can discover a failed rollback after the
                // original SQL/output error was constructed. Keep both errors.
                error.observe_cleanup(conn.last_storage_error());
            }
            // Closing an explicit transaction confirms its abort when possible.
            // Preserve an uncertain original outcome without issuing more SQL.
            if !conn.get_auto_commit()
                && !result
                    .as_ref()
                    .err()
                    .is_some_and(Failure::terminal_uncertainty)
            {
                if let Err(error) = conn.execute("ROLLBACK") {
                    let cleanup = Failure::sql(error, &conn);
                    return Err(match result {
                        Ok(()) => cleanup,
                        Err(mut primary) => {
                            primary.cleanup = Some(Box::new(cleanup));
                            primary
                        }
                    });
                }
            }
            result
        }
    }
}
fn input(
    conn: &Connection,
    mut input: impl BufRead,
    output: &mut impl Write,
) -> Result<(), Failure> {
    let mut sql = String::new();
    let mut scanner = CompletionScanner::default();
    loop {
        let mut line = String::new();
        let count = input
            .by_ref()
            .take((MAX_SQL_BYTES - sql.len() + 1) as u64)
            .read_line(&mut line)
            .map_err(Failure::io)?;
        if count == 0 {
            if !sql.trim().is_empty() {
                execute_sql(conn, &sql, output)?;
            }
            return Ok(());
        }
        if sql.len() + count > MAX_SQL_BYTES {
            return Err(Failure::usage("SQL input exceeds 32 MiB"));
        }
        if sql.trim().is_empty() {
            if line.trim() == ".quit" {
                return Ok(());
            }
            #[cfg(feature = "test-hooks")]
            if line.trim() == ".test_drop_commit_reply" {
                mako_kv::runtime::drop_next_commit_reply();
                emit(output, json!({"type":"test_hook_armed"}))?;
                continue;
            }
        }
        scanner.feed(line.as_bytes());
        sql.push_str(&line);
        if scanner.is_complete() {
            execute_sql(conn, &sql, output)?;
            sql.clear();
            scanner = CompletionScanner::default();
        }
    }
}
fn execute_sql(conn: &Connection, sql: &str, output: &mut impl Write) -> Result<(), Failure> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(Failure::usage("SQL input exceeds 32 MiB"));
    }
    let mut remaining = sql;
    while let Some((mut stmt, consumed)) = conn
        .consume_stmt(remaining)
        .map_err(|e| Failure::sql(e, conn))?
    {
        assert!(consumed > 0 && consumed <= remaining.len());
        let mut rows = 0u64;
        while let Some(row) = stmt
            .run_one_step_blocking(|| Ok(()), || Ok(()))
            .map_err(|e| Failure::sql(e, conn))?
        {
            let values = row
                .get_values()
                .map(value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| Failure::sql(error, conn))?;
            // Metadata can change during the first step's schema reprepare.
            let columns = (0..stmt.num_columns())
                .map(|i| stmt.get_column_name(i).into_owned())
                .collect::<Vec<_>>();
            let mut output_row = json!({"type":"row","columns":columns});
            output_row["values"] = serde_json::Value::Array(values);
            emit(output, output_row)?;
            rows += 1;
        }
        emit(
            output,
            json!({"type":"done","rows":rows,"autocommit":conn.get_auto_commit()}),
        )?;
        remaining = &remaining[consumed..];
    }
    Ok(())
}
fn value(value: &Value) -> Result<serde_json::Value, LimboError> {
    Ok(match value {
        Value::Null => serde_json::Value::Null,
        Value::Numeric(Numeric::Integer(n)) => json!(n),
        Value::Numeric(Numeric::Float(n)) => {
            let n = f64::from(*n);
            if n.is_finite() {
                json!(n)
            } else {
                json!({"real":if n.is_sign_negative() { "-Infinity" } else { "+Infinity" }})
            }
        }
        Value::Text(text) => match text.as_str() {
            Ok(text) => json!(text),
            Err(_) => encoded_bytes("text_hex", hex(text.as_bytes())?),
        },
        Value::Blob(bytes) => encoded_bytes("blob", hex(bytes)?),
        Value::ZeroBlob(length) => {
            let size = (*length as usize)
                .checked_mul(2)
                .ok_or(LimboError::OutOfMemory)?;
            let mut encoded = String::new();
            encoded
                .try_reserve_exact(size)
                .map_err(|_| LimboError::OutOfMemory)?;
            encoded.extend(std::iter::repeat_n('0', size));
            encoded_bytes("blob", encoded)
        }
    })
}
fn encoded_bytes(kind: &str, bytes: String) -> serde_json::Value {
    // json! serializes a borrowed String and would allocate the payload again.
    let mut fields = serde_json::Map::new();
    fields.insert(kind.to_owned(), serde_json::Value::String(bytes));
    serde_json::Value::Object(fields)
}
fn hex(bytes: &[u8]) -> Result<String, LimboError> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let size = bytes.len().checked_mul(2).ok_or(LimboError::OutOfMemory)?;
    let mut encoded = String::new();
    encoded
        .try_reserve_exact(size)
        .map_err(|_| LimboError::OutOfMemory)?;
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 15) as usize] as char);
    }
    Ok(encoded)
}

fn emit(output: &mut impl Write, value: serde_json::Value) -> Result<(), Failure> {
    writeln!(output, "{value}").map_err(Failure::io)?;
    output.flush().map_err(Failure::io)
}
fn identity(id: TransactionId) -> String {
    format!(
        "{}:{}:{}:{}",
        id.coordinator, id.worker, id.incarnation, id.attempt
    )
}

struct Failure {
    message: String,
    code: i32,
    sqlite_code: Option<i32>,
    storage: Option<mako_kv::Error>,
    cleanup: Option<Box<Failure>>,
}
impl Failure {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 2,
            sqlite_code: None,
            storage: None,
            cleanup: None,
        }
    }
    fn io(error: io::Error) -> Self {
        Self {
            code: 1,
            ..Self::usage(error.to_string())
        }
    }
    fn storage(error: mako_kv::Error) -> Self {
        Self {
            code: 4,
            storage: Some(error.clone()),
            ..Self::usage(error.to_string())
        }
    }
    fn open(error: mako_sql::OpenError) -> Self {
        Self {
            code: 4,
            sqlite_code: Some(error.sql.sqlite_extended_result_code()),
            storage: error.storage,
            ..Self::usage(error.sql.to_string())
        }
    }
    fn sql(error: LimboError, conn: &Connection) -> Self {
        Self {
            code: 4,
            sqlite_code: Some(error.sqlite_extended_result_code()),
            storage: conn.last_storage_error(),
            ..Self::usage(error.to_string())
        }
    }
    fn terminal_uncertainty(&self) -> bool {
        self.storage.as_ref().is_some_and(|e| {
            matches!(
                e.kind(),
                ErrorKind::UnknownCommit | ErrorKind::CommittedFailure
            )
        }) || self
            .cleanup
            .as_ref()
            .is_some_and(|e| e.terminal_uncertainty())
    }
    fn observe_cleanup(&mut self, storage: Option<mako_kv::Error>) {
        if self.terminal_uncertainty() {
            return;
        }
        if let Some(storage) = storage {
            let cleanup = Self::storage(storage);
            if cleanup.terminal_uncertainty() {
                self.cleanup = Some(Box::new(cleanup));
            }
        }
    }
    fn exit_code(&self) -> i32 {
        if let Some(cleanup) = &self.cleanup {
            if cleanup.terminal_uncertainty() {
                return cleanup.exit_code();
            }
        }
        match self.storage.as_ref().map(|e| e.kind()) {
            Some(ErrorKind::UnknownCommit) => 5,
            Some(ErrorKind::CommittedFailure) => 6,
            Some(ErrorKind::InvalidArgument) => 2,
            _ => self.code,
        }
    }
    fn json(&self) -> serde_json::Value {
        json!({"type":"error","message":self.message,"sqlite_code":self.sqlite_code,
            "last_storage_error":self.storage.as_ref().map(|e|json!({"kind":format!("{:?}",e.kind()),"message":e.to_string(),"transaction":e.transaction_id().map(identity)})),
            "cleanup":self.cleanup.as_ref().map(|e|e.json())})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_failure_keeps_a_late_uncertain_rollback_and_its_original_identity() {
        let id = TransactionId {
            coordinator: 2,
            worker: 3,
            incarnation: 4,
            attempt: 5,
        };
        let mut error = Failure::io(io::Error::new(io::ErrorKind::BrokenPipe, "output closed"));
        error.observe_cleanup(Some(
            mako_kv::Error::new(ErrorKind::UnknownCommit, "abort acknowledgement lost")
                .with_transaction(id),
        ));
        assert_eq!(error.exit_code(), 5);
        assert!(error.terminal_uncertainty());
        let report = error.json();
        assert_eq!(report["message"], "output closed");
        assert_eq!(
            report["cleanup"]["last_storage_error"]["transaction"],
            "2:3:4:5"
        );
        assert_eq!(
            report["cleanup"]["last_storage_error"]["kind"],
            "UnknownCommit"
        );
        // A later classification cannot overwrite the unresolved identity.
        error.observe_cleanup(Some(
            mako_kv::Error::new(ErrorKind::CommittedFailure, "different failure")
                .with_transaction(TransactionId { attempt: 6, ..id }),
        ));
        assert_eq!(error.exit_code(), 5);
        assert_eq!(error.json(), report);
    }
}

#[cfg(test)]
mod zero_blob_output {
    use super::*;

    #[test]
    fn lazy_blob_json_matches_materialized_blob() {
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
