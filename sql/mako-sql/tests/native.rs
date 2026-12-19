//! Fresh-process SQL histories over durable Mako participants.
use mako_kv::{Backend, Outcome, TransactionId};
use mako_sql::{Connection, Database};
use serde_json::{json, Value};
use std::sync::Arc;

#[path = "support/backup_native.rs"]
mod backup;

#[path = "support/zero_blob.rs"]
mod zero_blob;

#[path = "support/cdc.rs"]
mod cdc;

#[cfg(feature = "test-hooks")]
#[path = "support/catalog_handles.rs"]
mod catalog_handles;

#[cfg(feature = "test-hooks")]
#[path = "support/attachment_probe.rs"]
mod attachment_probe;

#[cfg(feature = "test-hooks")]
#[path = "support/attachments.rs"]
mod attachments;

#[cfg(feature = "test-hooks")]
#[path = "support/schema_lookup.rs"]
mod schema_lookup;

#[cfg(feature = "test-hooks")]
#[path = "support/attachment_matrix.rs"]
mod attachment_matrix;

#[cfg(feature = "test-hooks")]
#[path = "support/connection_health.rs"]
mod connection_health;

#[cfg(feature = "test-hooks")]
#[path = "support/private_attachments.rs"]
mod private_attachments;
#[cfg(feature = "test-hooks")]
#[path = "support/private_pager.rs"]
mod private_pager;

#[cfg(feature = "test-hooks")]
#[path = "support/capacity.rs"]
mod capacity;

#[path = "support/without_rowid.rs"]
mod without_rowid;

#[path = "support/recursive_triggers.rs"]
mod recursive_triggers;

#[path = "support/rowid_update_order.rs"]
mod rowid_update_order;

#[path = "support/view_triggers.rs"]
mod view_triggers;

#[path = "support/large_transactions.rs"]
mod large_transactions;

#[path = "support/integrity.rs"]
mod integrity;

#[path = "support/constraint_codes.rs"]
mod constraint_codes;

#[path = "support/analyze.rs"]
mod analyze;
#[cfg(feature = "test-hooks")]
#[path = "support/checkpoint.rs"]
mod checkpoint;
#[path = "support/journal_options.rs"]
mod journal_options;
#[path = "support/journal_policy.rs"]
mod journal_policy;
#[path = "support/journal_transitions.rs"]
mod journal_transitions;
#[path = "support/query_only.rs"]
mod query_only;
#[path = "support/readonly.rs"]
mod readonly;
#[path = "support/record_limits.rs"]
mod record_limits;
#[path = "support/rollback_policy.rs"]
mod rollback_policy;
#[path = "support/rollback_variants.rs"]
mod rollback_variants;
#[path = "support/schema_cookie.rs"]
mod schema_cookie;
#[cfg(feature = "test-hooks")]
#[path = "support/synchronous.rs"]
mod synchronous;
// Share the established process ownership and failed-directory preservation.
#[path = "support/recovery_local.rs"]
mod recovery_local;
#[path = "support/successor.rs"]
mod successor;
#[allow(dead_code)]
#[path = "../../../crates/mako-kv/tests/support/mod.rs"]
mod support;
#[path = "support/transaction_modes.rs"]
mod transaction_modes;
#[path = "support/worker_reuse.rs"]
mod worker_reuse;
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
fn database() -> Database {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize().unwrap();
    db
}

#[test]
fn sql_objects_are_scoped_and_inaccessible_to_ordinary_kv_and_gateway_calls() {
    use mako_kv::{Bound, ErrorKind};
    use mako_runtime::{gateway_client::GatewayClient, wire::*};
    use std::time::Duration;
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO t VALUES(1,'safe')",
    )
    .unwrap();
    assert_eq!(
        cluster.backend.tables().collect::<Vec<_>>(),
        vec![("default", 2)]
    );

    let mut raw = cluster.backend.begin().unwrap();
    raw.capture_read_view().unwrap();
    let reader = raw.export_read_view().unwrap();
    assert_eq!(
        raw.get(1, b"object").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        raw.put(1, b"object", b"corruption").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        raw.delete(1, b"object").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        raw.scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    raw.commit().unwrap();
    assert_eq!(
        reader.get(1, b"object").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        reader
            .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    drop(reader);

    // There is no global reserved byte prefix in ordinary application tables.
    let mut raw = cluster.backend.begin().unwrap();
    raw.put(2, b"MKSQL\x01\0\xff", b"ordinary binary key")
        .unwrap();
    raw.commit().unwrap();
    let mut sql = cluster.backend.begin_sql(1).unwrap();
    sql.capture_read_view().unwrap();
    let reader = sql.export_read_view().unwrap();
    assert_eq!(
        sql.get(2, b"MKSQL\x01\0\xff").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        sql.put(2, b"escaped", b"no").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    sql.commit().unwrap();
    assert_eq!(
        reader.get(2, b"escaped").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    drop(reader);
    assert!(cluster.backend.begin_sql(2).is_err());

    let mut gateway = GatewayClient::connect(cluster.endpoint(), Duration::from_secs(10)).unwrap();
    assert!(gateway
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"object".to_vec()
        })
        .is_err());
    assert!(gateway
        .resolve(RouteRequest {
            table: None,
            name: Some("records-0".into()),
            warehouse: 0,
            key: b"object".to_vec()
        })
        .is_err());
    // A supplied target must receive the same rejection as route discovery.
    let forged = Target {
        owner: 0,
        log_id: 1,
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
    };
    assert!(gateway.put(forged, b"object", b"corruption").is_err());
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!("safe")]]
    );
    let mut raw = cluster.backend.begin().unwrap();
    assert_eq!(
        raw.get(2, b"MKSQL\x01\0\xff").unwrap().unwrap(),
        b"ordinary binary key"
    );
    assert!(raw.get(2, b"escaped").unwrap().is_none());
    raw.commit().unwrap();
}

