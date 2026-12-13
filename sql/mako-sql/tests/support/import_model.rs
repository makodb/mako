use super::*;
use logical::{Catalog as _, ImportMetadata, RawRecord, RecordImport};
use turso_core::{Numeric, Value};

#[path = "../../../../crates/mako-kv/tests/support/memory_backend.rs"]
mod memory_backend;
use memory_backend::MemoryBackend;

fn scalar(connection: &Connection, sql: &str) -> i64 {
    let mut statement = connection.prepare(sql).unwrap();
    let mut result = None;
    statement
        .run_with_row_callback(|row| {
            let Value::Numeric(Numeric::Integer(value)) = row.get_value(0) else {
                panic!("integer result")
            };
            result = Some(*value);
            Ok(())
        })
        .unwrap();
    result.unwrap()
}

fn done<T>(result: IOResultOr<T>) -> Result<T> {
    match result? {
        IOResult::Done(value) => Ok(value),
        IOResult::IO(_) => panic!("synchronous Mako provider"),
    }
}

struct Source {
    connection: Connection,
    streams: BTreeMap<i64, Box<dyn logical::RecordStream>>,
    calls: usize,
    fail_at: Option<usize>,
}

impl Source {
    fn new(connection: Connection, destination_cookie: i64) -> (Self, ImportMetadata) {
        done(connection.session.begin(false)).unwrap();
        let mut metadata = done(connection.session.export_metadata()).unwrap();
        for (cookie, value) in &mut metadata.cookies {
            if matches!(cookie, Cookie::SchemaVersion) {
                *value = destination_cookie;
            }
        }
        let streams = metadata
            .trees
            .iter()
            .map(|tree| {
                (
                    tree.root,
                    done(connection.session.open_record_stream(tree.root, tree.index)).unwrap(),
                )
            })
            .collect();
        (
            Self {
                connection,
                streams,
                calls: 0,
                fail_at: None,
            },
            metadata,
        )
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        logical::Session::rollback(self.connection.session.as_ref(), false).unwrap();
    }
}

impl RecordImport for Source {
    fn next_record(&mut self, root: i64) -> Result<Option<RawRecord>> {
        self.calls += 1;
        if self.fail_at == Some(self.calls) {
            return Err(LimboError::InvalidArgument(
                "injected import read failure".into(),
            ));
        }
        done(
            self.streams
                .get_mut(&root)
                .expect("exported tree")
                .next_record(),
        )
    }
}

fn setup() -> (Arc<MemoryBackend>, Database, Connection, Connection) {
    let backend = Arc::new(MemoryBackend::new([1]));
    let source = Database::new(backend.clone(), 1, [81; 16]);
    let destination = Database::new(backend.clone(), 1, [82; 16]);
    source.initialize().unwrap();
    destination.initialize().unwrap();
    let source = source.connect().unwrap();
    source.execute("PRAGMA auto_vacuum=INCREMENTAL; CREATE TABLE t(v TEXT COLLATE NOCASE UNIQUE,b BLOB); INSERT INTO t(rowid,v,b) VALUES(-7,'Z',zeroblob(10000)),(10007,'a',x'00fe'); CREATE TABLE wr(k TEXT PRIMARY KEY,v INTEGER) WITHOUT ROWID; INSERT INTO wr VALUES('key',42); CREATE TABLE audit(x); CREATE TRIGGER addlog AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(new.rowid); END; PRAGMA user_version=123; PRAGMA application_id=456").unwrap();
    let target = destination.connect().unwrap();
    target.execute("CREATE TABLE old(x); INSERT INTO old VALUES(99); PRAGMA user_version=7; PRAGMA schema_version=99").unwrap();
    (backend, destination, source, target)
}

fn replace(target: &Connection, metadata: &ImportMetadata, source: &mut Source) -> Result<()> {
    match target.session.replace_contents(metadata, source)? {
        IOResult::Done(()) => Ok(()),
        _ => panic!("Mako import completes synchronously"),
    }
}

