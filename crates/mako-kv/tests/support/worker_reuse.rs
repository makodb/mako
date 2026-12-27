use super::*;

#[test]
fn long_lived_backend_reuses_workers_without_leaking_transaction_effects() {
    let cluster = Cluster::new();
    let mut previous = None;
    let mut expected = None;
    // Exceed the native engine's lifetime thread-registration capacity while
    // alternating acknowledged commit, explicit abort and abandoned sessions.
    for iteration in 0u64..600 {
        let mut tx = cluster.backend.begin().unwrap();
        let id = tx.id();
        if let Some(old) = previous {
            assert_ne!(id, old);
            assert_eq!(id.worker, old.worker);
        }
        previous = Some(id);
        for table in [1, 2] {
            assert_eq!(tx.get(table, b"reused").unwrap(), expected);
            tx.put(table, b"reused", &iteration.to_be_bytes()).unwrap();
        }
        match iteration % 3 {
            0 => {
                tx.commit().unwrap();
                expected = Some(iteration.to_be_bytes().to_vec());
            }
            1 => tx.rollback().unwrap(),
            _ => drop(tx),
        }
    }
    let mut tx = cluster.backend.begin().unwrap();
    for table in [1, 2] {
        assert_eq!(tx.get(table, b"reused").unwrap(), expected);
    }
    tx.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn panicked_worker_resolves_original_commit_before_lane_reuse() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let reader = tx.export_read_view().unwrap();
    tx.put(1, b"saved", b"committed").unwrap();
    tx.put(2, b"saved", b"committed").unwrap();
    let id = tx.id();
    let pause = mako_kv::runtime::finishing_pause::arm(id).unwrap();
    let commit = std::thread::spawn(move || tx.commit());
    pause.wait_reached();
    let occupied: Vec<_> = (0..3).map(|_| cluster.backend.begin().unwrap()).collect();
    assert!(matches!(cluster.backend.begin(), Err(e) if e.kind() == ErrorKind::Busy));
    pause.fail_worker();
    let error = commit.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(reader.get(1, b"saved").is_err());
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut next = cluster.backend.begin().unwrap();
    assert_eq!(next.id().worker, id.worker);
    assert_ne!(next.id(), id);
    for table in [1, 2] {
        assert_eq!(
            next.get(table, b"saved").unwrap(),
            Some(b"committed".to_vec())
        );
        next.put(table, b"saved", b"private").unwrap();
    }
    next.rollback().unwrap();
    let mut check = cluster.backend.begin().unwrap();
    for table in [1, 2] {
        assert_eq!(
            check.get(table, b"saved").unwrap(),
            Some(b"committed".to_vec())
        );
    }
    check.commit().unwrap();
    for tx in occupied {
        tx.rollback().unwrap();
    }
}