#[test]
fn sql_initialization_refuses_a_raw_table_before_any_effect() {
    let cluster = Arc::new(support::Cluster::new());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    let error = db.initialize().unwrap_err().storage.unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::InvalidArgument);
    assert!(error.transaction_id().is_none());
    let mut raw = cluster.backend.begin().unwrap();
    assert!(raw
        .scan(
            1,
            mako_kv::Bound::Unbounded,
            mako_kv::Bound::Unbounded,
            false,
            1
        )
        .unwrap()
        .is_empty());
    raw.commit().unwrap();
}

#[test]
fn separate_sql_namespaces_keep_catalogs_and_records_independent() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let first = Database::new(cluster.clone(), 1, [7; 16]);
    let second = Database::new(cluster, 1, [8; 16]);
    first.initialize().unwrap();
    second.initialize().unwrap();
    let left = first.connect().unwrap();
    let right = second.connect().unwrap();
    left.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE); INSERT INTO t VALUES(1,'left')",
    )
    .unwrap();
    assert!(right.prepare("SELECT * FROM t").is_err());
    right.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE); INSERT INTO t VALUES(1,'right')").unwrap();
    assert_eq!(
        query(&left, "SELECT value FROM t"),
        vec![vec![json!("left")]]
    );
    assert_eq!(
        query(&right, "SELECT value FROM t"),
        vec![vec![json!("right")]]
    );
    left.execute("DROP TABLE t").unwrap();
    assert_eq!(
        query(&right, "SELECT value FROM t"),
        vec![vec![json!("right")]]
    );
    left.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, quantity INTEGER); INSERT INTO t VALUES(1,5)",
    )
    .unwrap();
    assert_eq!(
        query(&right, "SELECT value FROM t"),
        vec![vec![json!("right")]]
    );
}

#[test]
fn sql_catalog_indexes_and_rollback_survive_restarting_both_mako_engines() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE); CREATE INDEX reverse_values ON t(value DESC); INSERT INTO t VALUES(1,'alpha'),(2,'beta'),(3,'gamma')").unwrap();
    conn.execute("BEGIN; ALTER TABLE t ADD COLUMN quantity INTEGER DEFAULT 5; UPDATE t SET value='BETA',quantity=9 WHERE id=2; COMMIT").unwrap();
    conn.execute(
        "BEGIN; DELETE FROM t; DROP INDEX reverse_values; CREATE TABLE discarded(value); ROLLBACK",
    )
    .unwrap();
    drop(conn);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => cluster,
        Err(_) => panic!("SQL session retained the cluster after close"),
    };
    let cluster = Arc::new(cluster.reopen());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT id,value,quantity FROM t INDEXED BY reverse_values ORDER BY value DESC"
        ),
        vec![
            vec![json!(3), json!("gamma"), json!(5)],
            vec![json!(1), json!("alpha"), json!(5)],
            vec![json!(2), json!("BETA"), json!(9)]
        ]
    );
    assert!(conn.prepare("SELECT * FROM discarded").is_err());
    assert!(conn
        .execute("INSERT INTO t(id,value) VALUES(4,'alpha')")
        .is_err());
    conn.execute("INSERT INTO t(id,value) VALUES(4,'delta')")
        .unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(4)]]);
    assert!(cluster.backend.begin().unwrap().get(1, b"object").is_err());
}

#[test]
fn durable_sql_ownership_cannot_be_removed_on_reopen() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => cluster,
        Err(_) => panic!("SQL initialization retained the cluster"),
    };
    let mut config = cluster.reopen_config();
    config.tables[0].access = mako_runtime::migration::TableAccess::Raw;
    let _owned_peer_and_directory = cluster.release_backend();
    let result = mako_kv::runtime::RuntimeBackend::open_config(config);
    assert!(
        result.is_err(),
        "reopening SQL objects as raw data must fail"
    );
    let error = result.err().unwrap();
    assert!(error.to_string().contains("identity"), "{error}");
}
fn query(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = conn.prepare(sql).unwrap_or_else(|error| {
        panic!(
            "prepare {sql:?}: {error:?}; storage: {:?}",
            conn.last_storage_error()
        )
    });
    statement_rows(&mut stmt)
}
fn statement_rows(stmt: &mut turso_core::Statement) -> Vec<Vec<Value>> {
    let mut rows = Vec::new();
    stmt.run_with_row_callback(|row| {
        rows.push(
            row.get_values()
                .map(|v| match v {
                    turso_core::Value::Null => Value::Null,
                    turso_core::Value::Numeric(turso_core::Numeric::Integer(v)) => json!(v),
                    turso_core::Value::Numeric(turso_core::Numeric::Float(v)) => {
                        json!(f64::from(*v))
                    }
                    turso_core::Value::Text(v) => {
                        json!(v.as_str().expect("JSON fixture projection requires UTF-8"))
                    }
                    turso_core::Value::Blob(v) => json!(v.as_slice()),
                    turso_core::Value::ZeroBlob(length) => {
                        let mut materialized = turso_core::Value::ZeroBlob(*length);
                        materialized
                            .materialize_zero_blob()
                            .expect("test BLOB allocation");
                        json!(materialized.as_blob().as_slice())
                    }
                })
                .collect(),
        );
        Ok(())
    })
    .unwrap();
    rows
}

