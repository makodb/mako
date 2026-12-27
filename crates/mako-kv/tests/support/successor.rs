use super::*;
use mako_kv::staged::{Limits, StagedSession};

#[cfg(feature = "test-hooks")]
#[test]
fn writer_starting_between_the_first_check_and_capture_is_transient() {
    use mako_kv::runtime::successor_pause::{self, Point};
    let cluster = Cluster::new();
    let completed = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    let candidate_pause = successor_pause::arm(reader.id(), Point::BeforeCapture).unwrap();
    let candidate_thread = std::thread::spawn(move || {
        let result = reader.begin_successor();
        (reader, result)
    });
    let candidate = candidate_pause.wait_reached();
    let mut foreign = cluster.backend.begin().unwrap();
    foreign.capture_read_view().unwrap();
    foreign.put(2, b"new", b"pending").unwrap();
    let foreign_pause = mako_runtime::client::completion_pause::arm(foreign.id(), 0).unwrap();
    let foreign_thread = std::thread::spawn(move || foreign.commit());
    foreign_pause
        .wait(std::time::Duration::from_secs(10))
        .unwrap();
    drop(candidate_pause);
    let (mut reader, result) = candidate_thread.join().unwrap();
    assert_eq!(result.err().unwrap().kind(), ErrorKind::TryAgain);
    assert_eq!(reader.get(2, b"new").unwrap(), None);
    let reused = cluster.backend.begin().unwrap();
    assert_eq!(reused.id().worker, candidate.worker);
    reused.rollback().unwrap();
    foreign_pause.resume();
    foreign_thread.join().unwrap().unwrap();
    assert_eq!(
        reader.begin_successor().err().unwrap().kind(),
        ErrorKind::Busy
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn an_unknown_source_never_admits_a_successor_even_after_resolution() {
    let cluster = Cluster::new();
    let mut source = cluster.backend.begin().unwrap();
    source.capture_read_view().unwrap();
    let view = source.export_read_view().unwrap();
    let id = source.id();
    source.put(1, b"a", b"source").unwrap();
    source.put(2, b"b", b"source").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert_eq!(source.commit().unwrap_err().transaction_id(), Some(id));
    for _ in 0..2 {
        let error = view
            .begin_successor()
            .err()
            .expect("unknown source is fenced");
        assert_eq!(error.kind(), ErrorKind::UnknownCommit);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(
            cluster.backend.resolve(id).unwrap(),
            mako_kv::Outcome::Commit
        );
    }
}

#[test]
fn successor_keeps_the_original_sql_table_scope() {
    let cluster = Cluster::new_sql();
    let mut source = cluster.backend.begin_sql(1).unwrap();
    source.capture_read_view().unwrap();
    let view = source.export_read_view().unwrap();
    source.put(1, b"sql", b"old").unwrap();
    source.commit().unwrap();
    let mut successor = view.begin_successor().unwrap();
    assert_eq!(successor.get(1, b"sql").unwrap().unwrap(), b"old");
    assert_eq!(
        successor.get(2, b"raw").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        successor.put(2, b"raw", b"forbidden").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    successor.put(1, b"sql", b"next").unwrap();
    successor.commit().unwrap();
    assert_eq!(view.get(1, b"sql").unwrap(), None);
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(2, b"raw").unwrap(), None);
    check.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn foreign_writes_during_capture_and_after_admission_refuse_without_replacing_the_reader() {
    use mako_kv::runtime::successor_pause::{self, Point};
    let cluster = Cluster::new();
    for point in [Point::BeforeCapture, Point::AfterAdmission] {
        for owner in [1, 2] {
            let mut seed = cluster.backend.begin().unwrap();
            seed.put(owner, b"a", b"old").unwrap();
            seed.commit().unwrap();
            let completed = StagedSession::begin(&cluster.backend, Limits::default())
                .unwrap()
                .commit_retaining();
            completed.result.unwrap();
            let mut reader = completed.reader.unwrap();
            let source = reader.id();
            let pause = successor_pause::arm(source, point).unwrap();
            let thread = std::thread::spawn(move || {
                let result = reader.begin_successor();
                (reader, result)
            });
            let candidate = pause.wait_reached();
            let mut foreign = cluster.backend.begin().unwrap();
            foreign.put(owner, b"a", b"new").unwrap();
            foreign.commit().unwrap();
            drop(pause);
            let (mut reader, result) = thread.join().unwrap();
            let error = result.err().expect("foreign publication must refuse");
            assert_eq!(error.kind(), ErrorKind::Busy);
            assert_eq!(error.transaction_id(), Some(source));
            assert_eq!(reader.get(owner, b"a").unwrap().unwrap(), b"old");
            // An effect-free abort need not register a durable decision. Its
            // joined lane must be reusable and cannot retain private effects.
            let next = cluster.backend.begin().unwrap();
            assert_eq!(next.id().worker, candidate.worker);
            next.rollback().unwrap();
        }
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn pending_remote_writer_returns_transient_busy_then_snapshot_busy_after_publication() {
    let cluster = Cluster::new();
    let completed = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    let mut writer = cluster.backend.begin().unwrap();
    writer.capture_read_view().unwrap();
    writer.put(2, b"remote", b"new").unwrap();
    let pause = mako_runtime::client::completion_pause::arm(writer.id(), 0).unwrap();
    let thread = std::thread::spawn(move || writer.commit());
    pause.wait(std::time::Duration::from_secs(10)).unwrap();
    assert_eq!(
        reader.begin_successor().err().unwrap().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(reader.get(2, b"remote").unwrap(), None);
    pause.resume();
    thread.join().unwrap().unwrap();
    assert_eq!(
        reader.begin_successor().err().unwrap().kind(),
        ErrorKind::Busy
    );
    assert_eq!(reader.get(2, b"remote").unwrap(), None);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_successor_commit_reply_reports_the_new_identity_and_never_replays_the_body() {
    let cluster = Cluster::new();
    let completed = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    let mut next = reader.begin_successor().unwrap();
    let id = next.id();
    assert_ne!(id, reader.id());
    next.put(1, b"a", b"committed").unwrap();
    next.put(2, b"b", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let completed = next.commit_retaining();
    let error = completed.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(completed.reader.is_none());
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut later = cluster.backend.begin().unwrap();
    later.put(1, b"a", b"later").unwrap();
    later.put(2, b"b", b"later").unwrap();
    later.commit().unwrap();
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    assert_eq!(reader.get(1, b"a").unwrap(), None);
    assert_eq!(
        reader.begin_successor().err().unwrap().kind(),
        ErrorKind::Busy
    );
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(1, b"a").unwrap().unwrap(), b"later");
    assert_eq!(check.get(2, b"b").unwrap().unwrap(), b"later");
    check.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn successor_cleanup_outlives_the_original_backend_handle() {
    use std::time::{Duration, Instant};
    let cluster = Cluster::new();
    let completed = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    let next = reader.begin_successor().unwrap();
    let id = next.id();
    let keep_peer_and_directory = cluster.release_backend();
    mako_kv::runtime::drop_next_commit_reply();
    let error = next.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    let deadline = Instant::now() + Duration::from_secs(15);
    let recovered = loop {
        match reader.begin_successor() {
            Ok(tx) if tx.id().worker == id.worker => break tx,
            Ok(tx) => {
                tx.rollback().unwrap();
                assert!(Instant::now() < deadline, "old lane was never reclaimed");
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) if e.kind() == ErrorKind::TryAgain && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("successor recovery lost its worker: {e}"),
        }
    };
    assert_eq!(recovered.id().worker, id.worker);
    recovered.rollback().unwrap();
    drop(reader);
    drop(keep_peer_and_directory);
}

#[cfg(feature = "test-hooks")]
#[test]
fn uncertain_candidate_cleanup_preserves_candidate_identity_after_owner_loss() {
    use mako_kv::runtime::successor_pause::{self, Point};
    use std::time::{Duration, Instant};
    let mut cluster = Cluster::new();
    let completed = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    let original = reader.id();
    let pause = successor_pause::arm(original, Point::AfterAdmission).unwrap();
    let thread = std::thread::spawn(move || {
        let result = reader.begin_successor();
        (reader, result)
    });
    let candidate = pause.wait_reached();
    cluster.stop_peer();
    drop(pause);
    let (mut reader, result) = thread.join().unwrap();
    let error = result.err().expect("lost owner cannot admit a successor");
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(candidate));
    assert_ne!(candidate, original);
    assert!(reader.get(1, b"a").is_err());
    cluster.restart_peer();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match cluster.backend.resolve(candidate) {
            Ok(outcome) => {
                assert_eq!(outcome, mako_kv::Outcome::Abort);
                break;
            }
            Err(e)
                if matches!(e.kind(), ErrorKind::Busy | ErrorKind::UnknownCommit)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("candidate cleanup remained unresolved: {e}"),
        }
    }
    let error = reader
        .begin_successor()
        .err()
        .expect("old export cannot revive");
    assert_eq!(error.transaction_id(), Some(original));
    let mut fresh = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    assert_eq!(fresh.id().worker, candidate.worker);
    fresh.put(2, b"after", b"recovered").unwrap();
    fresh.commit().unwrap();
}
