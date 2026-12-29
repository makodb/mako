use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_rocksdb::{
    distributed::{Prefix, Row},
    Database, Position, RequestId,
};
fn row(value: Option<&[u8]>, time: CommitTime) -> Row {
    Row {
        table: 1,
        key: b"k".to_vec(),
        value: value.map(<[u8]>::to_vec),
        commit_time: time,
    }
}
#[test]
fn external_batch_recovery_checkpoint_and_profile() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("db");
    let db = Database::open_distributed(&root, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.bind_distributed_identity(b"schema").unwrap();
    let position = Position { index: 1, term: 1 };
    let prefix = Prefix {
        position,
        fingerprint: [3; 32],
    };
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"k", b"v").unwrap();
    let mut prepared = tx
        .prepare(RequestId {
            client: 1,
            sequence: 1,
        })
        .unwrap();
    prepared.certify().unwrap();
    prepared.admit_distributed(commit(10)).unwrap();
    assert!(db.distributed_page(1, None, 8).unwrap().0.is_empty());
    db.apply_distributed(
        Some(&prefix),
        &[row(Some(b"v"), commit(10))],
        &vec![(b"decision".to_vec(), b"commit".to_vec())],
    )
    .unwrap();
    prepared.complete_distributed(commit(10)).unwrap();
    drop(prepared);
    drop(worker);
    db.apply_distributed(Some(&prefix), &[row(Some(b"v"), commit(10))], &Vec::new())
        .unwrap();
    let checkpoint = dir.path().join("checkpoint");
    db.create_checkpoint(&checkpoint, position).unwrap();
    drop(db);
    assert!(Database::open(&root, 7, true).is_err());
    let db = Database::open_distributed(&root, 7, true).unwrap();
    assert_eq!(db.distributed_clock().unwrap(), commit(10).timestamp());
    assert_eq!(
        db.distributed_metadata().unwrap(),
        vec![(b"decision".to_vec(), b"commit".to_vec())]
    );
    assert_eq!(
        db.distributed_page(1, None, 8).unwrap().0,
        vec![row(Some(b"v"), commit(10))]
    );
    let target = Database::open_distributed(dir.path().join("target"), 7, true).unwrap();
    target.validate_checkpoint(&checkpoint, position).unwrap();
    target.publish_checkpoint(&checkpoint, position).unwrap();
    assert_eq!(
        target.distributed_identity().unwrap().as_deref(),
        Some(b"schema".as_slice())
    );
    assert_eq!(
        target.distributed_metadata().unwrap(),
        db.distributed_metadata().unwrap()
    );
    let delete = Prefix {
        position: Position { index: 2, term: 1 },
        fingerprint: [4; 32],
    };
    target
        .apply_distributed(Some(&delete), &[row(None, commit(11))], &Vec::new())
        .unwrap();
    target
        .apply_distributed(None, &[row(Some(b"v"), commit(10))], &Vec::new())
        .unwrap();
    assert_eq!(target.distributed_clock().unwrap(), commit(11).timestamp());
    assert_eq!(target.count(1).unwrap(), 0);
    assert_eq!(
        target.distributed_page(1, None, 8).unwrap().0,
        vec![row(None, commit(11))]
    );
}
#[cfg(feature = "test-hooks")]
#[test]
fn ambiguous_external_batch_keeps_rows_and_metadata_together() {
    for (fault, applied) in [
        (sto_rocksdb::ApplyFault::BeforeBatch, false),
        (sto_rocksdb::ApplyFault::AfterBatch, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_distributed(dir.path(), 3, true).unwrap();
        db.distributed_table(1).unwrap();
        let prefix = Prefix {
            position: Position { index: 1, term: 1 },
            fingerprint: [5; 32],
        };
        db.inject_apply_fault(fault);
        assert!(db
            .apply_distributed(
                Some(&prefix),
                &[row(Some(b"v"), commit(10))],
                &vec![(b"prepared".to_vec(), b"yes".to_vec())]
            )
            .is_err());
        assert!(db.is_fenced());
        drop(db);
        let db = Database::open_distributed(dir.path(), 3, true).unwrap();
        assert_eq!(db.applied().unwrap().index, u64::from(applied));
        assert_eq!(
            !db.distributed_page(1, None, 8).unwrap().0.is_empty(),
            applied
        );
        assert_eq!(!db.distributed_metadata().unwrap().is_empty(), applied);
        db.apply_distributed(
            Some(&prefix),
            &[row(Some(b"v"), commit(10))],
            &vec![(b"prepared".to_vec(), b"yes".to_vec())],
        )
        .unwrap();
    }
}

fn prefix(index: u64) -> Prefix {
    Prefix {
        position: Position {
            index,
            term: index.div_ceil(2),
        },
        fingerprint: [index as u8; 32],
    }
}
#[cfg(feature = "test-hooks")]
#[test]
fn multiple_log_positions_materialize_as_one_atomic_prefix() {
    use sto_rocksdb::distributed::Batch;
    for (fault, applied) in [
        (Some(sto_rocksdb::ApplyFault::BeforeBatch), false),
        (Some(sto_rocksdb::ApplyFault::AfterBatch), true),
        (None, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_distributed(dir.path(), 7, true).unwrap();
        db.distributed_table(1).unwrap();
        let prefixes = [prefix(1), prefix(2), prefix(3)];
        let rows = [
            vec![row(Some(b"first"), commit(2))],
            vec![row(None, commit(3))],
            vec![row(Some(b"last"), commit(4))],
        ];
        let metadata = [
            vec![(b"state".to_vec(), b"begin".to_vec())],
            vec![(b"state".to_vec(), b"prepared".to_vec())],
            vec![(b"state".to_vec(), b"complete".to_vec())],
        ];
        let batches = (0..3)
            .map(|i| Batch {
                prefix: &prefixes[i],
                rows: &rows[i],
                metadata: &metadata[i],
            })
            .collect::<Vec<_>>();
        if let Some(fault) = fault {
            db.inject_apply_fault(fault);
        }
        assert_eq!(
            db.apply_distributed_batch(&batches).is_ok(),
            fault.is_none()
        );
        drop(db);
        let db = Database::open_distributed(dir.path(), 7, true).unwrap();
        assert_eq!(db.applied().unwrap().index, if applied { 3 } else { 0 });
        assert_eq!(db.count(1).unwrap(), u64::from(applied));
        assert_eq!(
            db.entry_history().unwrap().len(),
            if applied { 3 } else { 0 }
        );
        assert_eq!(
            db.distributed_metadata().unwrap(),
            if applied {
                metadata[2].clone()
            } else {
                Vec::new()
            }
        );
        db.apply_distributed_batch(&batches).unwrap();
        assert_eq!(
            db.distributed_page(1, None, 16).unwrap().0,
            vec![row(Some(b"last"), commit(4))]
        );
        assert_eq!(db.count(1).unwrap(), 1);
        db.apply_distributed_batch(&batches).unwrap();
        let changed = Prefix {
            position: prefixes[1].position,
            fingerprint: [99; 32],
        };
        let altered = [
            Batch {
                prefix: &prefixes[0],
                rows: &rows[0],
                metadata: &metadata[0],
            },
            Batch {
                prefix: &changed,
                rows: &rows[1],
                metadata: &metadata[1],
            },
            Batch {
                prefix: &prefixes[2],
                rows: &rows[2],
                metadata: &metadata[2],
            },
        ];
        assert!(db.apply_distributed_batch(&altered).is_err());
    }
}
#[test]
fn materialization_rejects_gaps_overlap_and_hidden_intermediate_conflicts() {
    use sto_rocksdb::distributed::Batch;
    for mode in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_distributed(dir.path(), 7, true).unwrap();
        db.distributed_table(1).unwrap();
        let prefixes = [prefix(1), prefix(2), prefix(3)];
        let rows = [
            vec![row(Some(b"first"), commit(2))],
            vec![row(Some(b"changed"), commit(2))],
            vec![row(Some(b"later"), commit(3))],
        ];
        let meta = Vec::new();
        let ids: &[usize] = match mode {
            0 => &[0, 2],
            1 => {
                db.apply_distributed(Some(&prefixes[0]), &rows[0], &meta)
                    .unwrap();
                &[0, 1]
            }
            _ => &[0, 1, 2],
        };
        let batches = ids
            .iter()
            .map(|i| Batch {
                prefix: &prefixes[*i],
                rows: &rows[*i],
                metadata: &meta,
            })
            .collect::<Vec<_>>();
        assert!(db.apply_distributed_batch(&batches).is_err());
        let expected = u64::from(mode == 1);
        drop(db);
        let db = Database::open_distributed(dir.path(), 7, true).unwrap();
        assert_eq!(db.applied().unwrap().index, expected);
        assert_eq!(db.count(1).unwrap(), expected);
    }
}

fn commit(physical: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + physical, 123, 29).unwrap(),
        DistributedTerm::new(12345).unwrap(),
    )
}

