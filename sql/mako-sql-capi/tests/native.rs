//! Each case runs in a fresh process with two real durable Mako participants.
#[path = "support/attachment_config.rs"]
mod attachment_config;
#[path = "support/c_fixtures.rs"]
mod c_fixtures;
#[path = "support/deserialize_model.rs"]
mod deserialization;
#[path = "support/private_attach.rs"]
mod private_attach;

#[path = "support/private_open_model.rs"]
mod private_open;
#[path = "support/serialize_model.rs"]
mod serialization;
#[path = "support/text16.rs"]
mod text16;
#[path = "support/text64.rs"]
mod text64;
#[path = "support/writer_rollback.rs"]
mod writer_rollback;
#[cfg(feature = "test-hooks")]
use mako_kv::ErrorKind;
use mako_kv::{Backend, Outcome, TransactionId};
use mako_sql::Database;
#[cfg(feature = "test-hooks")]
use mako_sql_capi::storage_error;
use mako_sql_capi::{register, sqlite};
use std::ffi::{CStr, CString};
use std::sync::Arc;

#[allow(dead_code)]
#[path = "../../../crates/mako-kv/tests/support/mod.rs"]
mod support;
impl Backend for support::Cluster {
    fn ready(&self) -> bool {
        self.backend.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin()
    }
    fn begin_sql(&self, table: u64) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin_sql(table)
    }
    fn begin_sql_scoped(
        &self,
        scope: mako_kv::SqlScope,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin_sql_scoped(scope)
    }
    fn begin_sql_scopes(
        &self,
        scopes: mako_kv::SqlScopes,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin_sql_scopes(scopes)
    }
    fn read_sql_metadata(
        &self,
        scope: mako_kv::SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.backend.read_sql_metadata(scope, key)
    }
    fn checkpoint_sql(
        &self,
        scope: mako_kv::SqlScope,
    ) -> mako_kv::Result<Vec<mako_kv::Checkpoint>> {
        self.backend.checkpoint_sql(scope)
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.backend.resolve(id)
    }
}
#[test]
fn child_node() {
    support::child_node();
}

fn two_catalog_backend() -> Arc<support::Cluster> {
    Arc::new(support::Cluster::new_sql_tables())
}

fn reopen_sql_backend(backend: Arc<support::Cluster>) -> Arc<support::Cluster> {
    let cluster =
        Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL handle retained a Mako owner"));
    Arc::new(cluster.reopen())
}

fn database() -> (Arc<support::Cluster>, Database) {
    let backend = Arc::new(support::Cluster::new_sql());
    let database = Database::new(backend.clone(), 1, [31; 16]);
    database.initialize().unwrap();
    (backend, database)
}

fn open(name: &CStr, flags: i32) -> *mut sqlite::sqlite3 {
    let mut db = std::ptr::null_mut();
    assert_eq!(
        unsafe { sqlite::sqlite3_open_v2(name.as_ptr(), &mut db, flags, std::ptr::null()) },
        sqlite::SQLITE_OK
    );
    assert!(!db.is_null());
    db
}
fn exec(db: *mut sqlite::sqlite3, sql: &str) -> i32 {
    let sql = CString::new(sql).unwrap();
    unsafe {
        sqlite::sqlite3_exec(
            db,
            sql.as_ptr(),
            None,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
}
fn execute(db: *mut sqlite::sqlite3, sql: &str) {
    let code = exec(db, sql);
    assert_eq!(code, sqlite::SQLITE_OK, "{sql}: {:?}", unsafe {
        CStr::from_ptr(sqlite::sqlite3_errmsg(db))
    });
}
fn prepare(db: *mut sqlite::sqlite3, sql: &CStr) -> *mut sqlite::sqlite3_stmt {
    let mut statement = std::ptr::null_mut();
    assert_eq!(
        unsafe {
            sqlite::sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut())
        },
        sqlite::SQLITE_OK
    );
    assert!(!statement.is_null());
    statement
}
fn scalar(db: *mut sqlite::sqlite3, sql: &CStr) -> i64 {
    let statement = prepare(db, sql);
    unsafe {
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        let value = sqlite::sqlite3_column_int64(statement, 0);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
        value
    }
}

#[test]
fn c_statements_keep_mako_alive_after_close_v2_and_unregister() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let weak = Arc::downgrade(&cluster);
    let database = Database::new(cluster, 1, [21; 16]);
    database.initialize().unwrap();
    let registration = register(c"capi-lifetime", database).unwrap();
    let db = open(
        c"capi-lifetime",
        sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
    );
    execute(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT); CREATE INDEX by_v ON t(v); INSERT INTO t VALUES(1,'a'),(2,'b'); ALTER TABLE t ADD COLUMN n INTEGER DEFAULT 7; BEGIN; UPDATE t SET n=99; ROLLBACK;");
    assert_eq!(scalar(db, c"SELECT sum(n) FROM t"), 14);
    let statement = prepare(
        db,
        c"SELECT id FROM t INDEXED BY by_v WHERE v >= ?1 ORDER BY v",
    );
    unsafe {
        assert_eq!(
            sqlite::sqlite3_bind_text(statement, 1, c"a".as_ptr(), -1, None),
            sqlite::SQLITE_OK
        );
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(statement, 0), 1);
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_close_v2(db), sqlite::SQLITE_OK);
        drop(registration);
        assert!(weak.upgrade().is_some());
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(statement, 0), 2);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
    assert!(weak.upgrade().is_none());
}

