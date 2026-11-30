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

#[test]
fn generation_counts_each_published_mutation_in_a_batch_and_survives_replay() {
    use sto_rocksdb::distributed::Batch;
    let path = tempfile::tempdir().unwrap().keep();
    eprintln!("publication counter fixture: {}", path.display());
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin().unwrap();
    let before = reader.read_view_facts().unwrap().captured_generation;
    let original = reader.export_read_view().unwrap();
    let prefixes = [prefix(1), prefix(2), prefix(3)];
    let rows = [
        vec![
            publication_row(b"a", Some(b"a"), 20),
            publication_row(b"b", Some(b"b"), 20),
        ],
        vec![publication_row(b"a", Some(b"a"), 30)],
        vec![
            publication_row(b"a", None, 40),
            publication_row(b"c", None, 40),
        ],
    ];
    let metadata = Vec::new();
    let batches = (0..3)
        .map(|i| Batch {
            prefix: &prefixes[i],
            rows: &rows[i],
            metadata: &metadata,
        })
        .collect::<Vec<_>>();
    db.apply_distributed_batch(&batches).unwrap();
    let facts = reader.read_view_facts().unwrap();
    assert_eq!(facts.captured_generation, before);
    assert_eq!(facts.current_generation, before + 5);
    assert_eq!(original.get(1, b"b").unwrap().value, None);
    db.apply_distributed_batch(&batches).unwrap();
    assert_eq!(
        reader.read_view_facts().unwrap().current_generation,
        before + 5
    );
    // Equal and obsolete logical times publish no new version.
    db.apply_distributed(
        None,
        &[
            publication_row(b"a", Some(b"a"), 30),
            publication_row(b"b", Some(b"b"), 20),
        ],
        &metadata,
    )
    .unwrap();
    assert_eq!(
        reader.read_view_facts().unwrap().current_generation,
        before + 5
    );
    // Metadata-only decisions are not data publications.
    db.apply_distributed(
        Some(&prefix(4)),
        &[],
        &vec![(b"decision".to_vec(), b"read-only".to_vec())],
    )
    .unwrap();
    assert_eq!(
        reader.read_view_facts().unwrap().current_generation,
        before + 5
    );
    let aba_prefixes = [prefix(5), prefix(6)];
    let aba_rows = [
        vec![publication_row(b"b", Some(b"changed"), 50)],
        vec![publication_row(b"b", Some(b"b"), 60)],
    ];
    db.apply_distributed_batch(&[
        Batch {
            prefix: &aba_prefixes[0],
            rows: &aba_rows[0],
            metadata: &metadata,
        },
        Batch {
            prefix: &aba_prefixes[1],
            rows: &aba_rows[1],
            metadata: &metadata,
        },
    ])
    .unwrap();
    assert_eq!(
        reader.read_view_facts().unwrap().current_generation,
        before + 7
    );
    reader.rollback();
    drop(original);
    drop(worker);
    drop(db);
    let db = Database::open_distributed(&path, 7, true).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin().unwrap();
    assert_eq!(
        reader.read_view_facts().unwrap().captured_generation,
        before + 7
    );
    assert_eq!(reader.get(1, b"b").unwrap(), Some(b"b".to_vec()));
    reader.rollback();
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn published_mutation_count_is_atomic_with_rows_across_storage_failure() {
    use sto_rocksdb::distributed::Batch;
    for (fault, applied) in [
        (sto_rocksdb::ApplyFault::BeforeBatch, false),
        (sto_rocksdb::ApplyFault::AfterBatch, true),
    ] {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("publication counter fault fixture: {}", path.display());
        let db = Database::open_distributed(&path, 7, true).unwrap();
        db.distributed_table(1).unwrap();
        let mut worker = db.attach_worker().unwrap();
        let mut reader = worker.begin().unwrap();
        let before = reader.read_view_facts().unwrap().captured_generation;
        let view = reader.export_read_view().unwrap();
        reader.rollback();
        drop(worker);
        let prefixes = [prefix(1), prefix(2)];
        let rows = [
            vec![publication_row(b"a", Some(b"a"), 20)],
            vec![publication_row(b"b", Some(b"b"), 30)],
        ];
        let metadata = Vec::new();
        let batches = (0..2)
            .map(|i| Batch {
                prefix: &prefixes[i],
                rows: &rows[i],
                metadata: &metadata,
            })
            .collect::<Vec<_>>();
        db.inject_apply_fault(fault);
        assert!(db.apply_distributed_batch(&batches).is_err());
        assert!(db.is_fenced());
        assert!(view.check_lifetime().is_err());
        assert!(db.attach_worker().is_err());
        drop(view);
        drop(db);
        let db = Database::open_distributed(&path, 7, true).unwrap();
        let mut worker = db.attach_worker().unwrap();
        let reader = worker.begin().unwrap();
        assert_eq!(
            reader.read_view_facts().unwrap().captured_generation,
            before + 2 * u64::from(applied)
        );
        reader.rollback();
        assert_eq!(db.count(1).unwrap(), 2 * u64::from(applied));
        db.apply_distributed_batch(&batches).unwrap();
        db.apply_distributed_batch(&batches).unwrap();
        let reader = worker.begin().unwrap();
        assert_eq!(
            reader.read_view_facts().unwrap().captured_generation,
            before + 2
        );
        reader.rollback();
        assert_eq!(db.count(1).unwrap(), 2);
        drop(worker);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }
}

fn publication_row(key: &[u8], value: Option<&[u8]>, physical: u64) -> Row {
    Row {
        table: 1,
        key: key.to_vec(),
        value: value.map(Vec::from),
        commit_time: commit(physical),
    }
}

fn commit(physical: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + physical, 123, 29).unwrap(),
        DistributedTerm::new(12345).unwrap(),
    )
}