#[test]
fn strict_vote_includes_deletion_and_origin_and_freezes_the_first_yes() {
    use sto_rocksdb::Error;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, false).unwrap();
    db.distributed_table(1).unwrap();
    let deleted = commit(10);
    let at = |origin, term| {
        CommitTime::new(
            deleted.timestamp().with_origin(origin).unwrap(),
            DistributedTerm::new(term).unwrap(),
        )
    };
    db.apply_distributed(Some(&prefix(1)), &[row(None, deleted)], &vec![])
        .unwrap();

    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert_eq!(tx.get(1, b"k").unwrap(), None);
    assert_eq!(tx.distributed_time(1, b"k").unwrap(), deleted);
    tx.put(1, b"k", b"").unwrap();
    let mut p = tx
        .prepare(RequestId {
            client: 7,
            sequence: 1,
        })
        .unwrap();
    let next = at(30, 1);
    assert!(matches!(
        p.admit_distributed(next),
        Err(Error::InvalidState(_))
    ));
    p.certify().unwrap();
    for stale in [commit(9), at(28, u32::MAX), deleted, at(29, u32::MAX)] {
        assert!(matches!(
            p.admit_distributed(stale),
            Err(Error::StaleCommitTime)
        ));
        assert!(p.bytes().is_err());
        assert_eq!(db.applied().unwrap(), prefix(1).position);
        assert!(db.distributed_metadata().unwrap().is_empty());
    }
    assert!(!db.is_fenced());
    p.admit_distributed(next).unwrap();
    let redo = p.bytes().unwrap().to_owned();
    p.admit_distributed(next).unwrap();
    for changed in [at(30, 2), commit(11)] {
        assert!(matches!(
            p.admit_distributed(changed),
            Err(Error::InvalidState(_))
        ));
        assert!(matches!(
            p.install_distributed(changed),
            Err(Error::InvalidState(_))
        ));
        assert_eq!(p.bytes().unwrap(), redo);
    }
    // Direct replay cannot write through a vote or advance protocol metadata.
    let contender = row(Some(b"other"), commit(12));
    assert!(matches!(
        db.apply_distributed(None, &[contender], &vec![(vec![7], vec![8])]),
        Err(Error::Conflict)
    ));
    assert!(db.distributed_metadata().unwrap().is_empty());
    assert_eq!(db.count(1).unwrap(), 0);
    assert!(!db.is_fenced());
    // A durable completion publishes before the participant releases its locks.
    let installed = row(Some(b""), next);
    db.apply_distributed(Some(&prefix(2)), std::slice::from_ref(&installed), &vec![])
        .unwrap();
    p.install_distributed(next).unwrap();
    drop(p);
    assert_eq!(db.count(1).unwrap(), 1);
    assert_eq!(
        db.snapshot_get(1, b"k", deleted.timestamp()).unwrap(),
        row(None, deleted)
    );
    assert_eq!(
        db.snapshot_get(1, b"k", next.timestamp()).unwrap(),
        installed
    );
    assert_eq!(db.distributed_clock().unwrap(), next.timestamp());
}

