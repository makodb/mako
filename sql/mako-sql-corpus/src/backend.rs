//! The upstream corpus runs through the public SQL API and real Mako storage.
use crate::fixtures::{self, namespace};
use crate::instance::{open_error, Instance};
use async_trait::async_trait;
use mako_kv::runtime::RuntimeBackend;
use mako_sql::Database;
use serde_json::json;
use sqltest::{
    backends::{BackendError, DatabaseInstance, SqlBackend},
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
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(test)]
use {
    crate::instance::{framework_error, value},
    mako_kv::ErrorKind,
};

pub struct Mako {
    pub(crate) runtime: Arc<RuntimeBackend>,
    pub(crate) directory: PathBuf,
    next: AtomicU64,
    timeout: Duration,
    pub(crate) fixtures: fixtures::Cache,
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
            Some(path) => self.fixtures.prepare(
                &fixtures::Provider {
                    backend: self.runtime.clone(),
                    directory: &self.directory,
                    next: &self.next,
                },
                &path,
                fixtures::Destination {
                    backend: self.runtime.clone(),
                    id,
                    readonly: config.readonly,
                },
                &mut log,
            ),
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
            log: Box::new(log),
            timeout: self.timeout,
        }))
    }
}
#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