fn copy_batches(
    import: &mut dyn logical::CatalogImport,
    metadata: &ImportMetadata,
    source: &mut Source,
) {
    for tree in &metadata.trees {
        while let Some(record) = source.next_record(tree.root).unwrap() {
            done(import.push(tree.root, &record)).unwrap();
        }
        done(import.finish_tree(tree.root)).unwrap();
    }
    done(import.finish()).unwrap();
}

#[test]
fn resumed_import_blocks_publication_and_reads_until_all_trees_finish() {
    let (_, _, source, target) = setup();
    let (mut source, metadata) = Source::new(source, 100);
    target.execute("BEGIN IMMEDIATE").unwrap();
    let mut import = done(target.session.begin_import(&metadata)).unwrap();
    assert!(matches!(
        logical::Session::prepare_commit(target.session.as_ref()),
        Err(LimboError::Busy)
    ));
    assert!(matches!(
        done(logical::Session::commit(target.session.as_ref(), false)),
        Err(LimboError::Busy)
    ));
    assert!(matches!(
        done(target.session.read_cookie(Cookie::SchemaVersion)),
        Err(LimboError::Busy)
    ));
    assert!(matches!(
        logical::Session::savepoint(target.session.as_ref()),
        Err(LimboError::Busy)
    ));
    assert!(matches!(
        done(target.session.begin_import(&metadata)),
        Err(LimboError::Busy)
    ));
    copy_batches(import.as_mut(), &metadata, &mut source);
    drop(import);
    target.execute("COMMIT").unwrap();
    assert_eq!(scalar(&target, "SELECT count(*) FROM t"), 2);
    assert_eq!(
        scalar(&target, "SELECT length(b) FROM t WHERE rowid=-7"),
        10000
    );
    assert_eq!(scalar(&target, "SELECT v FROM wr"), 42);
    assert_eq!(scalar(&target, "PRAGMA schema_version"), 100);
}

#[test]
fn resumed_import_cancel_drop_and_record_errors_preserve_outer_writes() {
    for mode in ["cancel", "drop", "short", "kind"] {
        let (_, _, source, target) = setup();
        let (mut source, mut metadata) = Source::new(source, 100);
        metadata.page_size = 512;
        metadata.allocated_pages = None; // Recompute allocation for the changed geometry.
        target
            .execute("BEGIN IMMEDIATE; INSERT INTO old VALUES(7)")
            .unwrap();
        let mut import = done(target.session.begin_import(&metadata)).unwrap();
        let root = metadata.trees[0].root;
        let mut record = source.next_record(root).unwrap().unwrap();
        done(import.push(root, &record)).unwrap();
        match mode {
            "cancel" => import.cancel().unwrap(),
            "drop" => (),
            "short" => assert!(done(import.finish_tree(root)).is_err()),
            _ => {
                record.rowid = None;
                assert!(done(import.push(root, &record)).is_err());
            }
        }
        drop(import);
        target.execute("COMMIT").unwrap();
        assert_eq!(scalar(&target, "SELECT sum(x) FROM old"), 106, "{mode}");
        assert_eq!(scalar(&target, "PRAGMA schema_version"), 99, "{mode}");
        assert_eq!(scalar(&target, "PRAGMA user_version"), 7, "{mode}");
        assert_eq!(scalar(&target, "PRAGMA page_size"), 4096, "{mode}");
    }
}

#[test]
fn resumed_import_stale_owner_cannot_cancel_a_later_import() {
    let (_, _, source, target) = setup();
    let (mut source, metadata) = Source::new(source, 100);
    target.execute("BEGIN IMMEDIATE").unwrap();
    let mut stale = done(target.session.begin_import(&metadata)).unwrap();
    let root = metadata.trees[0].root;
    let record = source.next_record(root).unwrap().unwrap();
    done(stale.push(root, &record)).unwrap();
    target
        .execute("ROLLBACK; BEGIN IMMEDIATE; INSERT INTO old VALUES(7)")
        .unwrap();
    let mut current = done(target.session.begin_import(&metadata)).unwrap();
    done(current.push(root, &record)).unwrap();
    assert!(stale.cancel().is_err());
    assert!(done(stale.push(root, &record)).is_err());
    drop(stale);
    assert!(matches!(
        done(logical::Session::commit(target.session.as_ref(), false)),
        Err(LimboError::Busy)
    ));
    current.cancel().unwrap();
    target.execute("COMMIT").unwrap();
    assert_eq!(scalar(&target, "SELECT sum(x) FROM old"), 106);
}