#[test]
fn raw_replay_observes_a_held_predicate_even_on_an_absent_key() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, false).unwrap();
    db.distributed_table(1).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert!(tx.scan(1, b"", None, 1).unwrap().is_empty());
    let mut scan = tx
        .prepare(RequestId {
            client: 1,
            sequence: 1,
        })
        .unwrap();
    scan.certify().unwrap();
    let rows = [row(Some(b"v"), commit(1))];
    assert!(matches!(
        db.apply_distributed(None, &rows, &vec![]),
        Err(sto_rocksdb::Error::Conflict)
    ));
    scan.complete_read_only().unwrap();
    drop(scan);
    db.apply_distributed(None, &rows, &vec![]).unwrap();
    assert_eq!(db.count(1).unwrap(), 1);
}

#[test]
fn first_time_position_checks_each_preceding_effect_in_the_atomic_batch() {
    use sto_rocksdb::{distributed::Batch, Error};
    let low = row(Some(b"first"), commit(10));
    let high = row(None, commit(30));
    let wrong_term = row(
        Some(b"first"),
        CommitTime::new(commit(10).timestamp(), Default::default()),
    );
    for (bad, conflict) in [
        (low.clone(), false),
        (high.clone(), false),
        (row(Some(b"late"), commit(20)), false),
        (row(Some(b"changed"), commit(10)), true),
        (row(Some(b""), commit(30)), true),
        (wrong_term, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_distributed(dir.path(), 7, false).unwrap();
        db.distributed_table(1).unwrap();
        let entries = [prefix(1), prefix(2), prefix(3)];
        let metadata = vec![(vec![9], vec![8])];
        let rows = [&low, &high, &bad];
        let commands = (0..3)
            .map(|i| Batch {
                prefix: &entries[i],
                rows: std::slice::from_ref(rows[i]),
                metadata: &metadata,
            })
            .collect::<Vec<_>>();
        let err = db.apply_distributed_batch(&commands).unwrap_err();
        if conflict {
            assert!(matches!(err, Error::Corruption(_)), "{err:?}");
        } else {
            assert!(matches!(err, Error::StaleCommitTime), "{err:?}");
        }
        assert!(db.is_fenced());
        drop(db);
        let db = Database::open_distributed(dir.path(), 7, false).unwrap();
        assert_eq!(db.applied().unwrap(), Position::default());
        assert_eq!(db.count(1).unwrap(), 0);
        assert!(db.distributed_metadata().unwrap().is_empty());
        assert_eq!(db.distributed_clock().unwrap(), MakoTimestamp::ZERO);
        assert_eq!(
            db.snapshot_get(1, b"k", commit(10).timestamp())
                .unwrap()
                .commit_time,
            CommitTime::ZERO
        );
        db.apply_distributed_batch(&commands[..2]).unwrap();
        db.apply_distributed_batch(&commands[..2]).unwrap();
        assert_eq!(
            db.snapshot_get(1, b"k", commit(10).timestamp()).unwrap(),
            low
        );
        assert_eq!(db.snapshot_get(1, b"k", MakoTimestamp::MAX).unwrap(), high);
        assert_eq!(db.count(1).unwrap(), 0);
        // A claimed duplicate with the right fingerprint and a changed effect fails.
        assert!(matches!(
            db.apply_distributed(Some(&entries[0]), &[row(None, commit(10))], &metadata),
            Err(Error::Corruption(_))
        ));
    }
}

#[test]
fn bootstrap_alone_accepts_zero_and_stops_at_the_first_log_position() {
    use sto_rocksdb::Error;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, false).unwrap();
    let zero = row(Some(b"seed"), CommitTime::ZERO);
    assert!(matches!(
        db.apply_distributed(None, std::slice::from_ref(&zero), &vec![]),
        Err(Error::InvalidCommand(_))
    ));
    let invalid = CommitTime::new(MakoTimestamp::ZERO, DistributedTerm::new(1).unwrap());
    for bad in [row(None, CommitTime::ZERO), row(Some(b""), invalid)] {
        assert!(matches!(
            db.bootstrap_distributed(&[bad]),
            Err(Error::InvalidCommand(_))
        ));
    }
    assert!(!db.is_fenced());
    let mut deleted = row(None, commit(1));
    deleted.table = 2;
    let seed = [zero.clone(), deleted.clone()];
    db.bootstrap_distributed(&seed).unwrap();
    db.bootstrap_distributed(&seed).unwrap();
    assert_eq!(db.applied().unwrap(), Position::default());
    assert_eq!(db.count(1).unwrap(), 1);
    assert_eq!(db.count(2).unwrap(), 0);
    assert_eq!(db.distributed_page(2, None, 1).unwrap().0, vec![deleted]);
    db.apply_distributed(Some(&prefix(1)), &[row(None, commit(2))], &vec![])
        .unwrap();
    let mut extra = zero.clone();
    extra.table = 3;
    assert!(matches!(
        db.bootstrap_distributed(&[extra]),
        Err(Error::InvalidCommand(_))
    ));
    assert!(matches!(db.count(3), Err(Error::UnknownTable(3))));
    assert_eq!(
        db.snapshot_get(1, b"k", commit(1).timestamp()).unwrap(),
        zero
    );
    assert_eq!(
        db.snapshot_get(1, b"k", commit(2).timestamp()).unwrap(),
        row(None, commit(2))
    );
    assert_eq!(db.count(1).unwrap(), 0);
}