#[test]
fn competing_unique_inserts_publish_one_row_and_abort_the_loser() {
    let db = database();
    let left = db.connect().unwrap();
    left.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE)")
        .unwrap();
    let right = db.connect().unwrap();
    left.execute("BEGIN; INSERT INTO t VALUES(1,'same')")
        .unwrap();
    right
        .execute("BEGIN; INSERT INTO t VALUES(2,'same')")
        .unwrap();
    left.execute("COMMIT").unwrap();
    assert!(right.execute("COMMIT").is_err());
    assert_eq!(
        right.last_storage_error().unwrap().kind(),
        mako_kv::ErrorKind::Busy
    );
    assert!(
        right.get_auto_commit(),
        "a definitely aborted Mako transaction cannot remain active in SQL"
    );
    assert_eq!(
        query(&right, "SELECT id FROM t WHERE value='same'"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(&right, "SELECT id FROM t NOT INDEXED"),
        vec![vec![json!(1)]]
    );
    right
        .execute("BEGIN; INSERT INTO t VALUES(2,'different'); COMMIT")
        .unwrap();
    assert_eq!(query(&left, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

#[test]
fn competing_catalog_changes_abort_without_publishing_the_losing_schema() {
    let db = database();
    let left = db.connect().unwrap();
    let right = db.connect().unwrap();
    left.execute(
        "BEGIN; CREATE TABLE left_table(id INTEGER PRIMARY KEY); INSERT INTO left_table VALUES(1)",
    )
    .unwrap();
    right.execute("BEGIN; CREATE TABLE right_table(value TEXT UNIQUE); INSERT INTO right_table VALUES('right')").unwrap();
    left.execute("COMMIT").unwrap();
    assert!(right.execute("COMMIT").is_err());
    assert!(right.get_auto_commit());
    assert!(right.prepare("SELECT * FROM right_table").is_err());
    assert_eq!(
        query(&right, "SELECT * FROM left_table"),
        vec![vec![json!(1)]]
    );
    right.execute("CREATE TABLE after_abort(value TEXT UNIQUE); INSERT INTO after_abort VALUES('survives')").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name"
        ),
        vec![vec![json!("after_abort")], vec![json!("left_table")]]
    );
    assert_eq!(
        query(&reopened, "SELECT value FROM after_abort"),
        vec![vec![json!("survives")]]
    );
}

#[test]
fn prepared_sql_reloads_a_changed_catalog_before_its_first_row() {
    let db = database();
    let left = db.connect().unwrap();
    left.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO t VALUES(1,'before')",
    )
    .unwrap();
    let right = db.connect().unwrap();
    let mut prepared = left.prepare("SELECT * FROM t ORDER BY id").unwrap();
    right
        .execute("ALTER TABLE t ADD COLUMN extra INTEGER DEFAULT 7; UPDATE t SET value='after'")
        .unwrap();
    assert_eq!(
        statement_rows(&mut prepared),
        vec![vec![json!(1), json!("after"), json!(7)]]
    );
    prepared.reset().unwrap();
    right.execute("DROP TABLE t; CREATE TABLE t(id INTEGER PRIMARY KEY, replacement INTEGER); INSERT INTO t VALUES(2,9)").unwrap();
    assert_eq!(
        statement_rows(&mut prepared),
        vec![vec![json!(2), json!(9)]]
    );
}

#[test]
fn an_active_reader_keeps_old_catalog_and_tree_generations_across_drop_recreate() {
    let db = database();
    let left = db.connect().unwrap();
    left.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT); CREATE INDEX values_idx ON t(value); INSERT INTO t VALUES(1,'old-a'),(2,'old-b')").unwrap();
    let right = db.connect().unwrap();
    let mut reader = left
        .prepare("SELECT id,value FROM t INDEXED BY values_idx ORDER BY value")
        .unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    right.execute("DROP TABLE t; CREATE TABLE t(id INTEGER PRIMARY KEY, extra INTEGER); INSERT INTO t VALUES(2,99)").unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    assert_eq!(reader.row().unwrap().get::<String>(1).unwrap(), "old-b");
    assert_eq!(
        query(&left, "SELECT value FROM t WHERE id=2"),
        vec![vec![json!("old-b")]]
    );
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Done
    ));
    drop(reader);
    assert_eq!(
        query(&left, "SELECT extra FROM t WHERE id=2"),
        vec![vec![json!(99)]]
    );
    assert!(left.prepare("SELECT value FROM t").is_err());
}

