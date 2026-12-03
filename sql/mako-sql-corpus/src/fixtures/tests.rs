use super::*;
use rusqlite::{params, Connection as Sqlite};
use sqltest::{backends::DatabaseInstance, parser::ast::DatabaseConfig, SqlBackend};

async fn rows(db: &mut dyn DatabaseInstance, sql: &str) -> Vec<Vec<String>> {
    let result = db.execute(sql).await.unwrap();
    assert!(result.error.is_none(), "{sql}: {result:?}");
    result.rows
}
fn config(path: &Path, readonly: bool) -> DatabaseConfig {
    DatabaseConfig {
        location: DatabaseLocation::Path(path.to_path_buf()),
        readonly,
    }
}
// Extend the existing process-owned native runner test; do not start a second
// Mako runtime in this process. Keep SQLite's WAL writer open and idle so the
// source rows are absent from its main file when the importer captures them.
pub(crate) async fn exercise(backend: &Mako) {
    let path = backend.directory.join("seed.sqlite");
    let source = Sqlite::open(&path).unwrap();
    source
        .execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        CREATE TABLE t(id INT PRIMARY KEY,n REAL,v TEXT,b BLOB);
        CREATE INDEX t_v ON t(v,n);
        CREATE TABLE aut(id INTEGER PRIMARY KEY AUTOINCREMENT,v);
        INSERT INTO aut(id,v) VALUES(900,'removed'); DELETE FROM aut;
        CREATE TABLE audit(id);
        CREATE TABLE g(a INTEGER,b INTEGER AS(a*2) VIRTUAL);
        INSERT INTO g VALUES(4);
        CREATE TABLE shadow(rowid TEXT,_rowid_ TEXT,v);
        INSERT INTO shadow(oid,rowid,_rowid_,v) VALUES(22,'visible','also visible','kept');
        PRAGMA user_version=19; PRAGMA application_id=123;",
        )
        .unwrap();
    source
        .execute(
            "INSERT INTO t(rowid,id,n,v,b) VALUES(?1,?2,?3,?4,?5)",
            params![-9, 7, 1.25, "ab\0c", vec![0u8, 255, 128, 1]],
        )
        .unwrap();
    source
        .execute(
            "INSERT INTO t(rowid,id,n,v,b) VALUES(?1,?2,?3,?4,?5)",
            params![17, 8, 2.5, "雪", Vec::<u8>::new()],
        )
        .unwrap();
    source
        .execute("INSERT INTO t(rowid,id) VALUES(?1,9)", [i64::MIN])
        .unwrap();
    source
        .execute_batch(
            "CREATE VIEW v_t AS SELECT id,v FROM t;
        CREATE TRIGGER t_added AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(new.id); END;",
        )
        .unwrap();
    source.execute_batch("CREATE TABLE bulkseed(id INTEGER PRIMARY KEY,v TEXT); CREATE TABLE big(id INTEGER PRIMARY KEY,b BLOB); BEGIN").unwrap();
    for i in 0..600 {
        source
            .execute(
                "INSERT INTO bulkseed VALUES(?1,?2)",
                params![i, format!("row-{i}")],
            )
            .unwrap();
    }
    for i in 0..14 {
        source
            .execute(
                "INSERT INTO big VALUES(?1,?2)",
                params![i, vec![i as u8; 300_000]],
            )
            .unwrap();
    }
    source.execute_batch("COMMIT").unwrap();
    assert!(std::fs::metadata(wal_path(&path)).unwrap().len() > 32);
    let original = Fingerprint::read(&path).unwrap();
    let mut first = backend
        .create_database(&config(&path, false))
        .await
        .unwrap();
    let mut second = backend
        .create_database(&config(&path, false))
        .await
        .unwrap();
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT rowid,id,typeof(n),hex(CAST(v AS BLOB)),hex(b) FROM t ORDER BY rowid"
        )
        .await,
        vec![
            vec![
                i64::MIN.to_string(),
                "9".into(),
                "null".into(),
                "".into(),
                "".into()
            ],
            vec![
                "-9".into(),
                "7".into(),
                "real".into(),
                "61620063".into(),
                "00FF8001".into()
            ],
            vec![
                "17".into(),
                "8".into(),
                "real".into(),
                "E99BAA".into(),
                "".into()
            ]
        ]
    );
    assert_eq!(
        rows(first.as_mut(), "SELECT v FROM v_t WHERE id=7").await,
        vec![vec!["ab\0c"]]
    );
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT typeof(b),length(b) FROM t WHERE id=8"
        )
        .await,
        vec![vec!["blob", "0"]]
    );
    assert_eq!(
        rows(first.as_mut(), "SELECT count(*) FROM audit").await,
        vec![vec!["0"]]
    );
    assert_eq!(
        rows(first.as_mut(), "SELECT a,b FROM g").await,
        vec![vec!["4", "8"]]
    );
    assert_eq!(
        rows(first.as_mut(), "SELECT oid,rowid,_rowid_,v FROM shadow").await,
        vec![vec!["22", "visible", "also visible", "kept"]]
    );
    assert_eq!(
        rows(first.as_mut(), "PRAGMA user_version; PRAGMA application_id").await,
        vec![vec!["19"], vec!["123"]]
    );
    assert_eq!(
        rows(
            first.as_mut(),
            "INSERT INTO aut(v) VALUES('new'); SELECT id FROM aut"
        )
        .await,
        vec![vec!["901"]]
    );
    assert_eq!(
        rows(first.as_mut(), "SELECT count(*) FROM bulkseed").await,
        vec![vec!["600"]]
    );
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT v FROM bulkseed WHERE id IN(0,127,128,255,256,599) ORDER BY id"
        )
        .await,
        vec![
            vec!["row-0"],
            vec!["row-127"],
            vec!["row-128"],
            vec!["row-255"],
            vec!["row-256"],
            vec!["row-599"]
        ]
    );
    assert_eq!(rows(second.as_mut(),"SELECT count(*),sum(length(b)),sum(hex(b)=replace(hex(zeroblob(300000)),'00',printf('%02X',id))) FROM big").await,
        vec![vec!["14","4200000","14"]]);
    first
        .execute_setup("DELETE FROM t WHERE id=7")
        .await
        .unwrap();
    let values = (100..140)
        .map(|n| format!("({n},2.5,'bulk',NULL)"))
        .collect::<Vec<_>>()
        .join(",");
    first.execute_setup(&format!("INSERT INTO t(id,n,v,b) VALUES {values}; DROP INDEX t_v; CREATE INDEX t_v ON t(v DESC,n)")).await.unwrap();
    assert_eq!(
        rows(
            first.as_mut(),
            "SELECT count(*) FROM t INDEXED BY t_v WHERE v='bulk'; SELECT count(*) FROM audit"
        )
        .await,
        vec![vec!["40"], vec!["40"]]
    );
    first
        .execute_setup("DROP TABLE t; CREATE TABLE t(x); INSERT INTO t VALUES(1)")
        .await
        .unwrap();
    assert_eq!(rows(second.as_mut(),"SELECT count(*) FROM t INDEXED BY t_v; SELECT count(*) FROM audit; SELECT seq FROM sqlite_sequence WHERE name='aut'").await,vec![vec!["3"],vec!["0"],vec!["900"]]);
    first.close().await.unwrap();
    second.close().await.unwrap();
    let mut readonly = backend.create_database(&config(&path, true)).await.unwrap();
    assert_eq!(
        rows(readonly.as_mut(), "SELECT count(*) FROM t INDEXED BY t_v").await,
        vec![vec!["3"]]
    );
    readonly
        .execute_setup("PRAGMA query_only=OFF")
        .await
        .unwrap();
    for sql in [
        "DELETE FROM t",
        "CREATE TABLE forbidden(v)",
        "PRAGMA user_version=99",
        "PRAGMA schema_version=99",
    ] {
        assert!(
            readonly
                .execute(sql)
                .await
                .unwrap()
                .error
                .unwrap()
                .contains("readonly"),
            "{sql}"
        );
    }
    let mut other_reader = backend.create_database(&config(&path, true)).await.unwrap();
    readonly
        .execute_setup("CREATE TEMP TABLE scratch(v); INSERT INTO scratch VALUES(11)")
        .await
        .unwrap();
    other_reader
        .execute_setup("CREATE TEMP TABLE scratch(v); INSERT INTO scratch VALUES(22)")
        .await
        .unwrap();
    readonly
        .execute_setup("BEGIN; INSERT INTO scratch VALUES(33)")
        .await
        .unwrap();
    assert_eq!(
        rows(readonly.as_mut(), "SELECT v FROM scratch ORDER BY v").await,
        vec![vec!["11"], vec!["33"]]
    );
    assert_eq!(
        rows(other_reader.as_mut(), "SELECT v FROM scratch").await,
        vec![vec!["22"]]
    );
    other_reader.execute_setup("BEGIN").await.unwrap();
    assert_eq!(
        rows(other_reader.as_mut(), "SELECT n FROM t WHERE id=7").await,
        vec![vec!["1.25"]]
    );
    let mut writer = backend
        .create_database(&config(&path, false))
        .await
        .unwrap();
    writer
        .execute_setup("UPDATE t SET n=42 WHERE id=7; CREATE TABLE private(v)")
        .await
        .unwrap();
    assert_eq!(
        rows(writer.as_mut(), "SELECT n FROM t WHERE id=7").await,
        vec![vec!["42.0"]]
    );
    for reader in [&mut readonly, &mut other_reader] {
        assert_eq!(
            rows(reader.as_mut(), "SELECT n FROM t WHERE id=7").await,
            vec![vec!["1.25"]]
        );
        assert!(reader
            .execute("SELECT * FROM private")
            .await
            .unwrap()
            .is_error());
    }
    writer.close().await.unwrap();
    readonly
        .execute_setup("ROLLBACK; PRAGMA query_only=ON")
        .await
        .unwrap();
    assert_eq!(
        rows(readonly.as_mut(), "SELECT v FROM scratch").await,
        vec![vec!["11"]]
    );
    other_reader
        .execute_setup("INSERT INTO scratch VALUES(44); COMMIT")
        .await
        .unwrap();
    readonly.close().await.unwrap();
    assert_eq!(
        rows(other_reader.as_mut(), "SELECT v FROM scratch ORDER BY v").await,
        vec![vec!["22"], vec!["44"]]
    );
    other_reader.close().await.unwrap();
    assert_eq!(Fingerprint::read(&path).unwrap(), original);
    let templates: Vec<_> = backend
        .fixtures
        .entries
        .lock()
        .unwrap()
        .paths
        .values()
        .cloned()
        .collect();
    assert_eq!(templates.len(), 1);
    for cached in templates {
        let current =
            template::Template::capture(backend.runtime.as_ref(), namespace(cached.id)).unwrap();
        assert!(cached.template.same_objects(&current));
    }
    page_size_imports(backend).await;
    source.execute("UPDATE t SET n=9 WHERE id=7", []).unwrap();
    let changed = backend.create_database(&config(&path, false)).await;
    assert!(
        matches!(changed,Err(BackendError::CreateDatabase(message)) if message.contains("changed"))
    );
    drop(source);

    // Fixture setup has a different DDL history from its source. Preserve the
    // source cookie and then let ordinary DDL and rollback manage it.
    for value in [91i64, 0, -1, i64::from(i32::MAX), i64::from(i32::MIN)] {
        let path = backend.directory.join(format!("cookie-{value}.sqlite"));
        let source = Sqlite::open(&path).unwrap();
        source
            .execute_batch(&format!(
                "CREATE TABLE t(v); INSERT INTO t VALUES(7); PRAGMA schema_version={value}"
            ))
            .unwrap();
        drop(source);
        let original = Fingerprint::read(&path).unwrap();
        let mut first = backend
            .create_database(&config(&path, false))
            .await
            .unwrap();
        assert_eq!(
            rows(first.as_mut(), "PRAGMA schema_version").await,
            vec![vec![value.to_string()]]
        );
        first
            .execute_setup("BEGIN; CREATE TABLE u(v)")
            .await
            .unwrap();
        assert_eq!(
            rows(first.as_mut(), "PRAGMA schema_version").await,
            vec![vec![(value as i32).wrapping_add(1).to_string()]]
        );
        first.execute_setup("ROLLBACK").await.unwrap();
        assert_eq!(
            rows(first.as_mut(), "PRAGMA schema_version").await,
            vec![vec![value.to_string()]]
        );
        assert_eq!(
            rows(first.as_mut(), "SELECT v FROM t").await,
            vec![vec!["7"]]
        );
        first.close().await.unwrap();
        let mut reopened = backend.create_database(&config(&path, true)).await.unwrap();
        assert_eq!(
            rows(reopened.as_mut(), "PRAGMA schema_version").await,
            vec![vec![value.to_string()]]
        );
        assert!(reopened
            .execute("PRAGMA schema_version=7")
            .await
            .unwrap()
            .error
            .unwrap()
            .contains("readonly"));
        reopened.close().await.unwrap();
        assert_eq!(Fingerprint::read(&path).unwrap(), original);
    }

    raw_text_fixture(backend).await;
    let corrupt = backend.directory.join("corrupt.sqlite");
    std::fs::write(&corrupt, b"not a SQLite database").unwrap();
    assert!(matches!(
        backend.create_database(&config(&corrupt, false)).await,
        Err(BackendError::CreateDatabase(_))
    ));
    for (name, sql, reason) in [
        (
            "without-rowid",
            "CREATE TABLE t(id INT PRIMARY KEY) WITHOUT ROWID",
            "WITHOUT ROWID",
        ),
        (
            "hidden-rowid",
            "CREATE TABLE t(rowid,_rowid_,oid); INSERT INTO t VALUES(1,2,3)",
            "shadows every rowid alias",
        ),
    ] {
        let path = backend.directory.join(format!("{name}.sqlite"));
        let source = Sqlite::open(&path).unwrap();
        source.execute_batch(sql).unwrap();
        drop(source);
        assert!(
            matches!(backend.create_database(&config(&path,false)).await,
            Err(BackendError::NotAvailable(message)) if message.contains(reason)),
            "fixture {name} must fail explicitly"
        );
    }
}

