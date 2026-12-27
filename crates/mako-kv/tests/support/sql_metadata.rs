use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    Outcome, ReaderExclusion, SqlScope,
};

fn scope() -> SqlScope {
    SqlScope::new(1, b"db/".to_vec()).unwrap()
}

#[test]
fn sql_metadata_read_certifies_committed_bytes_without_reader_or_connection_claims() {
    let cluster = Cluster::new_sql();
    let mut seed =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap();
    seed.put(1, b"db/header", b"committed").unwrap();
    seed.commit().unwrap();
    for commit in [false, true] {
        let mut owner =
            StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap();
        let owner_id = owner.id();
        owner.put(1, b"db/header", b"private").unwrap();
        assert_eq!(owner.exclude_readers().unwrap(), ReaderExclusion::Granted);
        assert_eq!(
            owner.exclude_connections().unwrap(),
            ReaderExclusion::Granted
        );
        let read = cluster
            .backend
            .read_sql_metadata(scope(), b"db/header")
            .unwrap();
        assert_eq!(read.value, Some(b"committed".to_vec()));
        assert_ne!(read.transaction, owner_id);
        assert_eq!(
            cluster.backend.resolve(read.transaction).unwrap(),
            Outcome::Commit
        );
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(), b"db/absent")
                .unwrap()
                .value,
            None
        );
        assert_eq!(
            StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default())
                .err()
                .unwrap()
                .kind(),
            ErrorKind::Busy
        );
        assert_eq!(owner.id(), owner_id);
        assert_eq!(owner.exclude_readers().unwrap(), ReaderExclusion::Granted);
        assert_eq!(
            owner.exclude_connections().unwrap(),
            ReaderExclusion::Granted
        );
        if commit {
            owner.commit().unwrap();
        } else {
            owner.rollback().unwrap();
        }
        assert_eq!(
            cluster
                .backend
                .read_sql_metadata(scope(), b"db/header")
                .unwrap()
                .value,
            Some(if commit {
                b"private".to_vec()
            } else {
                b"committed".to_vec()
            })
        );
    }
    assert_eq!(
        cluster
            .backend
            .read_sql_metadata(scope(), b"other/header")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    let mut raw = cluster.backend.begin().unwrap();
    assert_eq!(
        raw.get(1, b"db/header").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    raw.rollback().unwrap();
}

#[test]
fn sql_metadata_read_rejects_raw_table_ownership() {
    let cluster = Cluster::new();
    assert_eq!(
        cluster
            .backend
            .read_sql_metadata(scope(), b"db/header")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_metadata_read_lost_completion_does_not_publish_a_value_or_replay_the_attempt() {
    let cluster = Cluster::new_sql();
    let mut seed =
        StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap();
    seed.put(1, b"db/header", b"committed").unwrap();
    seed.commit().unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = cluster
        .backend
        .read_sql_metadata(scope(), b"db/header")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let original = error.transaction_id().unwrap();
    assert_eq!(cluster.backend.resolve(original).unwrap(), Outcome::Commit);
    let later = cluster
        .backend
        .read_sql_metadata(scope(), b"db/header")
        .unwrap();
    assert_ne!(later.transaction, original);
    assert_eq!(later.value, Some(b"committed".to_vec()));
    assert_eq!(cluster.backend.resolve(original).unwrap(), Outcome::Commit);
}
