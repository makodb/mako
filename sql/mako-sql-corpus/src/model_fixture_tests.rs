use super::*;
use rusqlite::Connection as Sqlite;
use sqltest::parser::ast::DatabaseLocation;
use std::path::Path;

fn config(path: &Path, readonly: bool) -> DatabaseConfig {
    DatabaseConfig {
        location: DatabaseLocation::Path(path.into()),
        readonly,
    }
}
async fn rows(db: &mut dyn DatabaseInstance, sql: &str) -> Vec<Vec<String>> {
    let result = db.execute(sql).await.unwrap();
    assert!(result.error.is_none(), "{sql}: {result:?}");
    result.rows
}
fn source_files(path: &Path) -> (Vec<u8>, Vec<u8>) {
    let wal = path.with_extension("sqlite-wal");
    (std::fs::read(path).unwrap(), std::fs::read(wal).unwrap())
}

#[tokio::test]
async fn wal_fixture_preserves_data_and_isolates_each_case() {
    let model = Model::new(Duration::from_secs(30));
    std::fs::create_dir_all(&model.directory).unwrap();
    let path = model.directory.join("seed.sqlite");
    let source = Sqlite::open(&path).unwrap();
    source
        .execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
         CREATE TABLE t(id INT PRIMARY KEY,v TEXT,b BLOB);
         CREATE INDEX by_v ON t(v);
         INSERT INTO t(rowid,id,v,b) VALUES(-9,7,CAST(x'80FF' AS TEXT),x'00FF'),
             (17,8,'雪',x''),(18,9,CAST(x'610062' AS TEXT),NULL);
         CREATE TABLE audit(id);
         CREATE TRIGGER added AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(new.id); END;
         CREATE VIEW v AS SELECT id,hex(v) AS value FROM t;
         CREATE TABLE aut(id INTEGER PRIMARY KEY AUTOINCREMENT);
         INSERT INTO aut VALUES(900); DELETE FROM aut;
         PRAGMA user_version=19; PRAGMA application_id=123; PRAGMA schema_version=91;",
        )
        .unwrap();
    let original = source_files(&path);
    assert!(original.1.len() > 32);
    let mut first = model.create_database(&config(&path, false)).await.unwrap();
    let mut second = model.create_database(&config(&path, false)).await.unwrap();
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT rowid,id,hex(v),typeof(b),hex(b) FROM t ORDER BY rowid"
        )
        .await,
        [
            vec!["-9", "7", "80FF", "blob", "00FF"],
            vec!["17", "8", "E99BAA", "blob", ""],
            vec!["18", "9", "610062", "null", ""]
        ]
    );
    assert_eq!(rows(first.as_mut(), "SELECT id FROM t INDEXED BY by_v WHERE v=CAST(x'80FF' AS TEXT); SELECT value FROM v WHERE id=8; SELECT count(*) FROM audit").await,
        [vec!["7"], vec!["E99BAA"], vec!["0"]]);
    assert_eq!(rows(first.as_mut(), "PRAGMA user_version; PRAGMA application_id; PRAGMA schema_version; PRAGMA journal_mode").await,
        [vec!["19"], vec!["123"], vec!["91"], vec!["wal"]]);
    first
        .execute_setup("BEGIN; UPDATE t SET v='first' WHERE id=7")
        .await
        .unwrap();
    second
        .execute_setup("UPDATE t SET v='second' WHERE id=7")
        .await
        .unwrap();
    first
        .execute_setup("COMMIT; INSERT INTO aut DEFAULT VALUES")
        .await
        .unwrap();
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT v FROM t WHERE id=7; SELECT id FROM aut"
        )
        .await,
        [vec!["first"], vec!["901"]]
    );
    assert_eq!(
        rows(
            second.as_mut(),
            "SELECT v FROM t WHERE id=7; SELECT count(*) FROM aut"
        )
        .await,
        [vec!["second"], vec!["0"]]
    );
    first
        .execute_setup("BEGIN; ALTER TABLE t ADD COLUMN extra; ROLLBACK")
        .await
        .unwrap();
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT count(*) FROM pragma_table_info('t')"
        )
        .await,
        [vec!["3"]]
    );
    first.close().await.unwrap();
    second.close().await.unwrap();
    let mut reader = model.create_database(&config(&path, true)).await.unwrap();
    assert_eq!(
        rows(
            reader.as_mut(),
            "SELECT hex(v) FROM t WHERE id=7; SELECT count(*) FROM aut"
        )
        .await,
        [vec!["80FF"], vec!["0"]]
    );
    reader.execute_setup("PRAGMA query_only=OFF").await.unwrap();
    assert!(reader.execute("DELETE FROM t").await.unwrap().is_error());
    reader
        .execute_setup("CREATE TEMP TABLE scratch(v); INSERT INTO scratch VALUES(11)")
        .await
        .unwrap();
    assert_eq!(
        rows(reader.as_mut(), "SELECT v FROM scratch").await,
        [vec!["11"]]
    );
    reader.close().await.unwrap();
    assert_eq!(source_files(&path), original);
    let templates = std::fs::read_dir(&model.directory)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("fixture-")
        })
        .count();
    assert_eq!(
        templates, 1,
        "all cases reuse one immutable imported template"
    );
    // Native readonly cases keep sharing the original template in one provider.
    // Check that branch through the same KV contract without starting a server.
    let mut namespaces = Vec::new();
    for _ in 0..2 {
        let mut log = Vec::new();
        let namespace = model
            .fixtures
            .prepare(
                &fixtures::Provider {
                    backend: model.template_backend.clone(),
                    directory: &model.directory,
                    next: &model.next,
                },
                &path,
                fixtures::Destination {
                    backend: model.template_backend.clone(),
                    id: fixtures::allocate_id(&model.next).unwrap(),
                    readonly: true,
                },
                &mut log,
            )
            .unwrap();
        let record: serde_json::Value = serde_json::from_slice(&log).unwrap();
        assert_eq!(record["shared_readonly"], true);
        assert_eq!(record["copied_objects"], 0);
        namespaces.push(namespace);
    }
    assert_eq!(namespaces[0], namespaces[1]);
    source
        .execute("UPDATE t SET v='changed source' WHERE id=7", [])
        .unwrap();
    assert!(matches!(model.create_database(&config(&path, false)).await,
        Err(BackendError::CreateDatabase(message)) if message.contains("changed")));
}