#[test]
fn failed_unique_index_creation_rolls_back_its_catalog_and_preserves_prior_work() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO t VALUES(1,'same'),(2,'same'); BEGIN; INSERT INTO t VALUES(3,'before-index')").unwrap();
    assert!(conn
        .execute("CREATE UNIQUE INDEX unique_values ON t(value)")
        .is_err());
    assert!(!conn.get_auto_commit());
    assert_eq!(
        query(
            &conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='unique_values'"
        ),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(&conn, "SELECT value FROM t WHERE id=3"),
        vec![vec![json!("before-index")]]
    );
    conn.execute("UPDATE t SET value='different' WHERE id=2; CREATE UNIQUE INDEX unique_values ON t(value); COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT id FROM t INDEXED BY unique_values ORDER BY value"
        ),
        vec![vec![json!(3)], vec![json!(2)], vec![json!(1)]]
    );
    assert!(reopened.execute("INSERT INTO t VALUES(4,'same')").is_err());
}

#[test]
fn ordinary_tables_indexes_and_reopened_connections_use_mako_records() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT, quantity INTEGER)")
        .unwrap();
    conn.execute("CREATE INDEX names ON items(name COLLATE NOCASE, quantity DESC)")
        .unwrap();
    conn.execute("INSERT INTO items VALUES(1,'alpha',3),(2,'ALPHA',8),(3,'beta',2),(4,NULL,1)")
        .unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT id,name,quantity FROM items ORDER BY name COLLATE NOCASE,quantity DESC"
        ),
        vec![
            vec![json!(4), Value::Null, json!(1)],
            vec![json!(2), json!("ALPHA"), json!(8)],
            vec![json!(1), json!("alpha"), json!(3)],
            vec![json!(3), json!("beta"), json!(2)]
        ]
    );
    assert_eq!(query(&conn, "SELECT id FROM items INDEXED BY names WHERE name='aLpHa' COLLATE NOCASE ORDER BY quantity DESC"), vec![vec![json!(2)],vec![json!(1)]]);
    conn.execute("UPDATE items SET quantity=9 WHERE id=1")
        .unwrap();
    conn.execute("DELETE FROM items WHERE id=3").unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(query(&reopened, "SELECT id FROM items INDEXED BY names WHERE name='alpha' COLLATE NOCASE ORDER BY quantity DESC"), vec![vec![json!(1)],vec![json!(2)]]);
    assert_eq!(
        query(&reopened, "SELECT count(*) FROM items"),
        vec![vec![json!(3)]]
    );
}

#[test]
fn sql_savepoints_constraints_and_schema_rollback_share_the_mako_transaction() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE)")
        .unwrap();
    conn.execute("BEGIN").unwrap();
    conn.execute("INSERT INTO t VALUES(1,'one')").unwrap();
    conn.execute("SAVEPOINT nested").unwrap();
    conn.execute("INSERT INTO t VALUES(2,'two')").unwrap();
    conn.execute("CREATE TABLE discarded(id INTEGER)").unwrap();
    conn.execute("ROLLBACK TO nested").unwrap();
    conn.execute("RELEASE nested").unwrap();
    assert!(conn.execute("INSERT INTO t VALUES(3,'one')").is_err());
    conn.execute("COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!("one")]]
    );
    assert!(conn.prepare("SELECT * FROM discarded").is_err());
    conn.execute("BEGIN").unwrap();
    conn.execute("ALTER TABLE t ADD COLUMN extra INTEGER")
        .unwrap();
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!("one")]]
    );
}

#[test]
fn concurrent_sql_writers_update_disjoint_values_without_a_database_writer_lock() {
    let db = database();
    let setup = db.connect().unwrap();
    setup
        .execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    setup.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    drop(setup);
    let left = db.connect().unwrap();
    let right = db.connect().unwrap();
    left.execute("BEGIN").unwrap();
    right.execute("BEGIN").unwrap();
    left.execute("UPDATE t SET value=value+1 WHERE id=1")
        .unwrap();
    right
        .execute("UPDATE t SET value=value+2 WHERE id=2")
        .unwrap();
    left.execute("COMMIT").unwrap();
    right.execute("COMMIT").unwrap();
    assert_eq!(
        query(&left, "SELECT * FROM t ORDER BY id"),
        vec![vec![json!(1), json!(11)], vec![json!(2), json!(22)]]
    );
}

#[test]
fn sql_scans_cross_logical_node_splits_and_reverse_after_deletion() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("CREATE INDEX ordered ON t(value DESC)")
        .unwrap();
    let values = (0..120)
        .map(|n| format!("({n},{})", 119 - n))
        .collect::<Vec<_>>()
        .join(",");
    conn.execute(format!("INSERT INTO t VALUES {values}"))
        .unwrap();
    let expected: Vec<_> = (0..120).map(|n| vec![json!(n)]).collect();
    assert_eq!(
        query(
            &conn,
            "SELECT id FROM t INDEXED BY ordered ORDER BY value DESC"
        ),
        expected
    );
    conn.execute("DELETE FROM t WHERE id%2=0").unwrap();
    let expected: Vec<_> = (0..120)
        .rev()
        .filter(|n| n % 2 == 1)
        .map(|n| vec![json!(n)])
        .collect();
    assert_eq!(
        query(
            &conn,
            "SELECT id FROM t INDEXED BY ordered ORDER BY value ASC"
        ),
        expected
    );
    assert_eq!(
        query(&conn, "SELECT count(*) FROM t"),
        vec![vec![json!(60)]]
    );
}