#[test]
fn resumed_import_requires_write_admission_before_replacing_metadata() {
    let (_, _, source, target) = setup();
    let (_source, metadata) = Source::new(source, 100);
    done(target.session.begin(false)).unwrap();
    assert!(done(target.session.begin_import(&metadata)).is_err());
    assert_eq!(
        done(target.session.read_cookie(Cookie::SchemaVersion)).unwrap(),
        99
    );
    logical::Session::rollback(target.session.as_ref(), false).unwrap();
    assert_eq!(scalar(&target, "SELECT x FROM old"), 99);
}

#[test]
fn snapshot_token_resumes_records_after_releasing_and_recapturing_the_source() {
    let (_, _, source, _) = setup();
    let (mut source, metadata) = Source::new(source, 100);
    let original = done(source.connection.session.snapshot_identity()).unwrap();
    let tree = metadata.trees[0];
    let stream = source.streams.get_mut(&tree.root).unwrap();
    done(stream.resume(original.as_ref())).unwrap();
    assert!(done(stream.next_record()).unwrap().is_some());
    logical::Session::rollback(source.connection.session.as_ref(), false).unwrap();
    done(source.connection.session.begin(false)).unwrap();
    let current = done(source.connection.session.snapshot_identity()).unwrap();
    assert!(original.same(current.as_ref()));
    // An ordinary read still refuses a changed transaction. Only explicit,
    // validated resumption may keep its position in the same immutable image.
    assert!(done(stream.next_record()).is_err());
    done(stream.resume(current.as_ref())).unwrap();
    let mut remaining = 0;
    while done(stream.next_record()).unwrap().is_some() {
        remaining += 1;
    }
    assert_eq!(remaining + 1, tree.records);
}

#[test]
fn snapshot_token_rejects_same_size_source_updates_and_other_catalogs() {
    let (_, _, source, target) = setup();
    let writer = source.session.database.clone().connect().unwrap();
    let (mut source, metadata) = Source::new(source, 100);
    let original = done(source.connection.session.snapshot_identity()).unwrap();
    let root = metadata.trees[0].root;
    let stream = source.streams.get_mut(&root).unwrap();
    done(stream.resume(original.as_ref())).unwrap();
    assert!(done(stream.next_record()).unwrap().is_some());
    logical::Session::rollback(source.connection.session.as_ref(), false).unwrap();
    writer.execute("UPDATE t SET v='Y' WHERE rowid=-7").unwrap();
    done(source.connection.session.begin(false)).unwrap();
    let current = done(source.connection.session.snapshot_identity()).unwrap();
    assert!(!original.same(current.as_ref()));
    assert!(done(stream.resume(current.as_ref())).is_err());
    done(target.session.begin(false)).unwrap();
    let other = done(target.session.snapshot_identity()).unwrap();
    assert!(!current.same(other.as_ref()));
    assert!(done(stream.resume(other.as_ref())).is_err());
    logical::Session::rollback(target.session.as_ref(), false).unwrap();
}

#[test]
fn snapshot_token_refuses_private_writes_and_requires_binding_the_initial_stream() {
    let (_, _, source, _) = setup();
    let (mut source, metadata) = Source::new(source, 100);
    let root = metadata.trees[0].root;
    let original = done(source.connection.session.snapshot_identity()).unwrap();
    logical::Session::rollback(source.connection.session.as_ref(), false).unwrap();
    done(source.connection.session.begin(false)).unwrap();
    // Binding for the first time cannot certify a stream from an older view.
    assert!(done(
        source
            .streams
            .get_mut(&root)
            .unwrap()
            .resume(original.as_ref())
    )
    .is_err());
    done(source.connection.session.begin(true)).unwrap();
    done(
        source
            .connection
            .session
            .write_cookie(Cookie::UserVersion, 999),
    )
    .unwrap();
    assert!(done(source.connection.session.snapshot_identity()).is_err());
}