#[tokio::test]
async fn default_fixture_names_preserve_rowid_aliases() {
    let mut model = Model::new(Duration::from_secs(30));
    std::fs::create_dir_all(&model.directory).unwrap();
    model.fixtures = fixtures::Cache::new(Some(model.directory.clone()));
    for (name, kind, location, expected_rowid) in [
        ("database.db", "INTEGER", DatabaseLocation::Default, "7"),
        (
            "database-no-rowidalias.db",
            "INT",
            DatabaseLocation::DefaultNoRowidAlias,
            "1",
        ),
    ] {
        let source = Sqlite::open(model.directory.join(name)).unwrap();
        source.execute_batch(&format!("PRAGMA journal_mode=WAL; CREATE TABLE t(id {kind} PRIMARY KEY); INSERT INTO t VALUES(7)")).unwrap();
        drop(source);
        let mut db = model
            .create_database(&DatabaseConfig {
                location,
                readonly: false,
            })
            .await
            .unwrap();
        assert_eq!(
            rows(db.as_mut(), "SELECT rowid,id FROM t").await,
            [vec![expected_rowid, "7"]]
        );
        db.close().await.unwrap();
    }
}

#[tokio::test]
async fn rollback_fixture_preserves_journal_mode_and_isolates_writes() {
    let model = Model::new(Duration::from_secs(30));
    std::fs::create_dir_all(&model.directory).unwrap();
    let path = model.directory.join("rollback.sqlite");
    let source = Sqlite::open(&path).unwrap();
    source
        .execute_batch(
            "PRAGMA journal_mode=DELETE; CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT UNIQUE);
         INSERT INTO t VALUES(1,'old')",
        )
        .unwrap();
    drop(source);
    let original = std::fs::read(&path).unwrap();
    let mut first = model.create_database(&config(&path, false)).await.unwrap();
    let query = "SELECT v FROM t WHERE id=1";
    assert_eq!(
        rows(first.as_mut(), "PRAGMA journal_mode").await,
        [vec!["delete"]]
    );
    first
        .execute_setup("BEGIN EXCLUSIVE; UPDATE t SET v='discarded'; ROLLBACK")
        .await
        .unwrap();
    assert_eq!(rows(first.as_mut(), query).await, [vec!["old"]]);
    first
        .execute_setup("BEGIN IMMEDIATE; UPDATE t SET v='new'; COMMIT")
        .await
        .unwrap();
    assert_eq!(rows(first.as_mut(), query).await, [vec!["new"]]);
    first.close().await.unwrap();
    let mut second = model.create_database(&config(&path, false)).await.unwrap();
    assert_eq!(rows(second.as_mut(), query).await, [vec!["old"]]);
    second.close().await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!path.with_extension("sqlite-wal").exists());
}

#[tokio::test]
async fn unsupported_or_corrupt_fixtures_are_framework_errors() {
    let model = Model::new(Duration::from_secs(30));
    std::fs::create_dir_all(&model.directory).unwrap();
    let corrupt = model.directory.join("corrupt.sqlite");
    std::fs::write(&corrupt, b"not a SQLite file").unwrap();
    assert!(matches!(
        model.create_database(&config(&corrupt, false)).await,
        Err(BackendError::CreateDatabase(_))
    ));
    let path = model.directory.join("without-rowid.sqlite");
    let source = Sqlite::open(&path).unwrap();
    source
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(id INT PRIMARY KEY) WITHOUT ROWID")
        .unwrap();
    drop(source);
    let original = std::fs::read(&path).unwrap();
    let error = model
        .create_database(&config(&path, false))
        .await
        .err()
        .expect("unsupported fixture must fail")
        .to_string();
    assert!(error.contains("WITHOUT ROWID"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), original);
}
