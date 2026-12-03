//! Direct cursor histories exercise repeated reads without moving the cursor.
//! Included as unit tests so the production SQL API needs no testing escape.
use super::*;
use mako_kv::Backend;
use turso_core::storage::logical::{
    BTreeKey, Catalog as _, CursorTrait, ImmutableRecord, Session as _,
};
use turso_core::Register;

#[allow(dead_code)]
#[path = "../../../../crates/mako-kv/tests/support/mod.rs"]
pub(crate) mod support;

#[allow(dead_code)]
#[path = "distributed.rs"]
pub(crate) mod distributed;

struct Controlled(Mutex<support::Cluster>);

impl Backend for Controlled {
    fn ready(&self) -> bool {
        self.0.lock().unwrap().backend.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.0.lock().unwrap().backend.begin()
    }
    fn begin_sql_scoped(&self, scope: SqlScope) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.0.lock().unwrap().backend.begin_sql_scoped(scope)
    }
    fn read_sql_metadata(
        &self,
        scope: SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.0.lock().unwrap().backend.read_sql_metadata(scope, key)
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.0.lock().unwrap().backend.resolve(id)
    }
}

fn done<T>(result: IOResult<T>) -> T {
    match result {
        IOResult::Done(value) => value,
        IOResult::IO(_) => panic!("synchronous KV"),
    }
}
fn fixture() -> (Arc<Controlled>, Database, Connection, Cursor) {
    fixture_with_policy(JournalPolicy::Wal)
}
fn fixture_with_policy(policy: JournalPolicy) -> (Arc<Controlled>, Database, Connection, Cursor) {
    fixture_on_table(policy, 1)
}
fn fixture_on_table(
    policy: JournalPolicy,
    table: u64,
) -> (Arc<Controlled>, Database, Connection, Cursor) {
    let cluster = Arc::new(Controlled(Mutex::new(support::Cluster::new_sql_tables())));
    let db = Database::new(cluster.clone(), table, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    done(conn.session.begin(true).unwrap());
    let root = done(conn.session.create_tree(false).unwrap());
    let mut cursor = Cursor::new(conn.session.clone(), root, Tree::Table { columns: 1 });
    put(&mut cursor, 10);
    conn.session.prepare_commit().unwrap();
    done(conn.session.commit(true).unwrap());
    assert_eq!(value(&mut cursor), Some(10));
    (cluster, db, conn, cursor)
}
fn put(cursor: &mut Cursor, value: i64) {
    put_row(cursor, 1, value);
}
fn put_row(cursor: &mut Cursor, rowid: i64, value: i64) {
    let record = ImmutableRecord::from_registers(
        &[Register::Value(turso_core::Value::Numeric(
            turso_core::Numeric::Integer(value),
        ))],
        1,
    )
    .unwrap();
    done(
        cursor
            .insert(&BTreeKey::new_table_rowid(rowid, Some(&record)))
            .unwrap(),
    );
}
fn value(cursor: &mut Cursor) -> Option<i64> {
    done(cursor.record().unwrap()).map(|record| record.get_values().unwrap()[0].as_int().unwrap())
}

#[test]
fn positioned_record_tracks_sibling_writes_savepoint_undo_and_completion() {
    let (_cluster, _db, conn, mut reader) = fixture();
    let session = &conn.session;
    done(session.begin(true).unwrap());
    let mut writer = Cursor::new(
        session.clone(),
        reader.root_page(),
        Tree::Table { columns: 1 },
    );
    put(&mut writer, 20);
    assert_eq!(value(&mut reader), Some(20));
    let mark = session.savepoint().unwrap();
    put(&mut writer, 30);
    assert_eq!(value(&mut reader), Some(30));
    session.rollback_to(mark).unwrap();
    assert_eq!(value(&mut reader), Some(20));
    session.release(mark).unwrap();
    session.rollback(true).unwrap();
    assert_eq!(value(&mut reader), Some(10));
    done(session.begin(true).unwrap());
    put(&mut writer, 40);
    assert_eq!(value(&mut reader), Some(40));
    done(session.commit(true).unwrap());
    reader.invalidate_record();
    assert_eq!(value(&mut reader), Some(40));
    assert_eq!(done(reader.rowid().unwrap()), Some(1));
    done(session.begin(true).unwrap());
    done(writer.delete().unwrap());
    assert_eq!(value(&mut reader), None);
    session.rollback(false).unwrap();
}

#[test]
fn positioned_record_keeps_peer_snapshot_until_new_catalog_capture() {
    let (_cluster, db, conn, mut reader) = fixture();
    let peer = db.connect().unwrap();
    done(peer.session.begin(true).unwrap());
    let mut writer = Cursor::new(
        peer.session.clone(),
        reader.root_page(),
        Tree::Table { columns: 1 },
    );
    put(&mut writer, 99);
    done(peer.session.commit(false).unwrap());
    assert_eq!(value(&mut reader), Some(10));
    assert_eq!(value(&mut reader), Some(10));
    conn.session.rollback(false).unwrap();
    done(conn.session.begin(false).unwrap());
    assert_eq!(value(&mut reader), Some(99));
    conn.session.rollback(false).unwrap();
}

#[test]
fn positioned_committed_record_does_not_bypass_lost_reader_authority() {
    // Rollback mode has no idle WAL membership whose fence could mask a
    // missing authority check when returning the cached committed record.
    let (cluster, _db, conn, mut reader) = fixture_with_policy(JournalPolicy::Rollback);
    assert_eq!(value(&mut reader), Some(10));
    cluster.0.lock().unwrap().restart_peer();
    let results = cluster
        .0
        .lock()
        .unwrap()
        .backend
        .test_maintain_readers(std::time::Instant::now() + std::time::Duration::from_secs(10));
    assert!(!results.is_empty());
    assert!(results.iter().any(|result| result.is_err()));
    let mut state = conn.session.lock_state().unwrap();
    assert!(state.catalog(0).journal.membership.is_none());
    state.healthy().unwrap();
    drop(state);
    assert!(reader.record().is_err());
    assert!(reader.rowid().is_err());
}

#[test]
fn positioned_base_record_with_private_metadata_checks_active_authority() {
    // Table 2 lives on the peer, so a base read must observe its restart.
    let (cluster, _db, conn, mut reader) = fixture_on_table(JournalPolicy::Rollback, 2);
    // Start without an inherited retained view. Inserting another row stages
    // tree metadata, while the positioned row still comes from the base view.
    conn.session.rollback(false).unwrap();
    done(conn.session.begin(true).unwrap());
    let mut writer = Cursor::new(
        conn.session.clone(),
        reader.root_page(),
        Tree::Table { columns: 1 },
    );
    put_row(&mut writer, 2, 20);
    assert_eq!(value(&mut reader), Some(10));
    assert_eq!(value(&mut reader), Some(10));
    cluster.0.lock().unwrap().restart_peer();
    let mut state = conn.session.lock_state().unwrap();
    assert!(state.catalog(0).journal.membership.is_none());
    state.healthy().unwrap();
    drop(state);
    let cached_failed = reader.record().is_err();
    // The uncached control must detect the lost transaction participant.
    reader.invalidate_record();
    assert!(reader.record().is_err());
    assert!(cached_failed, "private tree metadata hid lost active authority");
}

#[test]
fn positioned_record_checks_owner_separate_from_tree_metadata() {
    let mut cluster = distributed::Cluster::new();
    let db = cluster.database();
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let seed = db.connect().unwrap();
    seed.execute("CREATE TABLE t(v); INSERT INTO t VALUES(10)")
        .unwrap();
    let root = distributed::root(&seed, "t");
    drop(seed);
    let lower = distributed::tree_prefix(root);
    let upper = distributed::tree_prefix(root + 1);
    cluster.move_range(lower.clone(), upper.clone(), 0, 1);
    let objects = cluster.keys(lower, upper);
    assert!(!objects.is_empty());
    assert!(objects.iter().all(|key| distributed::owner(key) == 1));
    let mut metadata = mako_sql_storage::Database::new(distributed::NAMESPACE).scope_prefix();
    metadata.push(1);
    metadata.extend(root.to_be_bytes());
    assert_eq!(distributed::owner(&metadata), 0);
    let conn = db.connect().unwrap();
    done(conn.session.begin(false).unwrap());
    let mut reader = Cursor::new(conn.session.clone(), root as i64, Tree::Table { columns: 1 });
    done(reader.rewind().unwrap());
    assert_eq!(value(&mut reader), Some(10));
    assert_eq!(value(&mut reader), Some(10));
    cluster.peer.crash();
    cluster.restart_peer();
    let mut state = conn.session.lock_state().unwrap();
    assert!(state.catalog(0).journal.membership.is_none());
    state.healthy().unwrap();
    drop(state);
    let cached_failed = reader.record().is_err();
    reader.invalidate_record();
    assert!(reader.record().is_err(), "uncached read must reach the restarted owner");
    assert!(cached_failed, "local metadata hid lost remote record authority");
}

#[path = "blob_cursor.rs"]
mod blob_cursor;
