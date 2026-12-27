use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    ConnectionLease, Outcome, ReaderExclusion, SqlScope,
};
use std::{sync::Arc, time::Duration};

fn scope() -> SqlScope {
    SqlScope::new(1, b"connection-exclusion/".to_vec()).unwrap()
}
fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap()
}
fn connection(cluster: &Cluster) -> Arc<dyn ConnectionLease> {
    let mut seed = begin(cluster);
    let connection = seed.export_connection().unwrap();
    seed.rollback().unwrap();
    connection.check().unwrap();
    connection
}
fn bound(source: &dyn ConnectionLease) -> StagedSession {
    StagedSession::begin_connection(source, scope(), Limits::default()).unwrap()
}

#[test]
fn completed_membership_binds_fresh_data_and_exempts_only_its_original_connection() {
    let cluster = Cluster::new_sql();
    let own = connection(&cluster);
    let foreign = connection(&cluster);
    let mut intervening = begin(&cluster);
    intervening
        .put(1, b"connection-exclusion/a", b"new")
        .unwrap();
    intervening.commit().unwrap();
    let mut candidate = bound(own.as_ref());
    assert_eq!(
        candidate
            .get(1, b"connection-exclusion/a")
            .unwrap()
            .unwrap(),
        b"new"
    );
    let mark = candidate.savepoint().unwrap();
    candidate
        .put(1, b"connection-exclusion/a", b"private")
        .unwrap();
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    own.check().unwrap();
    foreign.check().unwrap();
    assert_eq!(
        candidate
            .get(1, b"connection-exclusion/a")
            .unwrap()
            .unwrap(),
        b"private"
    );
    candidate.rollback_to(mark).unwrap();
    assert_eq!(
        candidate
            .get(1, b"connection-exclusion/a")
            .unwrap()
            .unwrap(),
        b"new"
    );
    assert_eq!(
        StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Busy
    );
    let other = SqlScope::new(1, b"independent-connection/".to_vec()).unwrap();
    StagedSession::begin_sql_scoped(&cluster.backend, other, Limits::default())
        .unwrap()
        .rollback()
        .unwrap();
    drop(foreign);
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    // The bound candidate alone now owns the source membership. Completion
    // drops it before returning its coordinator lane to another caller.
    drop(own);
    candidate
        .put(1, b"connection-exclusion/a", b"committed")
        .unwrap();
    candidate.commit().unwrap();
    let mut after = begin(&cluster);
    assert_eq!(
        after.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(
        after.get(1, b"connection-exclusion/a").unwrap().unwrap(),
        b"committed"
    );
    after.rollback().unwrap();
}

#[test]
fn refused_connection_candidate_preserves_the_source_and_original_scope() {
    let cluster = Cluster::new_sql();
    let source = connection(&cluster);
    let wrong = SqlScope::new(1, b"other/".to_vec()).unwrap();
    let error = StagedSession::begin_connection(source.as_ref(), wrong, Limits::default())
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::InvalidArgument);
    source.check().unwrap();
    let foreign = connection(&cluster);
    let mut refused = bound(source.as_ref());
    assert_eq!(
        refused.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    refused.rollback().unwrap();
    source.check().unwrap();
    foreign.check().unwrap();
    drop(foreign);
    let mut next = bound(source.as_ref());
    assert_eq!(
        next.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    next.rollback().unwrap();
    source.check().unwrap();
}

#[test]
fn stronger_exclusion_waits_for_actual_readers_before_idle_connections() {
    let cluster = Cluster::new_sql();
    let own = connection(&cluster);
    let foreign = connection(&cluster);
    let reader = begin(&cluster);
    let mut candidate = bound(own.as_ref());
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    reader.rollback().unwrap();
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    drop(foreign);
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    candidate.rollback().unwrap();
}

#[test]
fn idle_pending_connection_exclusion_renews_both_domains_and_original_members() {
    let cluster = Cluster::new_sql();
    let own = connection(&cluster);
    let foreign = connection(&cluster);
    let mut candidate = bound(own.as_ref());
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    let remaining = cluster.release_backend();
    std::thread::sleep(Duration::from_secs(35));
    own.check().unwrap();
    foreign.check().unwrap();
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Pending
    );
    drop(foreign);
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    candidate.rollback().unwrap();
    own.check().unwrap();
    let mut next = bound(own.as_ref());
    assert_eq!(
        next.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    next.rollback().unwrap();
    drop(own);
    drop(remaining);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_connection_exclusion_commit_reply_resolves_original_effect_once() {
    let cluster = Cluster::new_sql();
    let source = connection(&cluster);
    let mut candidate = bound(source.as_ref());
    let id = candidate.id();
    assert_eq!(
        candidate.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    candidate
        .put(1, b"connection-exclusion/a", b"once")
        .unwrap();
    drop(source);
    mako_kv::runtime::drop_next_commit_reply();
    let error = candidate.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut after = begin(&cluster);
    assert_eq!(
        after.exclude_connections().unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(
        after.get(1, b"connection-exclusion/a").unwrap().unwrap(),
        b"once"
    );
    after.rollback().unwrap();
}

#[test]
fn pending_connection_cannot_begin_work_and_raw_exclusion_refuses_without_poisoning() {
    let cluster = Cluster::new_sql();
    let mut seed = begin(&cluster);
    let source = seed.export_connection().unwrap();
    assert_eq!(
        source.begin_session().err().unwrap().kind(),
        ErrorKind::Busy
    );
    seed.rollback().unwrap();
    bound(source.as_ref()).rollback().unwrap();
    drop(source);
    drop(cluster);
    let cluster = Cluster::new();
    let mut raw = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    assert_eq!(
        raw.exclude_connections().unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    raw.put(1, b"raw-key", b"still-valid").unwrap();
    raw.commit().unwrap();
}