#[test]
fn import_preserves_raw_schema_records_and_retained_readers() {
    let (_, destination, source, target) = setup();
    let reader = destination.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(scalar(&reader, "SELECT x FROM old"), 99);
    let mut old_statement = target.prepare("SELECT x FROM old").unwrap();
    let (mut source, metadata) = Source::new(source, 100);
    target.execute("BEGIN IMMEDIATE").unwrap();
    replace(&target, &metadata, &mut source).unwrap();
    target.execute("COMMIT").unwrap();
    assert!(old_statement.run_ignore_rows().is_err());
    assert_eq!(scalar(&target, "SELECT count(*) FROM t"), 2);
    assert_eq!(
        scalar(&target, "SELECT rowid FROM t ORDER BY v LIMIT 1"),
        10007
    );
    assert_eq!(
        scalar(&target, "SELECT length(b) FROM t WHERE rowid=-7"),
        10000
    );
    assert_eq!(scalar(&target, "SELECT v FROM wr"), 42);
    assert_eq!(scalar(&target, "SELECT count(*) FROM audit"), 0);
    assert_eq!(scalar(&target, "PRAGMA user_version"), 123);
    assert_eq!(scalar(&target, "PRAGMA application_id"), 456);
    assert_eq!(scalar(&target, "PRAGMA schema_version"), 100);
    assert_eq!(scalar(&target, "PRAGMA auto_vacuum"), 2);
    assert_eq!(scalar(&reader, "SELECT x FROM old"), 99);
    reader.execute("COMMIT").unwrap();
    assert_eq!(scalar(&reader, "SELECT count(*) FROM t"), 2);
    target.execute("INSERT INTO t VALUES('b',NULL)").unwrap();
    assert_eq!(scalar(&target, "SELECT count(*) FROM audit"), 1);
}

#[test]
fn import_source_failure_and_outer_rollback_keep_the_previous_catalog() {
    for fail in [true, false] {
        let (_, _, source, target) = setup();
        let (mut source, metadata) = Source::new(source, 100);
        source.fail_at = fail.then_some(5);
        target.execute("BEGIN IMMEDIATE").unwrap();
        let result = replace(&target, &metadata, &mut source);
        assert_eq!(result.is_err(), fail);
        target.execute("ROLLBACK").unwrap();
        assert_eq!(scalar(&target, "SELECT x FROM old"), 99);
        assert_eq!(scalar(&target, "PRAGMA user_version"), 7);
        assert_eq!(scalar(&target, "PRAGMA schema_version"), 99);
        assert_eq!(scalar(&target, "PRAGMA auto_vacuum"), 0);
    }
}

