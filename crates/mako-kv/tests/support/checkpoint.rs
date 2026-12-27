use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    Outcome, SqlScope, SqlScopes,
};

fn scope(table: u64) -> SqlScope {
    SqlScope::new(table, b"db/".to_vec()).unwrap()
}
fn scopes() -> SqlScopes {
    SqlScopes::new(vec![scope(1), scope(2)]).unwrap()
}
fn seed(cluster: &Cluster) {
    let mut tx =
        StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap();
    for table in [1, 2] {
        tx.put(table, b"db/a", b"base").unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn checkpoint_preserves_private_writes_retained_readers_and_recovery() {
    let cluster = Cluster::new_sql_tables();
    seed(&cluster);
    let tx =
        StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    let mut writer =
        StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap();
    let id = writer.id();
    for table in [1, 2] {
        writer.put(table, b"db/a", b"private").unwrap();
    }
    let first = cluster.backend.checkpoint_sql(scope(1)).unwrap();
    assert_eq!(
        first.iter().map(|cut| cut.owner).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(first.iter().all(|cut| cut.index > 0 && cut.term > 0));
    assert_eq!(writer.id(), id);
    for table in [1, 2] {
        assert_eq!(writer.get(table, b"db/a").unwrap().unwrap(), b"private");
        assert_eq!(reader.get(table, b"db/a").unwrap().unwrap(), b"base");
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(table), b"db/a")
                .unwrap()
                .value
                .unwrap(),
            b"base"
        );
    }
    writer.commit().unwrap();
    let second = cluster.backend.checkpoint_sql(scope(2)).unwrap();
    assert_eq!(second.len(), first.len());
    for (old, new) in first.iter().zip(&second) {
        assert_eq!(old.owner, new.owner);
        assert!(new.index > old.index);
        assert_eq!(new.term, old.term);
    }
    for table in [1, 2] {
        assert_eq!(reader.get(table, b"db/a").unwrap().unwrap(), b"base");
    }
    drop(reader);
    let cluster = cluster.reopen();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    for table in [1, 2] {
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(table), b"db/a")
                .unwrap()
                .value
                .unwrap(),
            b"private"
        );
    }
    let third = cluster.backend.checkpoint_sql(scope(1)).unwrap();
    for (old, new) in second.iter().zip(&third) {
        assert!(new.index >= old.index);
    }
}

#[test]
fn checkpoint_rejects_non_sql_or_unknown_table_before_maintenance() {
    let cluster = Cluster::new();
    for table in [1, 999] {
        let error = cluster.backend.checkpoint_sql(scope(table)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidArgument);
        assert_eq!(error.transaction_id(), None);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn checkpoint_peer_loss_reports_partial_maintenance_without_commit_uncertainty() {
    let mut cluster = Cluster::new_sql_tables();
    seed(&cluster);
    cluster.stop_peer();
    let error = cluster.backend.checkpoint_sql(scope(1)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IOError);
    assert!(error.to_string().contains("checkpoint shard 1"), "{error}");
    assert_eq!(error.transaction_id(), None);
    cluster.restart_peer();
    let cuts = cluster.backend.checkpoint_sql(scope(1)).unwrap();
    assert_eq!(
        cuts.iter().map(|cut| cut.owner).collect::<Vec<_>>(),
        vec![0, 1]
    );
    let cluster = cluster.reopen();
    for table in [1, 2] {
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(table), b"db/a")
                .unwrap()
                .value
                .unwrap(),
            b"base"
        );
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn checkpoint_preserves_unknown_commit_identity_and_fenced_exports() {
    let cluster = Cluster::new_sql_tables();
    let mut writer = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    writer.capture_read_view().unwrap();
    assert!(writer.admit_write().unwrap());
    let view = writer.export_read_view().unwrap();
    let id = writer.id();
    for table in [1, 2] {
        writer.put(table, b"db/once", b"committed once").unwrap();
    }
    let pause = mako_kv::runtime::finishing_pause::arm(id).unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let pending = std::thread::spawn(move || writer.commit());
    pause.wait_reached();
    // The terminal owner has not handed its lane back to cleanup. Maintenance
    // must work without allocating a lane or resolving this in-flight owner.
    let occupied: Vec<_> = (0..3)
        .map(|_| cluster.backend.begin_sql_scopes(scopes()).unwrap())
        .collect();
    assert!(
        matches!(cluster.backend.begin_sql_scopes(scopes()), Err(error) if error.kind() == ErrorKind::Busy)
    );
    let cuts = cluster.backend.checkpoint_sql(scope(1)).unwrap();
    assert_eq!(
        cuts.iter().map(|cut| cut.owner).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(matches!(cluster.backend.resolve(id), Err(error) if error.kind() == ErrorKind::Busy));
    drop(pause);
    let error = pending.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(view.check().is_err());
    for tx in occupied {
        tx.rollback().unwrap();
    }
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(view.check().is_err());
    drop(view);
    let cluster = cluster.reopen();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    for table in [1, 2] {
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(table), b"db/once")
                .unwrap()
                .value
                .unwrap(),
            b"committed once"
        );
    }
}