#[test]
fn sql_writer_commit_keeps_sibling_reader_base_and_own_committed_effects() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    let observer = db.connect().unwrap();
    let mut reader = conn.prepare("SELECT id,value FROM t ORDER BY id").unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    conn.execute("INSERT INTO t VALUES(3,30)").unwrap();
    assert_eq!(
        query(&observer, "SELECT count(*) FROM t"),
        vec![vec![json!(3)]]
    );
    observer
        .execute("UPDATE t SET value=21 WHERE id=2")
        .unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), 20);
    assert_eq!(
        query(&conn, "SELECT value FROM t WHERE id=2"),
        vec![vec![json!(20)]]
    );
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 3);
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Done
    ));
    drop(reader);
    assert_eq!(
        query(&conn, "SELECT value FROM t WHERE id=2"),
        vec![vec![json!(21)]]
    );
}

#[test]
fn sql_explicit_commit_and_rollback_keep_original_read_cursors() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    let observer = db.connect().unwrap();
    for terminal in ["COMMIT", "ROLLBACK"] {
        eprintln!("retained SQL reader across {terminal}");
        conn.execute("BEGIN").unwrap();
        let mut reader = conn.prepare("SELECT id,value FROM t ORDER BY id").unwrap();
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Row
        ));
        let before = query(&conn, "SELECT value FROM t WHERE id=2")[0][0]
            .as_i64()
            .unwrap();
        conn.execute(terminal).unwrap();
        observer
            .execute("UPDATE t SET value=value+1 WHERE id=2")
            .unwrap();
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Row
        ));
        assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), before);
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Done
        ));
        drop(reader);
    }
}

#[test]
fn stale_sql_write_begin_refuses_even_a_zero_row_update_without_losing_the_reader() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1)").unwrap();
    let other = db.connect().unwrap();
    conn.execute("BEGIN").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    other.execute("INSERT INTO t VALUES(2)").unwrap();
    assert!(matches!(
        conn.execute("UPDATE t SET id=id WHERE id=99"),
        Err(turso_core::LimboError::BusySnapshot)
    ));
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_sql_commit_reply_retains_identity_and_never_replays_the_update() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,0)").unwrap();
    conn.execute("BEGIN").unwrap();
    conn.execute("UPDATE t SET value=value+1 WHERE id=1")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn.last_storage_error().expect("saved completion error");
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    assert_eq!(
        db.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    assert!(conn
        .execute("UPDATE t SET value=value+1 WHERE id=1")
        .is_err());
    let check = db.connect().unwrap();
    assert_eq!(query(&check, "SELECT value FROM t"), vec![vec![json!(1)]]);
}

#[cfg(feature = "test-hooks")]
#[test]
fn uncertain_initialization_exposes_the_original_transaction_for_resolution() {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    mako_kv::runtime::drop_next_commit_reply();
    let error = db
        .initialize()
        .unwrap_err()
        .storage
        .expect("initialization identity");
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    assert_eq!(
        db.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*) FROM sqlite_schema"),
        vec![vec![json!(0)]]
    );
}

#[test]
fn mixed_numeric_binary_and_long_index_ordering_matches_pinned_sqlite() {
    let binary = std::env::var("MAKO_SQLITE_ORACLE")
        .expect("set MAKO_SQLITE_ORACLE to the pinned SQLite oracle");
    let pin = include_str!("../../../dependencies/sqlite-oracle/pin.toml");
    let field = |name: &str| {
        pin.lines()
            .find(|line| line.starts_with(&format!("{name} = ")))
            .unwrap()
            .split('"')
            .nth(1)
            .unwrap()
    };
    let identity = std::process::Command::new(&binary)
        .arg("--version")
        .output()
        .unwrap();
    assert!(identity.status.success());
    assert!(String::from_utf8(identity.stdout)
        .unwrap()
        .starts_with(&format!("{} {} ", field("version"), field("source_id"))));
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY,value);
        INSERT INTO t VALUES(1,NULL),(2,-9223372036854775808),
        (3,-9007199254740993),(4,-9007199254740992.0),(5,-1),(6,-1.0),
        (7,0),(8,0.0),(9,0.5),(10,1),(11,1.0),(12,9007199254740992),
        (13,9007199254740993),(14,9007199254740992.0),(15,9223372036854775807),
        (16,9223372036854775808.0),(17,-1e999),(18,1e999),
        (19,'alpha'),(20,'ALPHA'),(21,'alpha '),(22,''),(23,'1'),
        (24,X''),(25,X'0000'),(26,X'ff'),
        (27,replace(hex(zeroblob(700)),'00','Ab')),
        (28,replace(hex(zeroblob(700)),'00','ab')),(29,NULL);
        CREATE INDEX binary_values ON t(value COLLATE BINARY);
        CREATE INDEX nocase_values ON t(value COLLATE NOCASE);
        CREATE INDEX rtrim_values ON t(value COLLATE RTRIM);";
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(setup).unwrap();
    for sql in [
        "SELECT id AS row FROM t INDEXED BY binary_values ORDER BY value COLLATE BINARY,id",
        "SELECT id AS row FROM t INDEXED BY nocase_values ORDER BY value COLLATE NOCASE DESC,id DESC",
        "SELECT id AS row FROM t INDEXED BY rtrim_values ORDER BY value COLLATE RTRIM,id",
        "SELECT id AS row FROM t INDEXED BY binary_values WHERE value>=9007199254740993 ORDER BY value,id",
        "SELECT id AS row FROM t INDEXED BY binary_values WHERE value=1 ORDER BY id",
        "SELECT id AS row FROM t INDEXED BY nocase_values WHERE value='ALPHA' COLLATE NOCASE ORDER BY id",
        "SELECT id AS row FROM t INDEXED BY rtrim_values WHERE value='alpha' COLLATE RTRIM ORDER BY id",
    ] {
        let output = std::process::Command::new(&binary).args(["--bail", "--json", ":memory:", &format!("{setup}{sql}")]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let oracle: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        let expected: Vec<Vec<Value>> = oracle.into_iter().map(|row| vec![row["row"].clone()]).collect();
        assert_eq!(query(&conn, sql), expected, "{sql}");
    }
}