#[test]
fn import_lost_commit_reply_keeps_outcome_ownership_and_fences_reuse() {
    let (backend, database, source, target) = setup();
    let (mut source, mut metadata) = Source::new(source, 100);
    target.execute("BEGIN IMMEDIATE").unwrap();
    replace(&target, &metadata, &mut source).unwrap();
    backend.lose_next_commit_reply();
    assert!(target.execute("COMMIT").is_err());
    let error = target.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(
        database.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    assert!(target.execute("SELECT 1").is_err());
    let original = logical::Session::check_connection(target.session.as_ref()).unwrap_err();
    let calls = source.calls;
    metadata.cookies.clear();
    let error = replace(&target, &metadata, &mut source).unwrap_err();
    assert_eq!(error.to_string(), original.to_string());
    assert_eq!(source.calls, calls);
    let fresh = database.connect().unwrap();
    assert_eq!(scalar(&fresh, "SELECT count(*) FROM t"), 2);
    assert_eq!(scalar(&fresh, "PRAGMA schema_version"), 100);
}

#[test]
fn readonly_import_refuses_before_consuming_source_records() {
    let (_, destination, source, _) = setup();
    let target = destination.connect_readonly().unwrap();
    let (mut source, metadata) = Source::new(source, 100);
    target.execute("BEGIN").unwrap();
    assert!(matches!(
        replace(&target, &metadata, &mut source),
        Err(LimboError::ReadOnly)
    ));
    assert_eq!(source.calls, 0);
    target.execute("ROLLBACK").unwrap();
    assert_eq!(scalar(&target, "SELECT x FROM old"), 99);
}

#[test]
fn import_refuses_missing_encoding_metadata_without_consuming_records() {
    let (_, _, source, target) = setup();
    let (mut source, mut metadata) = Source::new(source, 100);
    metadata
        .cookies
        .retain(|(cookie, _)| !matches!(cookie, Cookie::DatabaseTextEncoding));
    target.execute("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(
        replace(&target, &metadata, &mut source),
        Err(LimboError::InvalidArgument(_))
    ));
    assert_eq!(source.calls, 0);
    target.execute("ROLLBACK").unwrap();
    assert_eq!(scalar(&target, "SELECT x FROM old"), 99);
}

#[test]
fn raw_record_stream_is_bound_before_its_first_record() {
    let (_, _, source, _) = setup();
    let (mut source, _) = Source::new(source, 100);
    done(logical::Session::commit(
        source.connection.session.as_ref(),
        false,
    ))
    .unwrap();
    done(source.connection.session.begin(false)).unwrap();
    let result = source.next_record(1);
    assert!(
        result.is_err(),
        "a stream must not silently start in a newer view"
    );
    assert!(result
        .err()
        .unwrap()
        .to_string()
        .contains("record stream view changed"));
}

#[test]
fn metadata_export_and_import_do_not_resolve_absent_collations() {
    fn reverse(_: usize, left: &[u8], right: &[u8]) -> Result<std::cmp::Ordering> {
        Ok(right.cmp(left))
    }
    let backend = Arc::new(MemoryBackend::new([1]));
    let database = Database::new(backend.clone(), 1, [83; 16]);
    database.initialize().unwrap();
    let writer = database.connect().unwrap();
    writer.register_fallible_collation("reverse".into(), 0, reverse, None);
    writer.execute("CREATE TABLE custom(v TEXT COLLATE reverse UNIQUE); INSERT INTO custom VALUES('a'),('z'),('b')").unwrap();
    let source = database.connect().unwrap();
    let (mut source, metadata) = Source::new(source, 100);
    assert_eq!(metadata.trees.len(), 3);
    assert_eq!(metadata.trees.iter().filter(|tree| tree.index).count(), 1);
    // The source retains its earlier records even while another connection writes.
    writer
        .execute("INSERT INTO custom VALUES('new'); CREATE TABLE later(x)")
        .unwrap();
    let target_db = Database::new(backend, 1, [84; 16]);
    target_db.initialize().unwrap();
    let target = target_db.connect().unwrap();
    target.execute("BEGIN IMMEDIATE").unwrap();
    replace(&target, &metadata, &mut source).unwrap();
    target.execute("COMMIT").unwrap();
    // Loading schema metadata does not need a comparator; querying its index does.
    assert!(target.prepare("SELECT v FROM custom ORDER BY v").is_err());
    target.register_fallible_collation("reverse".into(), 0, reverse, None);
    assert_eq!(
        scalar(
            &target,
            "SELECT group_concat(v,'')='zba' FROM (SELECT v FROM custom ORDER BY v)"
        ),
        1
    );
    assert_eq!(
        scalar(
            &target,
            "SELECT count(*) FROM sqlite_schema WHERE name='later'"
        ),
        0
    );
    assert_eq!(scalar(&writer, "SELECT count(*) FROM custom"), 4);
}
