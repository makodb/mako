use super::*;
use mako_kv::{Backend, Bound};
use sqltest::parser::ast::DatabaseLocation;

#[test]
fn expired_deadline_preserves_original_uncertain_outcome() {
    let id = mako_kv::TransactionId {
        coordinator: 7,
        worker: 3,
        incarnation: 17,
        attempt: 29,
    };
    for kind in [ErrorKind::UnknownCommit, ErrorKind::CommittedFailure] {
        let storage = mako_kv::Error::new(kind, "completion reply lost").with_transaction(id);
        let expected = storage.to_string();
        let actual = framework_error(
            Some(storage),
            Duration::from_secs(2),
            Duration::from_secs(1),
        );
        assert!(matches!(actual, Some(BackendError::Execute(message)) if message == expected));
    }
    assert!(matches!(
        framework_error(None, Duration::from_secs(2), Duration::from_secs(1)),
        Some(BackendError::Timeout(_))
    ));
}

// One native runtime per process. Exercise the runner's contract through
// DatabaseInstance, including cleanup and evidence of real KV objects.
#[tokio::test]
async fn corpus_databases_use_mako_and_isolate_state() {
    let backend = Mako::in_directory(
        std::env::temp_dir().join("mako-sql-corpus-tests"),
        Duration::from_secs(30),
        None,
    )
    .unwrap();
    let config = DatabaseConfig {
        location: DatabaseLocation::Memory,
        readonly: false,
    };
    let mut first = backend.create_database(&config).await.unwrap();
    let result = first
        .execute(
            "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT UNIQUE); \
         INSERT INTO t VALUES(1,'kept'); \
         SELECT NULL, 42, 1.5, 'text', x'61ff', char(0)||'tail';",
        )
        .await
        .unwrap();
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(
        result.rows,
        vec![vec!["", "42", "1.5", "text", "a\u{fffd}", "\0tail"]]
    );

    let mut second = backend.create_database(&config).await.unwrap();
    assert!(second.execute("SELECT * FROM t").await.unwrap().is_error());
    second
        .execute_setup("CREATE TABLE t(v); INSERT INTO t VALUES('independent')")
        .await
        .unwrap();
    assert_eq!(
        second.execute("SELECT v FROM t").await.unwrap().rows,
        vec![vec!["independent"]]
    );

    first
        .execute_setup("BEGIN; INSERT INTO t VALUES(2,'private')")
        .await
        .unwrap();
    assert!(first
        .execute("INSERT INTO t VALUES(3,'kept')")
        .await
        .unwrap()
        .is_error());
    assert_eq!(
        first.execute("SELECT count(*) FROM t").await.unwrap().rows,
        vec![vec!["2"]]
    );
    assert!(first.close().await.unwrap().path.is_none());
    let reopened = Database::new(backend.runtime.clone(), 1, namespace(1))
        .connect()
        .unwrap();
    let mut statement = reopened.prepare("SELECT id,v FROM t ORDER BY id").unwrap();
    let row = statement
        .run_one_step_blocking(|| Ok(()), || Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!(
        row.get_values()
            .map(value)
            .collect::<Result<Vec<_>, _>>()
            .unwrap(),
        vec!["1", "kept"]
    );
    assert!(statement
        .run_one_step_blocking(|| Ok(()), || Ok(()))
        .unwrap()
        .is_none());
    drop(statement);
    drop(reopened);
    assert!(second.close().await.unwrap().path.is_none());

    let mut physical = backend.runtime.begin_sql(1).unwrap();
    let rows = physical
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 4096)
        .unwrap();
    assert!(!rows.is_empty());
    let mut prefixes = HashSet::new();
    for row in rows {
        assert!(row.key.starts_with(b"MKSQL\x01"));
        prefixes.insert(row.key[6..22].to_vec());
    }
    assert_eq!(
        prefixes,
        HashSet::from([namespace(1).to_vec(), namespace(2).to_vec()])
    );
    physical.rollback().unwrap();
    let mut raw = backend.runtime.begin().unwrap();
    assert_eq!(
        raw.get(1, b"object").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    raw.rollback().unwrap();

    for config in [DatabaseConfig {
        location: DatabaseLocation::Default,
        readonly: false,
    }] {
        assert!(matches!(
            backend.create_database(&config).await,
            Err(BackendError::NotAvailable(_))
        ));
    }

    let missing = backend.directory.join("missing.sqlite");
    assert!(matches!(
        backend
            .create_database(&DatabaseConfig {
                location: DatabaseLocation::Path(missing.clone()),
                readonly: false
            })
            .await,
        Err(BackendError::CreateDatabase(_))
    ));
    assert!(!missing.exists());

    let timed = backend
        .create_database(&DatabaseConfig {
            location: DatabaseLocation::TempFile,
            readonly: false,
        })
        .await
        .unwrap();
    // A zero duration must produce a framework failure even for valid SQL;
    // expected SQL-error tests must not absorb infrastructure timeouts.
    drop(timed.close().await.unwrap());
    let connection = Database::new(backend.runtime.clone(), 1, namespace(3))
        .connect()
        .unwrap();
    let mut timed = Instance {
        connection,
        log: Box::new(File::create(backend.directory.join("timeout.jsonl")).unwrap()),
        timeout: Duration::ZERO,
    };
    assert!(matches!(
        timed.execute("SELECT 1").await,
        Err(BackendError::Timeout(_))
    ));
    Box::new(timed).close().await.unwrap();

    for location in [DatabaseLocation::Memory, DatabaseLocation::TempFile] {
        let mut readonly = backend
            .create_database(&DatabaseConfig {
                location,
                readonly: true,
            })
            .await
            .unwrap();
        assert_eq!(
            readonly.execute("SELECT 42").await.unwrap().rows,
            vec![vec!["42"]]
        );
        readonly
            .execute_setup("PRAGMA query_only=ON; PRAGMA query_only=OFF; BEGIN IMMEDIATE")
            .await
            .unwrap();
        let refused = readonly.execute("CREATE TABLE rejected(v)").await.unwrap();
        assert!(
            refused
                .error
                .as_deref()
                .is_some_and(|error| error.contains("readonly")),
            "{refused:?}"
        );
        assert_eq!(
            readonly
                .execute("SELECT count(*) FROM sqlite_schema")
                .await
                .unwrap()
                .rows,
            vec![vec!["0"]]
        );
        readonly.execute_setup("ROLLBACK").await.unwrap();
        assert!(readonly.close().await.unwrap().path.is_none());
    }
    super::fixtures::tests::exercise(&backend).await;
}
