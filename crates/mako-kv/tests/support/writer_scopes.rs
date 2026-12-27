use super::*;
use mako_kv::{SqlScope, WriteAdmission, WriteMode};

fn scope(prefix: &[u8]) -> SqlScope {
    SqlScope::new(1, prefix.to_vec()).unwrap()
}

#[test]
fn reserved_successor_contention_cleans_each_candidate_without_replacing_the_source() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new_sql();
    let completion =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
            .unwrap()
            .commit_retaining();
    completion.result.unwrap();
    let mut old = completion.reader.unwrap();
    let source_id = old.id();
    let mut blocker = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    let mut candidate_ids = std::collections::BTreeSet::new();
    // More attempts than native lanes detect forgotten candidate cleanup.
    for _ in 0..6 {
        let error = old.begin_successor_mode(WriteMode::Reserved).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::TryAgain);
        let id = error.transaction_id().unwrap();
        assert_ne!(id, source_id);
        assert!(candidate_ids.insert(id));
        assert_eq!(old.id(), source_id);
        assert_eq!(old.get(1, b"db/row").unwrap(), None);
    }
    blocker.rollback().unwrap();
    let mut candidate = old.begin_successor_mode(WriteMode::Reserved).unwrap();
    assert!(!candidate_ids.contains(&candidate.id()));
    candidate.put(1, b"db/row", b"saved").unwrap();
    candidate.commit().unwrap();
    assert_eq!(old.get(1, b"db/row").unwrap(), None);
}

