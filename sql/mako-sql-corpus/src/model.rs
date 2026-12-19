//! Corpus consumer of the production SQL adapter over the shared KV model.
#[path = "../../../crates/mako-kv/tests/support/memory_backend.rs"]
mod memory_backend;
use crate::fixtures;
use crate::instance::{open_error, Instance};
use async_trait::async_trait;
use mako_kv::ErrorKind;
use mako_sql::Database;
use memory_backend::MemoryBackend;
use sqltest::{
    backends::{BackendError, DatabaseFileHandle, DatabaseInstance, QueryResult, SqlBackend},
    parser::ast::{Backend, Capability, DatabaseConfig},
};
use std::{
    collections::HashSet,
    fs::File,
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const NAMESPACE: [u8; 16] = *b"corpus-kv-model_";
static MODEL_ID: AtomicU64 = AtomicU64::new(1);
pub struct Model {
    timeout: Duration,
    fixtures: fixtures::Cache,
    template_backend: Arc<MemoryBackend>,
    directory: PathBuf,
    next: AtomicU64,
}
impl Model {
    pub fn new(timeout: Duration) -> Self {
        let root = std::env::var_os("MAKO_SQL_CORPUS_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = MODEL_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            timeout,
            fixtures: fixtures::Cache::new(
                std::env::var_os("MAKO_SQL_CORPUS_DEFAULTS").map(PathBuf::from),
            ),
            template_backend: Arc::new(MemoryBackend::new([1])),
            directory: root.join(format!("mako-model-{}-{stamp}-{id}", std::process::id())),
            next: AtomicU64::new(1),
        }
    }
    fn open(
        &self,
        backend: Arc<MemoryBackend>,
        config: &DatabaseConfig,
    ) -> Result<Box<dyn DatabaseInstance>, BackendError> {
        let source = self.fixtures.source(&config.location)?;
        let mut log: Box<dyn Write + Send + Sync> = Box::new(std::io::sink());
        let namespace = if let Some(path) = source {
            let error = |e: std::io::Error| BackendError::CreateDatabase(e.to_string());
            std::fs::create_dir_all(&self.directory).map_err(error)?;
            let id = fixtures::allocate_id(&self.next)?;
            log = Box::new(
                File::create_new(self.directory.join(format!("database-{id}.jsonl")))
                    .map_err(error)?,
            );
            writeln!(
                log,
                "{}",
                serde_json::json!({"case_id":id,"database":format!("{config:?}")})
            )
            .map_err(error)?;
            let prepared = self.fixtures.prepare(
                &fixtures::Provider {
                    backend: self.template_backend.clone(),
                    directory: &self.directory,
                    next: &self.next,
                },
                &path,
                fixtures::Destination {
                    backend: backend.clone(),
                    id,
                    readonly: config.readonly,
                },
                &mut log,
            );
            match prepared {
                Ok(namespace) => namespace,
                Err(operation) => {
                    writeln!(
                        log,
                        "{}",
                        serde_json::json!({"fixture_error":operation.to_string()})
                    )
                    .map_err(|recording| {
                        BackendError::CreateDatabase(format!(
                            "{operation}; recording error failed: {recording}"
                        ))
                    })?;
                    return Err(operation);
                }
            }
        } else {
            Database::new(backend.clone(), 1, NAMESPACE)
                .initialize()
                .map_err(open_error)?;
            NAMESPACE
        };
        let database = Database::new(backend, 1, namespace);
        let connection = if config.readonly {
            database.connect_readonly()
        } else {
            database.connect()
        }
        .map_err(open_error)?;
        Ok(Box::new(ModelInstance(Instance {
            connection,
            log,
            timeout: self.timeout,
        })))
    }
}
#[async_trait]
impl SqlBackend for Model {
    fn name(&self) -> &str {
        "mako-model"
    }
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
        // Independent model instances avoid artificial store-wide conflicts
        // between unrelated parallel test cases.
        self.open(Arc::new(MemoryBackend::new([1])), config)
    }
}
struct ModelInstance(Instance);
#[async_trait]
impl DatabaseInstance for ModelInstance {
    async fn execute(&mut self, sql: &str) -> Result<QueryResult, BackendError> {
        let result = self.0.execute(sql).await?;
        // A missing provider contract must not satisfy an expected SQL error.
        if let Some(error) = self
            .0
            .connection
            .last_storage_error()
            .filter(|error| error.kind() == ErrorKind::NotSupported)
        {
            return Err(BackendError::Execute(format!(
                "KV model contract unavailable: {error}"
            )));
        }
        Ok(result)
    }
    async fn close(self: Box<Self>) -> Result<DatabaseFileHandle, BackendError> {
        Box::new(self.0).close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqltest::parser::ast::DatabaseLocation;
    fn config() -> DatabaseConfig {
        DatabaseConfig {
            location: DatabaseLocation::Memory,
            readonly: false,
        }
    }
    #[tokio::test]
    async fn cases_are_isolated_and_close_rolls_back_uncommitted_work() {
        let model = Model::new(Duration::from_secs(10));
        let backend = Arc::new(MemoryBackend::new([1]));
        let mut first = model.open(backend.clone(), &config()).unwrap();
        first.execute_setup("CREATE TABLE t(n INTEGER); INSERT INTO t VALUES(1); BEGIN; INSERT INTO t VALUES(2)").await.unwrap();
        assert_eq!(
            first.execute("SELECT sum(n) FROM t").await.unwrap().rows,
            [vec!["3"]]
        );
        let mut other = model.create_database(&config()).await.unwrap();
        assert!(other.execute("SELECT * FROM t").await.unwrap().is_error());
        other.close().await.unwrap();
        assert!(first.close().await.unwrap().path.is_none());
        let mut reopened = model.open(backend, &config()).unwrap();
        assert_eq!(
            reopened.execute("SELECT sum(n) FROM t").await.unwrap().rows,
            [vec!["1"]]
        );
        reopened.close().await.unwrap();
    }
    #[tokio::test]
    async fn missing_fixtures_are_rejected_and_readonly_is_enforced() {
        let model = Model::new(Duration::from_secs(10));
        let missing = model.directory.join("missing-model-fixture.sqlite");
        assert!(matches!(
            model
                .create_database(&DatabaseConfig {
                    location: DatabaseLocation::Path(missing.clone()),
                    readonly: false,
                })
                .await,
            Err(BackendError::CreateDatabase(_))
        ));
        assert!(!missing.exists());
        for location in [DatabaseLocation::Memory, DatabaseLocation::TempFile] {
            let mut instance = model
                .create_database(&DatabaseConfig {
                    location,
                    readonly: true,
                })
                .await
                .unwrap();
            assert_eq!(
                instance.execute("SELECT 42").await.unwrap().rows,
                [vec!["42"]]
            );
            assert!(instance
                .execute("CREATE TABLE t(n)")
                .await
                .unwrap()
                .is_error());
            instance.close().await.unwrap();
        }
    }
    #[tokio::test]
    async fn timeouts_and_unknown_outcomes_are_framework_errors() {
        let mut timed = Model::new(Duration::ZERO)
            .create_database(&config())
            .await
            .unwrap();
        assert!(matches!(
            timed.execute("SELECT 1").await,
            Err(BackendError::Timeout(_))
        ));
        timed.close().await.unwrap();
        let model = Model::new(Duration::from_secs(10));
        let backend = Arc::new(MemoryBackend::new([1]));
        let mut uncertain = model.open(backend.clone(), &config()).unwrap();
        uncertain
            .execute_setup("CREATE TABLE t(n); BEGIN; INSERT INTO t VALUES(7)")
            .await
            .unwrap();
        backend.lose_next_commit_reply();
        assert!(
            matches!(uncertain.execute("COMMIT").await, Err(BackendError::Execute(message)) if message.contains("UnknownCommit") && message.contains("attempt:"))
        );
        assert!(matches!(
            uncertain.close().await,
            Err(BackendError::Close(_))
        ));
    }
    #[tokio::test]
    async fn unsupported_model_contract_cannot_pass_as_expected_sql_error() {
        let mut instance = Model::new(Duration::from_secs(10))
            .create_database(&config())
            .await
            .unwrap();
        for mode in ["delete", "wal"] {
            let result = instance
                .execute(&format!("PRAGMA journal_mode={mode}"))
                .await
                .unwrap();
            assert_eq!(result.rows, [vec![mode]]);
        }
        // Journal transitions are modeled. Recovery checkpoints still require
        // a native provider and must never satisfy an expected SQL error.
        let result = instance.execute("PRAGMA wal_checkpoint").await;
        assert!(
            matches!(result, Err(BackendError::Execute(message)) if message.contains("KV model contract unavailable"))
        );
        instance.close().await.unwrap();
    }
}

#[cfg(test)]
#[path = "model_fixture_tests.rs"]
mod fixture_tests;