async fn raw_text_fixture(backend: &Mako) {
    let path = backend.directory.join("raw-text.sqlite");
    let source = Sqlite::open(&path).unwrap();
    source
        .execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
         CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT COLLATE NOCASE,b BLOB);
         INSERT INTO t VALUES
           (1,CAST(x'80FF' AS TEXT),x'80FF'),
           (2,CAST(x'610062' AS TEXT),x'610062'),
           (3,CAST(x'EDA0BD' AS TEXT),x'EDA0BD'),
           (4,'',x''),(5,'é',x'C3A9');
         CREATE INDEX by_value ON t(v);",
        )
        .unwrap();
    assert!(std::fs::metadata(wal_path(&path)).unwrap().len() > 32);
    let original = Fingerprint::read(&path).unwrap();
    let expected: Vec<Vec<String>> = [
        ["1", "text", "80FF", "80FF"],
        ["2", "text", "610062", "610062"],
        ["3", "text", "EDA0BD", "EDA0BD"],
        ["4", "text", "", ""],
        ["5", "text", "C3A9", "C3A9"],
    ]
    .into_iter()
    .map(|row| row.map(str::to_owned).to_vec())
    .collect();
    let query = "SELECT id,typeof(v),hex(v),hex(b) FROM t ORDER BY id";
    let lookup = "SELECT id,hex(v) FROM t INDEXED BY by_value WHERE v=CAST(x'80FF' AS TEXT)";
    let mut first = backend
        .create_database(&config(&path, false))
        .await
        .unwrap();
    assert_eq!(rows(first.as_mut(), query).await, expected);
    assert_eq!(rows(first.as_mut(), lookup).await, vec![vec!["1", "80FF"]]);
    // The runner exposes strings, but rejecting a string projection must leave
    // the imported bytes and connection usable through a hex projection.
    assert!(first
        .execute("SELECT v FROM t WHERE id=1")
        .await
        .unwrap()
        .is_error());
    assert_eq!(rows(first.as_mut(), query).await, expected);
    first
        .execute_setup("BEGIN; UPDATE t SET v=CAST(x'FE00' AS TEXT) WHERE id=1")
        .await
        .unwrap();
    assert!(rows(first.as_mut(), lookup).await.is_empty());
    first.execute_setup("ROLLBACK").await.unwrap();
    assert_eq!(rows(first.as_mut(), lookup).await, vec![vec!["1", "80FF"]]);
    // A writable clone must not modify the cached read-only source template.
    first
        .execute_setup("UPDATE t SET v='changed' WHERE id=1")
        .await
        .unwrap();
    first.close().await.unwrap();
    for readonly in [true, false] {
        let mut reopened = backend
            .create_database(&config(&path, readonly))
            .await
            .unwrap();
        assert_eq!(rows(reopened.as_mut(), query).await, expected);
        assert_eq!(
            rows(reopened.as_mut(), lookup).await,
            vec![vec!["1", "80FF"]]
        );
        reopened.close().await.unwrap();
    }
    assert_eq!(Fingerprint::read(&path).unwrap(), original);
}