#[test]
fn direct_replay_between_observation_and_lock_invalidates_the_proposed_write() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, false).unwrap();
    db.distributed_table(1).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"k", b"proposal").unwrap();
    let deletion = row(None, commit(12));
    db.apply_distributed(None, std::slice::from_ref(&deletion), &vec![])
        .unwrap();
    let mut p = tx
        .prepare(RequestId {
            client: 1,
            sequence: 1,
        })
        .unwrap();
    assert!(matches!(p.certify(), Err(sto_rocksdb::Error::Conflict)));
    assert!(matches!(
        p.admit_distributed(commit(13)),
        Err(sto_rocksdb::Error::InvalidState(_))
    ));
    assert!(p.bytes().is_err());
    drop(p);
    assert!(!db.is_fenced());
    assert_eq!(
        db.snapshot_get(1, b"k", MakoTimestamp::MAX).unwrap(),
        deletion
    );
    assert_eq!(db.applied().unwrap(), Position::default());
    assert_eq!(db.count(1).unwrap(), 0);
}

#[test]
fn delayed_decided_owner_finishes_after_the_next_leaders_delete() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, false).unwrap();
    db.distributed_table(1).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"k", b"before").unwrap();
    let mut p = tx
        .prepare(RequestId {
            client: 7,
            sequence: 1,
        })
        .unwrap();
    let first = row(Some(b"before"), commit(10));
    p.certify().unwrap();
    p.admit_distributed(first.commit_time).unwrap();
    db.apply_distributed(Some(&prefix(1)), std::slice::from_ref(&first), &vec![])
        .unwrap();

    // The original vote was installed, but the worker has not been notified.
    let mut next = prefix(2);
    next.position.term += 1;
    let deletion = row(None, commit(20));
    db.apply_distributed(Some(&next), std::slice::from_ref(&deletion), &vec![])
        .unwrap();
    p.install_distributed(first.commit_time).unwrap();
    drop(p);
    assert_eq!(db.applied().unwrap(), next.position);
    assert_eq!(db.count(1).unwrap(), 0);
    assert_eq!(
        db.distributed_clock().unwrap(),
        deletion.commit_time.timestamp()
    );
    assert_eq!(
        db.snapshot_get(1, b"k", commit(10).timestamp()).unwrap(),
        first
    );
    assert_eq!(
        db.snapshot_get(1, b"k", MakoTimestamp::MAX).unwrap(),
        deletion
    );

    // The delayed notification must not roll back the observed generation.
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"k", b"again").unwrap();
    let mut p = tx
        .prepare(RequestId {
            client: 7,
            sequence: 2,
        })
        .unwrap();
    p.certify().unwrap();
    assert!(matches!(
        p.admit_distributed(deletion.commit_time),
        Err(sto_rocksdb::Error::StaleCommitTime)
    ));
    p.admit_distributed(commit(21)).unwrap();
    p.install_distributed(commit(21)).unwrap();
    assert_eq!(db.count(1).unwrap(), 1);
    assert_eq!(
        db.snapshot_get(1, b"k", MakoTimestamp::MAX).unwrap(),
        row(Some(b"again"), commit(21))
    );
}

