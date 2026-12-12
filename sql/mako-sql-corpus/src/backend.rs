//! The upstream corpus runs through the public SQL API and real Mako storage.
use async_trait::async_trait;
use mako_kv::{runtime::RuntimeBackend, ErrorKind};
use mako_sql::{Connection, Database, Numeric, Value};
use serde_json::json;
use sqltest::{
    backends::{BackendError, DatabaseFileHandle, DatabaseInstance, QueryResult, SqlBackend},
    parser::ast::{Backend, Capability, DatabaseConfig},
};
use std::{
    collections::HashSet,
    fs::File,
    io::Write,
    net::TcpListener,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "fixtures/mod.rs"]
mod fixtures;

pub struct Mako {
    runtime: Arc<RuntimeBackend>,
    directory: PathBuf,
    next: AtomicU64,
    timeout: Duration,
    fixtures: fixtures::Cache,
}
impl Mako {
    pub fn new(timeout: Duration) -> Result<Self, BackendError> {
        let error = |e: String| BackendError::CreateDatabase(e);
        let parent = std::env::var_os("MAKO_SQL_CORPUS_ROOT").ok_or_else(|| {
            error("MAKO_SQL_CORPUS_ROOT must name a directory for durable test artifacts".into())
        })?;
        Self::in_directory(
            PathBuf::from(parent),
            timeout,
            std::env::var_os("MAKO_SQL_CORPUS_DEFAULTS").map(PathBuf::from),
        )
    }
    fn in_directory(
        parent: PathBuf,
        timeout: Duration,
        defaults: Option<PathBuf>,
    ) -> Result<Self, BackendError> {
        let error = |e: String| BackendError::CreateDatabase(e);
        std::fs::create_dir_all(&parent).map_err(|e| error(e.to_string()))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| error(e.to_string()))?
            .as_nanos();
        let directory = parent.join(format!("run-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&directory).map_err(|e| error(e.to_string()))?;
        // Concurrent worktrees can reserve a disjoint block of test listeners.
        let mut ports = match std::env::var("MAKO_SQL_CORPUS_PORT_START") {
            Ok(value) => {
                let start: u16 = value
                    .parse()
                    .map_err(|_| error("MAKO_SQL_CORPUS_PORT_START must be numeric".into()))?;
                let end = start
                    .checked_add(1000)
                    .filter(|_| start >= 1024)
                    .ok_or_else(|| {
                        error("MAKO_SQL_CORPUS_PORT_START must be between 1024 and 64535".into())
                    })?;
                start..end
            }
            Err(std::env::VarError::NotPresent) => 41000..64000,
            Err(cause) => return Err(error(format!("invalid corpus port start: {cause}"))),
        };
        let listener = ports
            .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
            .ok_or_else(|| error("no free native test port".into()))?;
        let address = listener
            .local_addr()
            .map_err(|e| error(e.to_string()))?
            .to_string();
        let masstree = match std::env::var("SQL_STORAGE_ENGINE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
            Ok("masstree") if cfg!(feature = "masstree-engine") => true,
            other => {
                return Err(error(format!(
                    "unsupported corpus storage engine: {other:?}"
                )))
            }
        };
        let config = json!({"owner":0,"nodes":1,"listen":address,"workers":8,
            "tables":[{"id":1,"name":"sql","kind":"governed","warehouse":false,"initial_owner":0,"access":"sql"}],
            "engine":{"kind":"rocksdb","directory":directory.join("data"),"masstree":masstree},
            "persistence":{"directory":directory.join("durable"),"create":true,"sync_writes":true}});
        std::fs::write(
            directory.join("node.json"),
            serde_json::to_vec_pretty(&config).map_err(|e| error(e.to_string()))?,
        )
        .map_err(|e| error(e.to_string()))?;
        drop(listener);
        let runtime = Arc::new(
            RuntimeBackend::open_config(
                serde_json::from_value(config).map_err(|e| error(e.to_string()))?,
            )
            .map_err(|e| error(e.to_string()))?,
        );
        runtime
            .wait_ready(Duration::from_secs(30))
            .map_err(|e| error(e.to_string()))?;
        eprintln!("Mako SQL corpus artifacts: {}", directory.display());
        Ok(Self {
            runtime,
            directory,
            next: AtomicU64::new(1),
            timeout,
            fixtures: fixtures::Cache::new(defaults),
        })
    }
    fn allocate_id(&self) -> Result<u64, BackendError> {
        self.next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| BackendError::CreateDatabase("corpus namespaces exhausted".into()))
    }
}
#[async_trait]
impl SqlBackend for Mako {
    fn name(&self) -> &str {
        "mako"
    }
    // Upstream Rust annotations select SQLite frontend behavior. SQL still
    // executes exclusively through mako_sql::Database and its native KV backend.
    fn backend_type(&self) -> Backend {
        Backend::Rust
    }
    fn capabilities(&self) -> HashSet<Capability> {
        HashSet::from([Capability::Trigger, Capability::Strict])
    }
    async fn create_database(
        &self,
        config: &DatabaseConfig,
    ) -> Result<Box<dyn DatabaseInstance>, BackendError> {
        let source = self.fixtures.source(&config.location)?;
        let id = self.allocate_id()?;
        let namespace = namespace(id);
        let mut log = File::create(self.directory.join(format!("database-{id}.jsonl")))
            .map_err(|e| BackendError::CreateDatabase(e.to_string()))?;
        writeln!(
            log,
            "{}",
            json!({"case_id":id,"database":format!("{config:?}")})
        )
        .map_err(|e| BackendError::CreateDatabase(e.to_string()))?;
        let initialized = match source {
            Some(path) => self
                .fixtures
                .prepare(self, &path, id, config.readonly, &mut log),
            None => Database::new(self.runtime.clone(), 1, namespace)
                .initialize()
                .map(|()| namespace)
                .map_err(open_error),
        };
        let namespace = match initialized {
            Ok(namespace) => namespace,
            Err(error) => {
                writeln!(log, "{}", json!({"fixture_error": error.to_string()})).map_err(
                    |log| {
                        BackendError::CreateDatabase(format!(
                            "{error}; recording error failed: {log}"
                        ))
                    },
                )?;
                return Err(error);
            }
        };
        writeln!(log, "{}", json!({"namespace":namespace}))
            .map_err(|e| BackendError::CreateDatabase(e.to_string()))?;
        let db = Database::new(self.runtime.clone(), 1, namespace);
        let connection = if config.readonly {
            db.connect_readonly()
        } else {
            db.connect()
        }
        .map_err(open_error)?;
        Ok(Box::new(Instance {
            connection,
            log,
            timeout: self.timeout,
        }))
    }
}
fn open_error(error: mako_sql::OpenError) -> BackendError {
    let message = match error.storage {
        Some(storage) => format!("{}; {storage}", error.sql),
        None => error.sql.to_string(),
    };
    BackendError::CreateDatabase(message)
}
fn namespace(id: u64) -> [u8; 16] {
    let mut namespace = *b"corpus00________";
    namespace[8..].copy_from_slice(&id.to_be_bytes());
    namespace
}
struct Instance {
    connection: Connection,
    log: File,
    timeout: Duration,
}

impl Instance {
    fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, mako_sql::LimboError> {
        let mut remaining = sql;
        let mut rows = Vec::new();
        while let Some((mut statement, consumed)) = self.connection.consume_stmt(remaining)? {
            assert!(consumed > 0 && consumed <= remaining.len());
            while let Some(row) = statement.run_one_step_blocking(|| Ok(()), || Ok(()))? {
                rows.push(row.get_values().map(value).collect::<Result<_, _>>()?);
            }
            remaining = &remaining[consumed..];
        }
        Ok(rows)
    }
}
fn value(value: &Value) -> Result<String, mako_sql::LimboError> {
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
fn framework_error(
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
#[path = "backend_tests.rs"]
mod tests;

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