#[test]
fn sql_schema_rollback_invalidates_storage_cursors_but_preserves_sorted_results() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for schema in 0..3 {
        for savepoint in [false, true] {
            for access in 0..3 {
                let namespace = 1 + schema * 6 + u8::from(savepoint) * 3 + access;
                let db = Database::new(cluster.clone(), 1, [namespace; 16]);
                db.initialize().unwrap();
                let conn = db.connect().unwrap();
                conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER); CREATE INDEX ix ON t(v); INSERT INTO t VALUES(1,10),(2,20),(3,30)").unwrap();
                conn.execute("BEGIN; UPDATE t SET v=11 WHERE id=1").unwrap();
                if schema == 2 {
                    conn.execute("CREATE TABLE other(x)").unwrap();
                }
                conn.execute("SAVEPOINT s; UPDATE t SET v=21 WHERE id=2")
                    .unwrap();
                if schema == 1 {
                    conn.execute("CREATE TABLE other(x)").unwrap();
                }
                let sql = match access {
                    0 => "SELECT id,v FROM t ORDER BY id",
                    1 => "SELECT id,v FROM t INDEXED BY ix ORDER BY v",
                    _ => "SELECT id,v FROM t ORDER BY id+0",
                };
                let mut reader = conn.prepare(sql).unwrap();
                assert!(matches!(
                    reader.step().unwrap(),
                    turso_core::StepResult::Row
                ));
                conn.execute(if savepoint {
                    "ROLLBACK TO s"
                } else {
                    "ROLLBACK"
                })
                .unwrap();
                assert_eq!(conn.get_auto_commit(), !savepoint);
                if schema != 0 && access != 2 {
                    let error = reader
                        .step()
                        .expect_err("schema rollback must trip a storage cursor");
                    assert_eq!(error.sqlite_result_code(), 4);
                    assert_eq!(error.sqlite_extended_result_code(), 516);
                } else {
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert_eq!(
                        reader.row().unwrap().get_value(0),
                        &turso_core::Value::from_i64(2)
                    );
                    assert_eq!(
                        reader.row().unwrap().get_value(1),
                        &turso_core::Value::from_i64(if access == 2 { 21 } else { 20 })
                    );
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Done
                    ));
                }
                drop(reader);
                let expected = if savepoint { 11 } else { 10 };
                assert_eq!(
                    query(&conn, "SELECT v FROM t ORDER BY id"),
                    vec![vec![json!(expected)], vec![json!(20)], vec![json!(30)]]
                );
                if savepoint {
                    conn.execute("COMMIT").unwrap();
                }
            }
        }
    }
}

#[test]
fn sql_rollback_keeps_buffered_returning_rows_without_reapplying_writes() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for schema in [false, true] {
        for savepoint in [false, true] {
            for finish in 0..3 {
                let namespace = 1 + u8::from(schema) * 6 + u8::from(savepoint) * 3 + finish;
                let db = Database::new(cluster.clone(), 1, [namespace; 16]);
                db.initialize().unwrap();
                let conn = db.connect().unwrap();
                conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER); INSERT INTO t VALUES(1,10),(2,20),(3,30); BEGIN; UPDATE t SET v=11 WHERE id=1; SAVEPOINT s").unwrap();
                if schema {
                    conn.execute("CREATE TABLE other(x)").unwrap();
                }
                let mut writer = conn
                    .prepare("UPDATE t SET v=v+1 WHERE id>=2 RETURNING id,v")
                    .unwrap();
                assert!(matches!(
                    writer.step().unwrap(),
                    turso_core::StepResult::Row
                ));
                conn.execute(if savepoint {
                    "ROLLBACK TO s"
                } else {
                    "ROLLBACK"
                })
                .unwrap();
                assert_eq!(conn.get_auto_commit(), !savepoint);
                let expected = vec![
                    vec![json!(if savepoint { 11 } else { 10 })],
                    vec![json!(20)],
                    vec![json!(30)],
                ];
                assert_eq!(query(&conn, "SELECT v FROM t ORDER BY id"), expected);
                assert_eq!(
                    conn.execute("SAVEPOINT blocked")
                        .unwrap_err()
                        .sqlite_result_code(),
                    5
                );
                if savepoint {
                    assert_eq!(conn.execute("COMMIT").unwrap_err().sqlite_result_code(), 5);
                }
                if finish == 0 {
                    assert!(matches!(
                        writer.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert_eq!(writer.row().unwrap().get::<i64>(0).unwrap(), 3);
                    assert_eq!(writer.row().unwrap().get::<i64>(1).unwrap(), 31);
                    assert!(matches!(
                        writer.step().unwrap(),
                        turso_core::StepResult::Done
                    ));
                } else if finish == 1 {
                    writer.reset().unwrap();
                }
                drop(writer);
                assert_eq!(query(&conn, "SELECT v FROM t ORDER BY id"), expected);
                assert_eq!(
                    query(&conn, "SELECT changes(),total_changes()"),
                    vec![vec![json!(2), json!(6)]]
                );
                conn.execute("UPDATE t SET v=35 WHERE id=3").unwrap();
                if savepoint {
                    conn.execute("COMMIT").unwrap();
                }
                assert_eq!(
                    query(&db.connect().unwrap(), "SELECT v FROM t WHERE id=3"),
                    vec![vec![json!(35)]]
                );
            }
        }
    }
}