#[test]
fn zero_time_bootstrap_rejects_different_bytes_without_publishing_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let seed = row(Some(b"first"), CommitTime::ZERO);
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.bootstrap_distributed(std::slice::from_ref(&seed))
        .unwrap();
    drop(db);

    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.bootstrap_distributed(std::slice::from_ref(&seed))
        .unwrap();
    assert_eq!(db.count(1).unwrap(), 1);
    let mut fresh = seed.clone();
    fresh.key = b"earlier-in-page".to_vec();
    let changed = row(Some(b"different"), CommitTime::ZERO);
    assert!(matches!(
        db.bootstrap_distributed(&[fresh, changed]),
        Err(sto_rocksdb::Error::Corruption(message)) if message == "conflicting historical version"
    ));
    assert!(db.is_fenced());
    drop(db);

    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    assert_eq!(db.applied().unwrap(), Position::default());
    assert_eq!(db.count(1).unwrap(), 1);
    assert_eq!(
        db.distributed_page(1, None, 16).unwrap(),
        (vec![seed], true)
    );
}

#[test]
fn staged_checkpoint_must_match_offered_history_before_metadata_or_publication() {
    let root = tempfile::tempdir().unwrap();
    let position = Position { index: 1, term: 3 };
    let image = |name, byte| {
        let path = root.path().join(name);
        let db = Database::open_distributed(&path, 7, true).unwrap();
        db.bind_distributed_identity(b"schema").unwrap();
        db.apply_distributed(
            Some(&Prefix {
                position,
                fingerprint: [byte; 32],
            }),
            &[],
            &vec![(b"decision".to_vec(), vec![byte])],
        )
        .unwrap();
        let artifact = path.with_extension("image");
        db.create_checkpoint(&artifact, position).unwrap();
        artifact
    };
    let first = image("first", 1);
    let next = image("next", 2);
    let path = root.path().join("target");
    let target = Database::open_distributed(&path, 7, true).unwrap();
    target.validate_checkpoint(&first, position).unwrap();
    target.validate_checkpoint(&first, position).unwrap();
    let selector = sto_rocksdb::control_path(&path).join("CURRENT");
    let original = std::fs::read(&selector).unwrap();
    let error = target
        .distributed_checkpoint_state(&next, position, b"schema")
        .unwrap_err();
    assert!(
        matches!(error, sto_rocksdb::Error::Corruption(_)),
        "{error}"
    );
    assert_eq!(target.applied().unwrap(), Position::default());
    assert!(target.publish_checkpoint(&next, position).is_err());
    assert_eq!(std::fs::read(selector).unwrap(), original);
    drop(target);
    let reopened = Database::open_distributed(&path, 7, true).unwrap();
    reopened.publish_checkpoint(&first, position).unwrap();
    assert_eq!(reopened.entry_fingerprint(position.index).unwrap(), [1; 32]);
}
