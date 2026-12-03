//! Opening metadata is separate from the connection's SQL attempt.
use super::catalog_handles::{commit, fixture, read, visible, write};
use super::*;
use mako_sql::JournalPolicy;
use turso_core::storage::logical::Attachment;

fn schema_names(pending: &dyn Attachment) -> Vec<String> {
    pending
        .schema()
        .records
        .iter()
        .map(|bytes| {
            let record = turso_core::types::ImmutableRecord::from_bin_record(bytes.clone());
            match record.get_values().unwrap()[1] {
                turso_core::types::ValueRef::Text(name) => name.as_str().expect("fixture schema name is UTF-8").to_owned(),
                _ => panic!("schema object name is not text"),
            }
        })
        .collect()
}

#[test]
fn sql_attachment_probe_reads_committed_schema_without_finishing_parent_writes() {
    let (database, _, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("CREATE TABLE saved(v); CREATE INDEX saved_v ON saved(v); BEGIN; CREATE TABLE private(v); INSERT INTO private VALUES(10)").unwrap();
    let owner = conn.logical_owner_for_test();
    let pending = owner.prepare_attachment("self").unwrap();
    assert_eq!(schema_names(pending.as_ref()), vec!["saved", "saved_v"]);
    assert_eq!(pending.schema().cookie, 2);
    assert_eq!(query(&conn, "SELECT v FROM private"), vec![vec![json!(10)]]);
    drop(pending);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='private'"
        ),
        vec![vec![json!(0)]]
    );
}

#[test]
fn sql_attachment_probe_drop_releases_idle_membership_and_keeps_data_lazy() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let owner = conn.logical_owner_for_test();
    let pending = owner.prepare_attachment("aux").unwrap();
    let peer = auxiliary.connect().unwrap();
    peer.execute("PRAGMA user_version=20").unwrap();
    assert!(peer.execute("PRAGMA journal_mode=DELETE").is_err());
    drop(pending);
    peer.execute("PRAGMA journal_mode=DELETE").unwrap();
    assert_eq!(
        query(&peer, "PRAGMA journal_mode"),
        vec![vec![json!("delete")]]
    );
    visible(&auxiliary, 20);
    assert_eq!(read(owner.as_ref()), 0);
    commit(owner.as_ref(), false);
}

#[test]
fn sql_attachment_publication_stays_lazy_and_detached_handles_cannot_rebind() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let owner = conn.logical_owner_for_test();
    let pending = owner.prepare_attachment("aux").unwrap();
    auxiliary
        .connect()
        .unwrap()
        .execute("PRAGMA user_version=20")
        .unwrap();
    let old = pending.publish().unwrap();
    assert_eq!(read(old.as_ref()), 20);
    assert!(old.detach().is_err());
    commit(owner.as_ref(), false);
    old.detach().unwrap();
    let fresh = owner.prepare_attachment("aux").unwrap().publish().unwrap();
    assert!(old.page_size(None).is_err());
    assert!(old.begin(false).is_err());
    assert_eq!(read(fresh.as_ref()), 20);
    write(owner.as_ref(), 10);
    commit(owner.as_ref(), false);
    fresh.detach().unwrap();
    visible(&database, 10);
}

#[test]
fn sql_attachment_detach_unread_catalog_preserves_parent_writer() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let owner = conn.logical_owner_for_test();
    write(owner.as_ref(), 10);
    let unused = owner.prepare_attachment("aux").unwrap().publish().unwrap();
    unused.detach().unwrap();
    assert_eq!(read(owner.as_ref()), 10);
    commit(owner.as_ref(), false);
    visible(&database, 10);
    visible(&auxiliary, 0);
}

#[test]
fn sql_attachment_probe_lost_completion_owns_its_identity_and_never_commits_parent() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let owner = conn.logical_owner_for_test();
    write(owner.as_ref(), 77);
    mako_kv::runtime::drop_next_commit_reply();
    assert!(owner.prepare_attachment("aux").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert_eq!(database.resolve(id).unwrap(), Outcome::Commit);
    assert!(owner.begin(false).is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    visible(&database, 0);
    visible(&auxiliary, 0);
    drop(owner);
    drop(conn);
    visible(&database, 0);
}

#[test]
fn sql_attachment_unknown_name_preserves_parent_and_readonly_permission_is_inherited() {
    let (database, _, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let owner = conn.logical_owner_for_test();
    write(owner.as_ref(), 10);
    assert!(owner.prepare_attachment("unconfigured.db").is_err());
    assert!(owner.prepare_attachment("AUX").is_err());
    assert_eq!(read(owner.as_ref()), 10);
    commit(owner.as_ref(), false);
    let readonly = database.connect_readonly().unwrap();
    let owner = readonly.logical_owner_for_test();
    let pending = owner.prepare_attachment("aux").unwrap();
    assert!(pending.schema().readonly);
    let aux = pending.publish().unwrap();
    assert!(aux.begin(true).is_err());
    aux.detach().unwrap();
}
