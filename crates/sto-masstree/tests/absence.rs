#![cfg(mtree_native_integration)]
use masstree::{Error as NativeError, Runtime as NativeRuntime, RuntimeConfig as NativeConfig};
use sto_core::{CommitOutcome, Runtime, RuntimeConfig, TxnCell};
use sto_masstree::{ScanDirection, ScanRequest, Table, TableConfig};

fn committed(result: CommitOutcome) {
    assert!(matches!(result, CommitOutcome::Committed(_)), "{result:?}");
}

#[test]
fn absent_points_survive_unrelated_insertions_and_splits_without_allocating_rows() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        let table = Table::new(
            &runtime,
            &native,
            &native_worker,
            TableConfig::new()
                .with_record_local_versions(local)
                .with_max_retained_records(80),
        )
        .unwrap();
        let mut reader = worker.begin().unwrap();
        let mut buffer = b"discard".to_vec();
        assert!(table
            .get(&mut reader, &native_worker, b"absent/a")
            .unwrap()
            .is_none());
        assert!(!table
            .get_into(&mut reader, &native_worker, b"absent/b", &mut buffer)
            .unwrap());
        assert!(buffer.is_empty());
        assert!(table
            .remove(&mut reader, &native_worker, b"absent/c")
            .unwrap()
            .is_none());
        assert_eq!(table.len(), 0);
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let native_worker = native.attach().unwrap();
                    let mut worker = runtime.attach().unwrap();
                    let mut writer = worker.begin().unwrap();
                    // Filling the complete capacity proves absent reads consumed none.
                    // These inserts also force multiple native leaf splits.
                    for i in 0..80u8 {
                        table.put(&mut writer, &native_worker, &[i], &[i]).unwrap();
                    }
                    committed(writer.commit().unwrap());
                })
                .join()
                .unwrap()
        });
        committed(reader.commit().unwrap());
        assert_eq!(table.len(), 80);
    }
}

#[test]
fn missing_points_accept_aborted_allocation_and_their_own_later_insertion() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        let table = Table::new(
            &runtime,
            &native,
            &native_worker,
            TableConfig::new().with_record_local_versions(local),
        )
        .unwrap();
        let mut reader = worker.begin().unwrap();
        assert!(table
            .get(&mut reader, &native_worker, b"aborted")
            .unwrap()
            .is_none());
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let native_worker = native.attach().unwrap();
                    let mut worker = runtime.attach().unwrap();
                    let mut writer = worker.begin().unwrap();
                    table
                        .put(&mut writer, &native_worker, b"aborted", b"private")
                        .unwrap();
                    writer.abort();
                })
                .join()
                .unwrap()
        });
        committed(reader.commit().unwrap());
        let cell = TxnCell::new(&runtime, 0_u8).unwrap();
        for mixed in [false, true] {
            let key = if mixed {
                b"mixed".as_slice()
            } else {
                b"own".as_slice()
            };
            let mut writer = worker.begin().unwrap();
            assert!(table
                .get(&mut writer, &native_worker, key)
                .unwrap()
                .is_none());
            assert!(table
                .put(&mut writer, &native_worker, key, b"committed")
                .unwrap()
                .is_none());
            // A second adapter forces generic commit and its predicate upgrade.
            if mixed {
                cell.set(&mut writer, 1).unwrap();
            }
            committed(writer.commit().unwrap());
            let mut verify = worker.begin().unwrap();
            assert_eq!(
                table
                    .get(&mut verify, &native_worker, key)
                    .unwrap()
                    .as_deref(),
                Some(&b"committed"[..])
            );
            committed(verify.commit().unwrap());
        }
    }
}

#[test]
fn missing_points_reject_foreign_publication_and_aba() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        for aba in [false, true] {
            let table = Table::new(
                &runtime,
                &native,
                &native_worker,
                TableConfig::new().with_record_local_versions(local),
            )
            .unwrap();
            let mut reader = worker.begin().unwrap();
            assert!(table
                .get(&mut reader, &native_worker, b"same")
                .unwrap()
                .is_none());
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let native_worker = native.attach().unwrap();
                        let mut worker = runtime.attach().unwrap();
                        let mut writer = worker.begin().unwrap();
                        table
                            .put(&mut writer, &native_worker, b"same", b"published")
                            .unwrap();
                        committed(writer.commit().unwrap());
                        if aba {
                            let mut writer = worker.begin().unwrap();
                            table.remove(&mut writer, &native_worker, b"same").unwrap();
                            committed(writer.commit().unwrap());
                        }
                    })
                    .join()
                    .unwrap()
            });
            assert!(matches!(
                reader.commit().unwrap(),
                CommitOutcome::Aborted(_)
            ));
        }
    }
}

#[test]
fn absence_validation_retains_native_attachment_until_transaction_completion() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let table = Table::new(&runtime, &native, &native_worker, TableConfig::new()).unwrap();
    let mut worker = runtime.attach().unwrap();
    let mut reader = worker.begin().unwrap();
    assert!(table
        .get(&mut reader, &native_worker, b"absent")
        .unwrap()
        .is_none());
    drop(native_worker);
    assert!(matches!(native.attach(), Err(NativeError::DuplicateWorker)));
    committed(reader.commit().unwrap());
    native.attach().unwrap().quiesce().unwrap();
}