async fn page_size_imports(backend: &Mako) {
    for (name, size, setup, materialized, populated) in [
        ("empty", 4096, "", false, false),
        ("header", 8192, "PRAGMA user_version=0", true, false),
        (
            "rows",
            512,
            "CREATE TABLE t(a); INSERT INTO t VALUES(7)",
            true,
            true,
        ),
        (
            "wal",
            65536,
            "PRAGMA journal_mode=WAL; CREATE TABLE t(a); INSERT INTO t VALUES(7)",
            true,
            true,
        ),
    ] {
        let path = backend.directory.join(format!("page-size-{name}.sqlite"));
        let source = Sqlite::open(&path).unwrap();
        source
            .execute_batch(&format!("PRAGMA page_size={size}"))
            .unwrap();
        source.execute_batch(setup).unwrap();
        let original = Fingerprint::read(&path).unwrap();
        let mut first = backend
            .create_database(&config(&path, false))
            .await
            .unwrap();
        assert_eq!(
            rows(first.as_mut(), "PRAGMA page_size").await,
            vec![vec![size.to_string()]],
            "{name}"
        );
        first.execute_setup("PRAGMA page_size=16384").await.unwrap();
        let current = if materialized { size } else { 16384 };
        assert_eq!(
            rows(first.as_mut(), "PRAGMA page_size").await,
            vec![vec![current.to_string()]],
            "{name}"
        );
        first
            .execute_setup("CREATE TEMP TABLE scratch(a)")
            .await
            .unwrap();
        assert_eq!(
            rows(first.as_mut(), "PRAGMA temp.page_size").await,
            vec![vec!["16384".to_owned()]],
            "{name}"
        );
        if populated {
            assert_eq!(
                rows(first.as_mut(), "SELECT * FROM t").await,
                vec![vec!["7"]]
            );
        }
        first.close().await.unwrap();
        let mut second = backend.create_database(&config(&path, true)).await.unwrap();
        assert_eq!(
            rows(second.as_mut(), "PRAGMA page_size").await,
            vec![vec![size.to_string()]],
            "readonly {name}"
        );
        second.close().await.unwrap();
        assert_eq!(Fingerprint::read(&path).unwrap(), original);
        drop(source);
    }
}
