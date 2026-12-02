use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    Outcome, SqlScope,
};
use std::{sync::Arc, time::Duration};

fn scope() -> SqlScope {
    SqlScope::new(1, b"connection/".to_vec()).unwrap()
}
fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap()
}

#[cfg(feature = "test-hooks")]
#[test]
fn exhausted_maintenance_budget_does_not_fence_a_completed_connection() {
    let cluster = Cluster::new_sql();
    let mut source = begin(&cluster);
    let connection = source.export_connection().unwrap();
    source.rollback().unwrap();
    let results = cluster.backend.test_maintain_readers(std::time::Instant::now());
    assert!(!results.is_empty());
    for result in results { result.unwrap(); }
    assert_eq!(connection.outcome().unwrap(), Outcome::Abort);
    let mut next = connection.begin_session().unwrap();
    next.put(1, b"connection/after-budget", b"later").unwrap();
    next.commit().unwrap();
    connection.check().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn exhausted_maintenance_budget_preserves_the_original_retained_read_view() {
    let cluster = Cluster::new_sql();
    let mut source = cluster.backend.begin_sql_scoped(scope()).unwrap();
    assert_eq!(source.get(1, b"connection/budget").unwrap(), None);
    let view = source.export_read_view().unwrap();
    source.put(1, b"connection/budget", b"committed").unwrap();
    source.commit().unwrap();
    let results = cluster.backend.test_maintain_readers(std::time::Instant::now());
    assert!(!results.is_empty());
    for result in results { result.unwrap(); }
    assert_eq!(view.outcome().unwrap(), Outcome::Commit);
    assert_eq!(view.get(1, b"connection/budget").unwrap(), None);
    let mut next = begin(&cluster);
    assert_eq!(next.get(1, b"connection/budget").unwrap().unwrap(), b"committed");
    next.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn background_renewal_still_fences_restarted_members_under_the_original_identity() {
    let mut cluster = Cluster::new_sql();
    let mut source = cluster.backend.begin_sql_scoped(scope()).unwrap();
    source.get(1, b"connection/restart").unwrap();
    let id = source.id();
    let connection = source.export_connection().unwrap();
    let view = source.export_read_view().unwrap();
    source.rollback().unwrap();
    cluster.restart_peer();
    let results = cluster.backend.test_maintain_readers(
        std::time::Instant::now() + Duration::from_secs(10));
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_err));
    assert_eq!(connection.check().unwrap_err().transaction_id(), Some(id));
    assert_eq!(view.check().unwrap_err().transaction_id(), Some(id));
    let mut next = begin(&cluster);
    next.put(1, b"connection/restart", b"new incarnation").unwrap();
    next.commit().unwrap();
    assert_eq!(connection.check().unwrap_err().transaction_id(), Some(id));
    assert_eq!(view.check().unwrap_err().transaction_id(), Some(id));
}

#[test]
fn completed_connection_releases_all_coordinator_lanes_and_remains_usable() {
    let cluster = Cluster::new_sql();
    let mut connections = Vec::new();
    // More than the configured coordinator lanes, with each connection still
    // open. Each source exports both original distributed participants.
    for i in 0..16 {
        let mut source = begin(&cluster);
        let connection = source.export_connection().unwrap();
        assert!(Arc::ptr_eq(
            &connection,
            &source.export_connection().unwrap()
        ));
        assert!(connection.check().is_err());
        let outcome = if i % 2 == 0 {
            source
                .put(1, format!("connection/{i}").as_bytes(), b"committed")
                .unwrap();
            source.commit().unwrap();
            Outcome::Commit
        } else {
            source.rollback().unwrap();
            Outcome::Abort
        };
        assert_eq!(connection.outcome().unwrap(), outcome);
        connections.push(connection);
    }
    let mut later = begin(&cluster);
    assert_eq!(
        later.exclude_readers().unwrap(),
        mako_kv::ReaderExclusion::Granted,
        "idle connection membership is separate from actual data readers"
    );
    assert_eq!(
        later.get(1, b"connection/0").unwrap().unwrap(),
        b"committed"
    );
    later.rollback().unwrap();
    for connection in &connections {
        connection.check().unwrap();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn connection_membership_does_not_retain_the_source_snapshot_or_epoch_pins() {
    let cluster = Cluster::new_sql();
    let epochs = cluster.backend.test_epoch_domain();
    let mut source = cluster.backend.begin_sql_scoped(scope()).unwrap();
    assert_eq!(source.get(1, b"connection/a").unwrap(), None);
    let connection = source.export_connection().unwrap();
    let view = source.export_read_view().unwrap();
    let cut = epochs.cut().unwrap();
    source.put(1, b"connection/a", b"own").unwrap();
    source.commit().unwrap();
    connection.check().unwrap();
    assert_eq!(view.get(1, b"connection/a").unwrap(), None);
    assert!(
        !epochs.drained(cut).unwrap(),
        "only the separate data view retains this pin"
    );
    drop(view);
    assert!(
        epochs.drained(cut).unwrap(),
        "connection membership must not retain a data pin"
    );
    connection.check().unwrap();
    let mut next = begin(&cluster);
    assert_eq!(next.get(1, b"connection/a").unwrap().unwrap(), b"own");
    next.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_source_completion_fences_connection_after_resolving_the_original_commit() {
    let cluster = Cluster::new_sql();
    let mut source = begin(&cluster);
    let id = source.id();
    let connection = source.export_connection().unwrap();
    source.put(1, b"connection/a", b"once").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = source.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(connection.check().is_err());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(connection.check().is_err());
    assert!(connection.outcome().is_err());
    let mut next = begin(&cluster);
    assert_eq!(next.get(1, b"connection/a").unwrap().unwrap(), b"once");
    next.rollback().unwrap();
}

#[test]
fn idle_connection_renews_all_original_members_without_an_open_transaction() {
    let cluster = Cluster::new_sql();
    let mut source = begin(&cluster);
    let connection = source.export_connection().unwrap();
    source.rollback().unwrap();
    std::thread::sleep(Duration::from_secs(35));
    assert_eq!(connection.outcome().unwrap(), Outcome::Abort);
    let mut next = begin(&cluster);
    next.put(1, b"connection/a", b"later").unwrap();
    next.commit().unwrap();
    connection.check().unwrap();
}

#[test]
fn restarted_peer_permanently_fences_old_connection_and_allows_a_new_source() {
    let mut cluster = Cluster::new_sql();
    let mut source = begin(&cluster);
    let connection = source.export_connection().unwrap();
    source.rollback().unwrap();
    cluster.restart_peer();
    assert!(connection.check().is_err());
    let mut source = begin(&cluster);
    let next = source.export_connection().unwrap();
    source.rollback().unwrap();
    next.check().unwrap();
    assert!(connection.check().is_err());
}

#[test]
fn raw_sessions_cannot_export_sql_connection_membership() {
    let cluster = Cluster::new();
    let mut source = cluster.backend.begin().unwrap();
    assert!(source.export_connection().is_err());
    source.put(1, b"raw", b"usable").unwrap();
    source.commit().unwrap();
}

#[test]
fn dropping_pending_source_does_not_activate_an_abandoned_connection() {
    let cluster = Cluster::new_sql();
    let mut source = cluster.backend.begin_sql_scoped(scope()).unwrap();
    let connection = source.export_connection().unwrap();
    drop(source);
    assert!(connection.check().is_err());
    let mut source = begin(&cluster);
    let next = source.export_connection().unwrap();
    source.rollback().unwrap();
    next.check().unwrap();
    assert!(connection.check().is_err());
}