#[test]
fn sql_rollback_returning_restores_trigger_effects_and_deferred_foreign_keys() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for savepoint in [false, true] {
        for prior_violation in [false, true] {
            let namespace = 1 + u8::from(savepoint) * 2 + u8::from(prior_violation);
            let db = Database::new(cluster.clone(), 1, [namespace; 16]);
            db.initialize().unwrap();
            let conn = db.connect().unwrap();
            conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(id INTEGER PRIMARY KEY); INSERT INTO p VALUES(1); CREATE TABLE c(id INTEGER PRIMARY KEY,pid INTEGER REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED); CREATE TABLE audit(id INTEGER); CREATE TRIGGER inserted AFTER INSERT ON c BEGIN INSERT INTO audit VALUES(new.id); END; BEGIN").unwrap();
            conn.execute(if prior_violation {
                "INSERT INTO c VALUES(1,77)"
            } else {
                "INSERT INTO c VALUES(1,1)"
            })
            .unwrap();
            conn.execute("SAVEPOINT s").unwrap();
            let mut writer = conn
                .prepare("INSERT INTO c VALUES(2,99),(3,100) RETURNING id")
                .unwrap();
            assert!(matches!(
                writer.step().unwrap(),
                turso_core::StepResult::Row
            ));
            conn.execute(if savepoint {
                "ROLLBACK TO s"
            } else {
                "ROLLBACK"
            })
            .unwrap();
            drop(writer);
            if savepoint {
                if prior_violation {
                    assert_eq!(conn.execute("COMMIT").unwrap_err().sqlite_result_code(), 19);
                    assert!(!conn.get_auto_commit());
                    conn.execute("INSERT INTO p VALUES(77)").unwrap();
                }
                conn.execute("COMMIT").unwrap();
            }
            let expected = vec![vec![json!(i64::from(savepoint))]];
            assert_eq!(
                query(&db.connect().unwrap(), "SELECT count(*) FROM c"),
                expected
            );
            assert_eq!(
                query(&db.connect().unwrap(), "SELECT count(*) FROM audit"),
                expected
            );
        }
    }
}

#[test]
fn sql_connection_interrupt_matches_sqlite_for_reader_writer_and_finalize() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for manual in [false, true] {
        for write in [false, true] {
            for finish in 0..3 {
                let namespace = 1 + u8::from(manual) * 6 + u8::from(write) * 3 + finish;
                let db = Database::new(cluster.clone(), 1, [namespace; 16]);
                db.initialize().unwrap();
                let conn = db.connect().unwrap();
                conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER); INSERT INTO t VALUES(1,10),(2,20),(3,30)").unwrap();
                if manual {
                    conn.execute("BEGIN; INSERT INTO t VALUES(99,99); SAVEPOINT s")
                        .unwrap();
                }
                let mut stmt = conn
                    .prepare(if write {
                        "UPDATE t SET v=v+1 WHERE id<99 RETURNING id"
                    } else {
                        "SELECT id FROM t ORDER BY id"
                    })
                    .unwrap();
                assert!(matches!(stmt.step().unwrap(), turso_core::StepResult::Row));
                conn.interrupt();
                if finish == 0 {
                    assert!(matches!(
                        stmt.step().unwrap(),
                        turso_core::StepResult::Interrupt
                    ));
                } else if finish == 1 {
                    stmt.reset().unwrap();
                }
                drop(stmt);
                let rollback = write && finish == 0;
                assert_eq!(conn.get_auto_commit(), !manual || rollback);
                let earlier = i64::from(manual && !rollback);
                let kept = i64::from(write && finish != 0);
                let changes = if rollback {
                    0
                } else if write {
                    3
                } else if manual {
                    1
                } else {
                    3
                };
                let expected = vec![vec![
                    json!(3 + earlier),
                    json!(60 + 99 * earlier + 3 * kept),
                    json!(changes),
                    json!(3 + i64::from(manual) + 3 * kept),
                ]];
                assert_eq!(
                    query(
                        &conn,
                        "SELECT count(*),sum(v),changes(),total_changes() FROM t"
                    ),
                    expected
                );
                if manual {
                    if rollback {
                        let error = conn.execute("RELEASE s").unwrap_err();
                        assert!(error.to_string().contains("no such savepoint"), "{error}");
                    } else {
                        conn.execute("RELEASE s").unwrap();
                    }
                }
                if !conn.get_auto_commit() {
                    conn.execute("COMMIT").unwrap();
                }
                conn.interrupt();
                conn.execute("INSERT INTO t VALUES(100,100)").unwrap();
            }
        }
    }
}