#[test]
fn range_absence_still_rejects_inserted_phantoms() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        let table = Table::new(
            &runtime,
            &native,
            &native_worker,
            TableConfig::new().with_record_local_versions(local),
        )
        .unwrap();
        let mut reader = worker.begin().unwrap();
        assert!(table
            .scan(
                &mut reader,
                &native_worker,
                ScanRequest::new(ScanDirection::Forward, 1)
            )
            .unwrap()
            .is_empty());
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let native_worker = native.attach().unwrap();
                    let mut worker = runtime.attach().unwrap();
                    let mut writer = worker.begin().unwrap();
                    table
                        .put(&mut writer, &native_worker, b"phantom", b"published")
                        .unwrap();
                    committed(writer.commit().unwrap());
                })
                .join()
                .unwrap()
        });
        assert!(matches!(
            reader.commit().unwrap(),
            CommitOutcome::Aborted(_)
        ));
    }
}

#[test]
fn missing_point_rejects_a_foreign_locked_but_unpublished_insert() {
    struct HoldInstall {
        ready: std::sync::mpsc::SyncSender<()>,
        release: std::sync::mpsc::Receiver<()>,
    }
    impl sto_core::CommitHook for HoldInstall {
        fn reserve_upper_metadata(&mut self) -> Result<(), sto_core::CommitHookError> {
            Ok(())
        }
        fn pre_install(&mut self) -> Result<(), sto_core::CommitHookError> {
            self.ready.send(()).unwrap();
            self.release
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            Ok(())
        }
        fn post_install(&mut self) {}
    }
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        let table = Table::new(
            &runtime,
            &native,
            &native_worker,
            TableConfig::new().with_record_local_versions(local),
        )
        .unwrap();
        let mut reader = worker.begin().unwrap();
        assert!(table
            .get(&mut reader, &native_worker, b"locked")
            .unwrap()
            .is_none());
        let (ready, observed) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        std::thread::scope(|scope| {
            let table = &table;
            let native = &native;
            let runtime = &runtime;
            let writer = scope.spawn(move || {
                let native_worker = native.attach().unwrap();
                let mut worker = runtime.attach().unwrap();
                let mut txn = worker.begin().unwrap();
                table
                    .put(&mut txn, &native_worker, b"locked", b"new")
                    .unwrap();
                committed(
                    txn.commit_with_hook(&mut HoldInstall {
                        ready,
                        release: released,
                    })
                    .unwrap(),
                );
            });
            observed
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            let result = reader.commit().unwrap();
            release.send(()).unwrap();
            writer.join().unwrap();
            assert!(matches!(result, CommitOutcome::Aborted(_)), "{result:?}");
        });
    }
}

#[test]
fn retained_missing_points_keep_the_original_dependency_across_repeated_reads() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let native_worker = native.attach().unwrap();
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = runtime.attach().unwrap();
    for local in [false, true] {
        for same_key in [false, true] {
            let budget = sto_masstree::rows::Budget::new(u64::MAX).unwrap();
            let table = Table::with_budget(
                &runtime,
                &native,
                &native_worker,
                TableConfig::new().with_record_local_versions(local),
                &budget,
            )
            .unwrap();
            let cut = budget.capture().unwrap();
            let mut reader = worker.begin().unwrap();
            let mut buffer = vec![1];
            for _ in 0..3 {
                assert!(table
                    .get_at(&mut reader, &native_worker, b"missing", &cut)
                    .unwrap()
                    .value
                    .is_none());
                assert!(!table
                    .get_into(&mut reader, &native_worker, b"missing", &mut buffer)
                    .unwrap());
                assert!(buffer.is_empty());
                assert!(table
                    .remove(&mut reader, &native_worker, b"missing")
                    .unwrap()
                    .is_none());
            }
            assert_eq!(table.len(), 0);
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let native_worker = native.attach().unwrap();
                        let mut worker = runtime.attach().unwrap();
                        let mut writer = worker.begin().unwrap();
                        let key = if same_key {
                            b"missing".as_slice()
                        } else {
                            b"unrelated".as_slice()
                        };
                        table
                            .put(&mut writer, &native_worker, key, b"published")
                            .unwrap();
                        committed(writer.commit().unwrap());
                    })
                    .join()
                    .unwrap();
            });
            assert!(table
                .get_at(&mut reader, &native_worker, b"missing", &cut)
                .unwrap()
                .value
                .is_none());
            // Exported reads retain the cut independently of the transaction outcome.
            assert!(table
                .snapshot_get(&native_worker, b"missing", &cut)
                .unwrap()
                .value
                .is_none());
            let result = reader.commit().unwrap();
            assert_eq!(
                matches!(result, CommitOutcome::Aborted(_)),
                same_key,
                "{result:?}"
            );
            assert!(table
                .snapshot_get(&native_worker, b"missing", &cut)
                .unwrap()
                .value
                .is_none());
        }
    }
}