#[test]
fn c_readonly_and_catalog_lifetime_are_preserved() {
    let database = Database::new(Arc::new(support::Cluster::new_sql()), 1, [22; 16]);
    database.initialize().unwrap();
    let registration = register(c"capi-permissions", database).unwrap();
    let writable = open(c"capi-permissions", sqlite::SQLITE_OPEN_READWRITE);
    execute(writable, "CREATE TABLE t(v); INSERT INTO t VALUES(17)");
    assert_eq!(
        unsafe { sqlite::sqlite3_close(writable) },
        sqlite::SQLITE_OK
    );
    let readonly = open(c"capi-permissions", sqlite::SQLITE_OPEN_READONLY);
    assert_eq!(
        unsafe { sqlite::sqlite3_db_readonly(readonly, c"main".as_ptr()) },
        1
    );
    execute(readonly, "PRAGMA query_only=OFF");
    assert_eq!(exec(readonly, "UPDATE t SET v=18"), sqlite::SQLITE_READONLY);
    assert_eq!(scalar(readonly, c"SELECT v FROM t"), 17);
    drop(registration);
    let mut missing = std::ptr::null_mut();
    assert_eq!(
        unsafe { sqlite::sqlite3_open(c"capi-permissions".as_ptr(), &mut missing) },
        sqlite::SQLITE_CANTOPEN
    );
    assert!(!missing.is_null());
    assert_eq!(
        unsafe { sqlite::sqlite3_errcode(missing) },
        sqlite::SQLITE_CANTOPEN
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(missing) }, sqlite::SQLITE_OK);
    assert_eq!(scalar(readonly, c"SELECT v FROM t"), 17);
    assert_eq!(
        unsafe { sqlite::sqlite3_close(readonly) },
        sqlite::SQLITE_OK
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn c_unknown_commit_preserves_identity_and_blocks_replay_after_resolution() {
    let database = Database::new(Arc::new(support::Cluster::new_sql()), 1, [23; 16]);
    database.initialize().unwrap();
    let _registration = register(c"capi-unknown", database).unwrap();
    let db = open(c"capi-unknown", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, "CREATE TABLE t(v); INSERT INTO t VALUES(0); BEGIN");
    let completed_write = prepare(db, c"UPDATE t SET v=v+1");
    assert_eq!(
        unsafe { sqlite::sqlite3_step(completed_write) },
        sqlite::SQLITE_DONE
    );
    let constant = prepare(db, c"SELECT 1");
    let commit = prepare(db, c"COMMIT");
    mako_kv::runtime::drop_next_commit_reply();
    assert_eq!(
        unsafe { sqlite::sqlite3_step(commit) },
        sqlite::SQLITE_IOERR
    );
    let error = storage_error(unsafe { &*db }).unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    // Restarting the failed COMMIT must retain the original failure fence.
    assert_eq!(
        unsafe { sqlite::sqlite3_step(commit) },
        sqlite::SQLITE_IOERR
    );
    // Automatic reset after DONE must still respect the connection's outcome
    // fence. A caller's next step cannot replay this already-consumed write.
    assert_eq!(
        unsafe { sqlite::sqlite3_step(completed_write) },
        sqlite::SQLITE_IOERR
    );
    assert_eq!(
        unsafe { sqlite::sqlite3_step(constant) },
        sqlite::SQLITE_IOERR
    );
    let mut diagnostic = std::ptr::null_mut();
    let mut resolution_failure = std::ptr::null_mut();
    let mut outcome = 0;
    unsafe {
        assert_eq!(
            mako_sql_capi::ffi::mako_sql_storage_error(db, &mut diagnostic),
            sqlite::SQLITE_OK
        );
        assert_eq!(mako_sql_capi::ffi::mako_sql_error_kind(diagnostic), 9);
        assert_eq!(
            mako_sql_capi::ffi::mako_sql_error_resolve(
                diagnostic,
                &mut outcome,
                &mut resolution_failure
            ),
            sqlite::SQLITE_OK
        );
    }
    assert_eq!(outcome, 1);
    assert!(resolution_failure.is_null());
    assert_eq!(
        unsafe { sqlite::sqlite3_step(commit) },
        sqlite::SQLITE_IOERR
    );
    assert_eq!(
        unsafe { sqlite::sqlite3_step(completed_write) },
        sqlite::SQLITE_IOERR
    );
    assert_eq!(exec(db, "SELECT 1"), sqlite::SQLITE_IOERR);
    assert_eq!(
        storage_error(unsafe { &*db }).unwrap().transaction_id(),
        Some(id)
    );
    unsafe {
        assert_eq!(sqlite::sqlite3_finalize(commit), sqlite::SQLITE_IOERR);
        assert_eq!(
            sqlite::sqlite3_finalize(completed_write),
            sqlite::SQLITE_IOERR
        );
        assert_eq!(sqlite::sqlite3_finalize(constant), sqlite::SQLITE_IOERR);
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
    }
    unsafe {
        outcome = 0;
        assert_eq!(
            mako_sql_capi::ffi::mako_sql_error_resolve(
                diagnostic,
                &mut outcome,
                &mut resolution_failure
            ),
            sqlite::SQLITE_OK
        );
        assert_eq!(outcome, 1);
        assert!(resolution_failure.is_null());
        mako_sql_capi::ffi::mako_sql_error_free(diagnostic);
    }
    let reopened = open(c"capi-unknown", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(scalar(reopened, c"SELECT v FROM t"), 1);
    assert_eq!(
        unsafe { sqlite::sqlite3_close(reopened) },
        sqlite::SQLITE_OK
    );
}

#[test]
fn c_embedding_owns_one_runtime_across_catalogs_and_connections() {
    use mako_sql_capi::runtime::*;
    let cluster = support::Cluster::new_sql();
    let config = CString::new(serde_json::to_vec(&cluster.reopen_config()).unwrap()).unwrap();
    let _peer = cluster.release_backend();
    let mut runtime = std::ptr::null_mut();
    let mut error = std::ptr::null_mut();
    let mut catalog = std::ptr::null_mut();
    unsafe {
        assert_eq!(
            mako_sql_runtime_open(config.as_ptr(), &mut runtime, &mut error),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
        assert_eq!(
            mako_sql_runtime_wait_ready(runtime, 30000, &mut error),
            sqlite::SQLITE_OK
        );
        let namespace = [24; 16];
        assert_eq!(
            mako_sql_catalog_register(
                runtime,
                c"capi-raw-table".as_ptr(),
                2,
                namespace.as_ptr(),
                &mut catalog,
                &mut error
            ),
            sqlite::SQLITE_MISUSE
        );
        assert!(catalog.is_null());
        assert!(!error.is_null());
        mako_sql_capi::ffi::mako_sql_error_free(error);
        assert_eq!(
            mako_sql_catalog_register(
                runtime,
                c"capi-embedded".as_ptr(),
                1,
                namespace.as_ptr(),
                &mut catalog,
                &mut error
            ),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
        assert_eq!(
            mako_sql_catalog_initialize(catalog, &mut error),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
        mako_sql_runtime_close(runtime);
        let first = open(c"capi-embedded", sqlite::SQLITE_OPEN_READWRITE);
        execute(first, "CREATE TABLE t(v); INSERT INTO t VALUES(31)");
        let second = open(c"capi-embedded", sqlite::SQLITE_OPEN_READWRITE);
        mako_sql_catalog_unregister(catalog);
        assert_eq!(scalar(second, c"SELECT v FROM t"), 31);
        assert_eq!(sqlite::sqlite3_close(first), sqlite::SQLITE_OK);
        execute(second, "UPDATE t SET v=32");
        assert_eq!(scalar(second, c"SELECT v FROM t"), 32);
        assert_eq!(sqlite::sqlite3_close(second), sqlite::SQLITE_OK);
    }
}

#[test]
fn standalone_c_application_uses_the_production_shared_library() {
    run_c_application(None, 520, "close_v2 ownership passed");
}

#[test]
fn c_deterministic_functions_preserve_constant_evaluation() {
    run_c_application(Some("basic"), 19, "function determinism passed");
}

#[test]
fn c_deterministic_functions_define_generated_columns_and_indexes() {
    run_c_application(Some("ddl"), 192, "function determinism passed");
}

// Keep the complete history above. These groups also exercise its late
// scenarios when that history reaches the native runner's time limit.
macro_rules! deterministic_ddl_group {
    ($test:ident, $suite:literal) => {
        #[test]
        fn $test() {
            run_c_application(Some($suite), 24, "function determinism passed");
        }
    };
}
deterministic_ddl_group!(c_deterministic_ddl_app_det, "ddl-app_det");
deterministic_ddl_group!(c_deterministic_ddl_abs, "ddl-abs");
deterministic_ddl_group!(c_deterministic_ddl_random, "ddl-random");
deterministic_ddl_group!(
    c_deterministic_ddl_current_timestamp,
    "ddl-current_timestamp"
);
deterministic_ddl_group!(c_deterministic_ddl_count, "ddl-count");
deterministic_ddl_group!(c_deterministic_ddl_row_number, "ddl-row_number");
deterministic_ddl_group!(c_deterministic_ddl_like, "ddl-like");
deterministic_ddl_group!(c_deterministic_ddl_glob, "ddl-glob");

#[test]
fn c_function_registrations_validate_reopened_schemas() {
    run_c_application(Some("reopen"), 90, "function determinism passed");
}

#[test]
fn c_function_registrations_preserve_cached_schema_until_foreign_ddl() {
    run_c_application(Some("cached"), 102, "function determinism passed");
}

#[test]
fn c_schema_lookup_refreshes_columns_and_defers_cached_table_errors() {
    run_c_application(Some("lookup"), 13, "function determinism passed");
}

#[test]
fn c_function_access_origin_main() {
    run_c_application(Some("access-origin-main"), 264, "function access passed");
}

#[test]
fn c_projection_skips_unused_scalar_results() {
    run_c_application(Some("projection-base"), 140, "projection evaluation passed");
}

#[test]
fn c_projection_preserves_expression_errors() {
    run_c_application(
        Some("projection-errors"),
        146,
        "projection evaluation passed",
    );
}

#[test]
fn c_projection_tracks_cte_columns() {
    run_c_application(
        Some("projection-cte-values"),
        44,
        "projection evaluation passed",
    );
}

#[test]
fn c_projection_preserves_cte_errors() {
    run_c_application(
        Some("projection-cte-errors"),
        60,
        "projection evaluation passed",
    );
}

#[test]
fn c_projection_preserves_order_consumers() {
    run_c_application(
        Some("projection-order-values"),
        110,
        "projection evaluation passed",
    );
}

#[test]
fn c_projection_preserves_required_sort_errors() {
    run_c_application(
        Some("projection-order-errors"),
        110,
        "projection evaluation passed",
    );
}

#[test]
fn c_function_access_origin_temp() {
    run_c_application(Some("access-origin-temp"), 264, "function access passed");
}

#[test]
fn c_function_access_cached_stored() {
    run_c_application(Some("access-cached-stored"), 135, "function access passed");
}

#[test]
fn c_function_access_cached_virtual() {
    run_c_application(Some("access-cached-virtual"), 135, "function access passed");
}

#[test]
fn c_function_access_cached_index() {
    run_c_application(Some("access-cached-index"), 135, "function access passed");
}

#[test]
fn c_function_access_cached_partial() {
    run_c_application(Some("access-cached-partial"), 135, "function access passed");
}

#[test]
fn c_function_access_cached_check() {
    run_c_application(Some("access-cached-check"), 135, "function access passed");
}

#[test]
fn c_function_access_cached_default() {
    run_c_application(Some("access-cached-default"), 135, "function access passed");
}

#[test]
fn c_function_access_reopen() {
    run_c_application(Some("access-reopen"), 60, "function access passed");
}

#[test]
fn c_function_access_edges_virtual_index() {
    run_c_application(
        Some("access-edges-virtual-index"),
        84,
        "function access passed",
    );
}

#[test]
fn c_function_access_edges_virtual_chain() {
    run_c_application(
        Some("access-edges-virtual-chain"),
        72,
        "function access passed",
    );
}

#[test]
fn c_function_access_edges_stored_chain() {
    run_c_application(
        Some("access-edges-stored-chain"),
        72,
        "function access passed",
    );
}

#[test]
fn c_function_access_edges_replace_default() {
    run_c_application(
        Some("access-edges-replace-default"),
        72,
        "function access passed",
    );
}

#[test]
fn c_function_access_edges_fk_default() {
    run_c_application(
        Some("access-edges-fk-default"),
        72,
        "function access passed",
    );
}

#[test]
fn c_aggregate_context_and_groups() {
    run_c_application(Some("aggregate-basic"), 15, "aggregate callbacks passed");
}

#[test]
fn c_aggregate_errors_and_cleanup() {
    run_c_application(Some("aggregate-edges"), 15, "aggregate callbacks passed");
}

#[test]
fn c_aggregate_constant_errors_and_nomem() {
    run_c_application(Some("aggregate-errors"), 15, "aggregate callbacks passed");
}

#[test]
fn c_aggregate_callback_ownership() {
    run_c_application(
        Some("aggregate-ownership"),
        25,
        "aggregate callbacks passed",
    );
}

#[test]
fn c_aggregate_callback_replacement() {
    run_c_application(
        Some("aggregate-replacement"),
        33,
        "aggregate callbacks passed",
    );
}

#[test]
fn c_aggregate_registration_flags() {
    run_c_application(
        Some("aggregate-registration"),
        27,
        "aggregate callbacks passed",
    );
}

#[test]
fn c_aggregate_allocation_cleanup() {
    run_c_application(
        Some("aggregate-allocation"),
        16,
        "aggregate callbacks passed",
    );
}

#[test]
fn c_aggregate_value_types() {
    run_c_application(Some("aggregate-values"), 11, "aggregate callbacks passed");
}

#[test]
fn c_window_queries_1() {
    run_c_application(Some("window-queries-1"), 19, "window callbacks passed");
}

#[test]
fn c_window_queries_2() {
    run_c_application(Some("window-queries-2"), 19, "window callbacks passed");
}

#[test]
fn c_window_queries_3() {
    run_c_application(Some("window-queries-3"), 19, "window callbacks passed");
}

#[test]
fn c_window_queries_4() {
    run_c_application(Some("window-queries-4"), 19, "window callbacks passed");
}

#[test]
fn c_window_registration() {
    run_c_application(Some("window-registration"), 16, "window callbacks passed");
}

#[test]
fn c_window_allocation() {
    run_c_application(Some("window-allocation"), 32, "window callbacks passed");
}

#[test]
fn c_window_value_allocation() {
    run_c_application(
        Some("window-value-allocation"),
        32,
        "window callbacks passed",
    );
}

#[test]
fn c_window_writes() {
    run_c_application(Some("window-writes"), 16, "window callbacks passed");
}

#[test]
fn c_window_access_1() {
    run_c_application(Some("window-access-1"), 32, "window callbacks passed");
}

#[test]
fn c_window_access_2() {
    run_c_application(Some("window-access-2"), 32, "window callbacks passed");
}

#[test]
fn c_window_access_3() {
    run_c_application(Some("window-access-3"), 32, "window callbacks passed");
}

#[test]
fn c_window_access_4() {
    run_c_application(Some("window-access-4"), 32, "window callbacks passed");
}

#[test]
fn c_window_values() {
    run_c_application(Some("window-values"), 11, "window callbacks passed");
}

#[test]
fn c_window_ownership() {
    run_c_application(Some("window-ownership"), 119, "window callbacks passed");
}

#[test]
fn c_window_nested_writes() {
    run_c_application(Some("window-nested-writes"), 32, "window callbacks passed");
}

#[test]
fn c_window_nested_errors_1() {
    run_c_application(
        Some("window-nested-errors-1"),
        24,
        "window callbacks passed",
    );
}

#[test]
fn c_window_nested_errors_2() {
    run_c_application(
        Some("window-nested-errors-2"),
        24,
        "window callbacks passed",
    );
}

#[test]
fn c_window_nested_codes_1() {
    run_c_application(Some("window-nested-codes-1"), 72, "window callbacks passed");
}

#[test]
fn c_window_nested_codes_2() {
    run_c_application(Some("window-nested-codes-2"), 72, "window callbacks passed");
}

#[test]
fn c_window_nested_codes_3() {
    run_c_application(Some("window-nested-codes-3"), 72, "window callbacks passed");
}

#[test]
fn c_window_nested_codes_4() {
    run_c_application(Some("window-nested-codes-4"), 72, "window callbacks passed");
}

#[test]
fn c_window_retained_writer() {
    run_c_application(
        Some("window-retained-writer"),
        12,
        "window callbacks passed",
    );
}

#[test]
fn c_window_commit_visibility() {
    run_c_application(
        Some("window-commit-visibility"),
        8,
        "window callbacks passed",
    );
}

#[test]
fn c_window_ordinary_writes() {
    run_c_application(
        Some("window-ordinary-writes"),
        18,
        "window callbacks passed",
    );
}

fn run_c_application(suite: Option<&str>, expected_count: usize, marker: &str) {
    let driver = std::env::var_os("MAKO_SQL_CAPI_C_DRIVER")
        .expect("compile tests/c_smoke.c against the production library before this suite");
    let cluster = support::Cluster::new_sql();
    let config = cluster.reopen_config();
    let directory = config.persistence.as_ref().unwrap().directory.clone();
    let path = directory.join("c-api-consumer.json");
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let _peer = cluster.release_backend();
    let mut command = std::process::Command::new(driver);
    command.arg(path);
    if let Some(suite) = suite {
        command.arg(suite);
    }
    let mut output = std::path::PathBuf::from(
        std::env::var_os("MAKO_SQL_CAPI_C_OUTPUT")
            .expect("set a retained output path for the production C consumer"),
    );
    if let Some(suite) = suite {
        let label = if suite.starts_with("access-")
            || suite.starts_with("projection-")
            || suite.starts_with("aggregate-")
            || suite.starts_with("window-")
        {
            suite.to_owned()
        } else {
            format!("determinism-{suite}")
        };
        output = output.with_file_name(format!("capi-c-{label}-output.log"));
    }
    // Stream observations before waiting so an outer process timeout retains
    // every completed comparison, including the last scenario reached.
    command.stdout(std::process::Stdio::from(
        std::fs::File::create(&output).unwrap(),
    ));
    let errors = output.with_extension("stderr.log");
    command.stderr(std::process::Stdio::from(
        std::fs::File::create(&errors).unwrap(),
    ));
    let status = command.status().unwrap();
    let stdout = std::fs::read_to_string(&output).unwrap();
    let stderr = std::fs::read_to_string(&errors).unwrap();
    assert!(status.success(), "C consumer failed: {stdout}\n{stderr}");
    let observations: Vec<serde_json::Value> = stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|value| value.get("pass").is_some())
        .collect();
    assert_eq!(
        observations.len(),
        expected_count,
        "incomplete C consumer output"
    );
    assert!(observations.iter().all(|value| {
        value["pass"].as_bool() == Some(true) || value["pass"].as_i64() == Some(1)
    }));
    assert!(stdout.contains(marker));
}

#[cfg(feature = "test-hooks")]
#[test]
fn deserialize_mixed_unknown_commit() {
    let (backend, database) = database();
    let attached = Database::new(backend.clone(), 1, [35; 16]);
    attached.initialize().unwrap();
    deserialization::mixed_unknown_commit(
        database,
        attached,
        mako_kv::runtime::drop_next_commit_reply,
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn private_attach_unknown_commit() {
    let (_, database) = database();
    private_attach::unknown_commit(database, mako_kv::runtime::drop_next_commit_reply);
}