#[test]
fn reserved_scope_renews_without_calls_after_the_backend_handle_is_dropped() {
    let cluster = Cluster::new_sql();
    let mut owner = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(
        owner.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    let mut other = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(other.get(1, b"db/row").unwrap(), None);
    let keep_peer_and_directory = cluster.release_backend();
    // Both lanes must renew themselves across the real 30-second idle expiry.
    std::thread::sleep(std::time::Duration::from_secs(35));
    assert_eq!(
        other.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(other.get(1, b"db/row").unwrap(), None);
    owner.rollback().unwrap();
    assert_eq!(
        other.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    other.put(1, b"db/row", b"saved").unwrap();
    other.commit().unwrap();
    drop(keep_peer_and_directory);
}

#[cfg(feature = "test-hooks")]
#[test]
fn unknown_reserved_commit_keeps_original_identity_and_resolution_does_not_replay() {
    use mako_kv::{
        staged::{Limits, StagedSession},
        Outcome,
    };
    let cluster = Cluster::new_sql();
    let mut tx =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
            .unwrap();
    let id = tx.id();
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    tx.put(1, b"db/row", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let completion = tx.commit_retaining();
    let error = completion.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(completion.outcome, None);
    assert!(completion.reader.is_none());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut later = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(
        later.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(
        later.get(1, b"db/row").unwrap(),
        Some(b"committed".to_vec())
    );
    later.put(1, b"db/row", b"later").unwrap();
    later.commit().unwrap();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut check = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(check.get(1, b"db/row").unwrap(), Some(b"later".to_vec()));
    check.rollback().unwrap();
}

#[test]
fn direct_sql_writes_obey_reservations_and_refusal_preserves_the_reader() {
    let cluster = Cluster::new_sql();
    let mut reserved = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(reserved.sql_scope(), Some(scope(b"db/")));
    assert_eq!(
        reserved.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    let mut reader = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    let id = reader.id();
    assert_eq!(reader.get(1, b"db/a").unwrap(), None);
    assert_eq!(
        reader.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(
        reader.put(1, b"db/a", b"blocked").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(
        reader.delete(1, b"db/absent").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(reader.get(1, b"db/a").unwrap(), None);
    assert_eq!(reader.id(), id);
    reserved.rollback().unwrap();
    reader.put(1, b"db/a", b"saved").unwrap();
    reader.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(check.get(1, b"db/a").unwrap(), Some(b"saved".to_vec()));
    check.rollback().unwrap();
}

#[test]
fn disjoint_scopes_and_raw_tables_remain_independent_while_legacy_sql_covers_the_table() {
    let cluster = Cluster::new_sql();
    let mut a = cluster.backend.begin_sql_scoped(scope(b"a/")).unwrap();
    let mut b = cluster.backend.begin_sql_scoped(scope(b"b/")).unwrap();
    for tx in [&mut a, &mut b] {
        assert_eq!(
            tx.admit_write_mode(WriteMode::Reserved).unwrap(),
            WriteAdmission::Admitted
        );
    }
    let mut raw = cluster.backend.begin().unwrap();
    assert_eq!(raw.sql_scope(), None);
    assert_eq!(
        raw.admit_write_mode(WriteMode::Reserved)
            .unwrap_err()
            .kind(),
        ErrorKind::NotSupported
    );
    raw.put(2, b"raw", b"independent").unwrap();
    raw.commit().unwrap();
    let mut legacy = cluster.backend.begin_sql(1).unwrap();
    assert_eq!(legacy.sql_scope(), Some(scope(b"")));
    assert_eq!(
        legacy.put(1, b"legacy", b"blocked").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert!(!legacy.admit_write().unwrap());
    assert_eq!(legacy.get(1, b"legacy").unwrap(), None);
    a.rollback().unwrap();
    b.rollback().unwrap();
    legacy.put(1, b"legacy", b"saved").unwrap();
    legacy.commit().unwrap();
    let mut legacy = cluster.backend.begin_sql(1).unwrap();
    legacy.put(1, b"another", b"private").unwrap();
    let mut narrow = cluster.backend.begin_sql_scoped(scope(b"a/")).unwrap();
    assert_eq!(
        narrow.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::WriterBusy
    );
    legacy.rollback().unwrap();
    assert_eq!(
        narrow.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    narrow.rollback().unwrap();
}

#[test]
fn native_scope_checks_cover_live_and_retained_reads_and_mode_aware_successors() {
    let cluster = Cluster::new_sql();
    for prefix in [b"db/".as_slice(), &[255, 255]] {
        let owned = scope(prefix);
        let key = [prefix, b"key"].concat();
        let upper = if prefix == b"db/" {
            Bound::Excluded(b"db0".to_vec())
        } else {
            Bound::Unbounded
        };
        let mut seed = cluster.backend.begin_sql_scoped(owned.clone()).unwrap();
        seed.put(1, &key, b"base").unwrap();
        seed.commit().unwrap();
        let mut reader = cluster.backend.begin_sql_scoped(owned.clone()).unwrap();
        for (table, outside) in [(1, b"outside".as_slice()), (2, key.as_slice())] {
            assert_eq!(
                reader.get(table, outside).unwrap_err().kind(),
                ErrorKind::InvalidArgument
            );
            assert_eq!(
                reader.put(table, outside, b"bad").unwrap_err().kind(),
                ErrorKind::InvalidArgument
            );
            assert_eq!(
                reader.delete(table, outside).unwrap_err().kind(),
                ErrorKind::InvalidArgument
            );
        }
        assert_eq!(
            reader
                .scan(1, Bound::Unbounded, upper.clone(), false, 1)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            reader
                .scan(1, Bound::Included(prefix.to_vec()), upper.clone(), true, 4)
                .unwrap()[0]
                .value,
            b"base"
        );
        let view = reader.export_read_view().unwrap();
        reader.commit().unwrap();
        assert_eq!(
            view.get(1, b"outside").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            view.scan(1, Bound::Unbounded, upper.clone(), false, 1)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(view.get(1, &key).unwrap(), Some(b"base".to_vec()));
        let mut next = view.begin_successor_mode(WriteMode::Reserved).unwrap();
        assert_eq!(next.sql_scope(), Some(owned));
        assert_eq!(
            next.put(1, b"outside", b"bad").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        next.put(1, &key, b"next").unwrap();
        next.commit().unwrap();
        assert_eq!(view.get(1, &key).unwrap(), Some(b"base".to_vec()));
    }
}

#[test]
fn staged_reservations_survive_savepoint_rollback_and_transfer_only_at_completion() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new_sql();
    let mut reserved =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
            .unwrap();
    reserved.admit_write_mode(WriteMode::Reserved).unwrap();
    let mark = reserved.savepoint().unwrap();
    reserved.put(1, b"db/a", b"discard").unwrap();
    reserved.rollback_to(mark).unwrap();
    reserved.release(mark).unwrap();
    reserved.admit_write().unwrap();
    let mut reader =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
            .unwrap();
    assert_eq!(
        reader.put(1, b"db/b", b"blocked").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(reader.get(1, b"db/a").unwrap(), None);
    let completion = reserved.commit_retaining();
    completion.result.unwrap();
    let mut old = completion.reader.unwrap();
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    let mut candidate = old.begin_successor_mode(WriteMode::Reserved).unwrap();
    assert_ne!(candidate.id(), old.id());
    candidate.put(1, b"db/a", b"private").unwrap();
    assert_eq!(
        reader
            .admit_write_mode(WriteMode::Reserved)
            .unwrap_err()
            .kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(reader.get(1, b"db/a").unwrap(), None);
    candidate.rollback().unwrap();
    reader.admit_write_mode(WriteMode::Reserved).unwrap();
    reader.put(1, b"db/b", b"saved").unwrap();
    reader.commit().unwrap();
    assert_eq!(old.get(1, b"db/b").unwrap(), None);
    assert_eq!(
        old.begin_successor_mode(WriteMode::Reserved)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
}

#[test]
fn scoped_shared_writers_keep_occ_concurrency_after_a_refused_promotion() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new_sql();
    let mut a = StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
        .unwrap();
    let mut b = StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
        .unwrap();
    a.put(1, b"db/a", b"a").unwrap();
    b.put(1, b"db/b", b"b").unwrap();
    assert_eq!(
        a.admit_write_mode(WriteMode::Reserved).unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(a.get(1, b"db/a").unwrap(), Some(b"a".to_vec()));
    let mut old = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    assert_eq!(
        old.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::WriterBusy
    );
    a.commit().unwrap();
    b.commit().unwrap();
    assert_eq!(
        old.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::SnapshotChanged
    );
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    old.rollback().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(check.get(1, b"db/a").unwrap(), Some(b"a".to_vec()));
    assert_eq!(check.get(1, b"db/b").unwrap(), Some(b"b".to_vec()));
    check.rollback().unwrap();
}

#[test]
fn scoped_promotion_preserves_private_writes_and_reservation_survives_savepoint_undo() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new_sql();
    let mut a = StagedSession::begin_sql_scoped(&cluster.backend, scope(b"db/"), Limits::default())
        .unwrap();
    let mut b = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    let mark = a.savepoint().unwrap();
    a.put(1, b"db/a", b"private").unwrap();
    b.put(1, b"db/b", b"foreign").unwrap();
    let id = a.id();
    let error = a.admit_write_mode(WriteMode::Reserved).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TryAgain);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(a.get(1, b"db/a").unwrap(), Some(b"private".to_vec()));
    // An already admitted writer keeps its original OCC dependencies when a
    // disjoint writer publishes. Promotion must not require a fresh snapshot.
    b.commit().unwrap();
    a.admit_write_mode(WriteMode::Reserved).unwrap();
    assert_eq!(a.id(), id);
    assert_eq!(a.get(1, b"db/a").unwrap(), Some(b"private".to_vec()));
    a.rollback_to(mark).unwrap();
    a.release(mark).unwrap();
    let mut other = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(
        other.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(other.get(1, b"db/a").unwrap(), None);
    a.put(1, b"db/final", b"saved").unwrap();
    a.commit().unwrap();
    assert_eq!(
        other.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::SnapshotChanged
    );
    other.rollback().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(scope(b"db/")).unwrap();
    assert_eq!(check.get(1, b"db/a").unwrap(), None);
    assert_eq!(check.get(1, b"db/b").unwrap(), Some(b"foreign".to_vec()));
    assert_eq!(check.get(1, b"db/final").unwrap(), Some(b"saved".to_vec()));
    check.rollback().unwrap();
}