#[test]
fn sql_interrupt_old_returning_writer_rolls_back_a_new_explicit_transaction() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN")
        .unwrap();
    let mut writer = conn
        .prepare("INSERT INTO t VALUES(1),(2) RETURNING id")
        .unwrap();
    assert!(matches!(
        writer.step().unwrap(),
        turso_core::StepResult::Row
    ));
    conn.execute("ROLLBACK; BEGIN").unwrap();
    conn.interrupt();
    assert!(matches!(
        writer.step().unwrap(),
        turso_core::StepResult::Interrupt
    ));
    drop(writer);
    assert!(conn.get_auto_commit());
    assert!(query(&conn, "SELECT id FROM t").is_empty());
    conn.execute("INSERT INTO t VALUES(3)").unwrap();
}

#[test]
fn sql_progress_interrupt_preserves_read_transactions_and_aborts_writes() {
    for write in [false, true] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(
            "CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN; INSERT INTO t VALUES(1); SAVEPOINT s",
        )
        .unwrap();
        let mut stmt = conn
            .prepare(if write {
                "INSERT INTO t VALUES(2)"
            } else {
                "SELECT id FROM t"
            })
            .unwrap();
        conn.set_progress_handler(1, Some(Box::new(|| true)));
        let error = stmt.run_with_row_callback(|_| Ok(())).unwrap_err();
        assert_eq!(error.sqlite_result_code(), 9);
        conn.set_progress_handler(0, None);
        drop(stmt);
        assert_eq!(conn.get_auto_commit(), write);
        assert_eq!(
            query(&conn, "SELECT count(*) FROM t"),
            vec![vec![json!(i64::from(!write))]]
        );
        if !write {
            conn.execute("COMMIT").unwrap();
        }
        conn.execute("INSERT INTO t VALUES(3)").unwrap();
    }
}

#[test]
fn sql_row_getters_reject_invalid_indices_without_changing_statement_progress() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES(1,'one'),(2,'two')",
    )
    .unwrap();
    let mut stmt = conn.prepare("SELECT id,v FROM t ORDER BY id").unwrap();
    for (id, value) in [(1, "one"), (2, "two")] {
        assert!(matches!(stmt.step().unwrap(), turso_core::StepResult::Row));
        let row = stmt.row().unwrap();
        assert_eq!(row.len(), 2);
        for idx in [2, 3, usize::MAX] {
            assert!(matches!(
                row.get::<i64>(idx),
                Err(turso_core::LimboError::InvalidArgument(_))
            ));
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row.get_value(idx)))
                    .is_err()
            );
        }
        assert_eq!(row.get::<i64>(0).unwrap(), id);
        assert_eq!(row.get::<String>(1).unwrap(), value);
    }
    assert!(matches!(stmt.step().unwrap(), turso_core::StepResult::Done));
    drop(stmt);
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

fn assert_clean(conn: &Connection) {
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            query(conn, &format!("PRAGMA {pragma}")),
            vec![vec![json!("ok")]]
        );
    }
}

#[path = "support/temp.rs"]
mod temp;

#[path = "support/temp_journal.rs"]
mod temp_journal;

#[path = "support/page_size.rs"]
mod page_size;

#[path = "support/schema_rename.rs"]
mod schema_rename;

#[path = "support/catalog_names.rs"]
mod catalog_names;

#[cfg(feature = "test-hooks")]
#[path = "support/blob.rs"]
mod blob;

#[path = "support/raw_json.rs"]
mod raw_json;

fn record_database() -> Database {
    database()
}

fn integers(conn: &Connection, sql: &str) -> Vec<Vec<i64>> {
    query(conn, sql)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|value| value.as_i64().expect("integer result"))
                .collect()
        })
        .collect()
}

#[path = "support/large_records.rs"]
mod large_records;

#[path = "support/record_restart.rs"]
mod record_restart;

#[path = "support/auto_vacuum_native.rs"]
mod auto_vacuum_native;

#[path = "support/vacuum_native.rs"]
mod vacuum_native;

#[path = "support/vacuum_into_native.rs"]
mod vacuum_into;

#[path = "support/reader_exclusion.rs"]
mod reader_exclusion;

#[test]
fn rollback_catalog_reader_exclusion() {
    let backend = Arc::new(support::Cluster::new_sql());
    reader_exclusion::rollback_readers(Database::new(backend, 1, [7; 16]));
}

#[test]
fn journal_wait_cancellation() {
    let backend = Arc::new(support::Cluster::new_sql());
    reader_exclusion::journal_wait_cancellation(Database::new(backend, 1, [7; 16]));
}
