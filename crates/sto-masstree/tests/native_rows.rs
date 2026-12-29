#![cfg(mtree_native_integration)]
use masstree::{Error, NativeStatus, Runtime, RuntimeConfig, ScanDirection, ScanRequest};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_masstree::rows::{Rows, Value, Visibility};
fn setup() -> (Runtime, masstree::Worker, Rows) {
    let runtime = Runtime::new(RuntimeConfig::new()).unwrap();
    let worker = runtime.attach().unwrap();
    let rows = Rows::new(&runtime, &worker, 16, 4096).unwrap();
    (runtime, worker, rows)
}
fn publish(row: &sto_masstree::rows::Row, bytes: Option<&[u8]>, version: u64, time: CommitTime) {
    let value = Value::new(bytes).unwrap();
    let mut guard = row.lock(0).unwrap();
    let mut write = guard.prepare(&value).unwrap();
    guard.install(&mut write, version, time).unwrap();
    guard.release(1).unwrap();
}
#[test]
fn native_buffers_are_retained_without_copy_and_outlive_rows() {
    let (_, worker, rows) = setup();
    let (row, fresh) = rows.resolve(&worker, b"binary\0key").unwrap();
    assert!(fresh);
    let bytes: Vec<u8> = (0..65537).map(|n| (n % 251) as u8).collect();
    publish(&row, Some(&bytes), 2, commit(10));
    let old = row.read(None, None, false).unwrap();
    let again = row.read(None, None, false).unwrap();
    assert_eq!(
        old.value.bytes().unwrap().as_ptr(),
        again.value.bytes().unwrap().as_ptr()
    );
    publish(&row, Some(b"new"), 3, commit(20));
    assert!(row.check(2, None).is_err());
    drop(again);
    drop(row);
    drop(rows);
    drop(worker);
    assert_eq!(old.value.bytes(), Some(bytes.as_slice()));
}
#[test]
fn locks_abort_and_checkpoint_obey_native_ownership() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"key").unwrap();
    publish(&row, Some(b"old"), 2, commit(10));
    let mut guard = row.lock(4).unwrap();
    assert!(row.lock(5).is_err());
    assert!(row.read(None, None, false).is_err());
    assert_eq!(
        row.read(None, None, true).unwrap().value.bytes(),
        Some(b"old".as_slice())
    );
    let write = guard
        .prepare(&Value::new(Some(b"aborted")).unwrap())
        .unwrap();
    drop(write);
    guard.release(0).unwrap();
    assert_eq!(
        row.read(None, None, false).unwrap().value.bytes(),
        Some(b"old".as_slice())
    );
    assert_eq!(rows.len(), 1);
}
#[test]
fn historical_tombstones_pruning_and_failed_watermarks_are_native() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"history").unwrap();
    publish(&row, Some(b"old"), 2, commit(10));
    publish(&row, None, 3, commit(20));
    publish(&row, Some(b"new"), 4, commit(30));
    let mut visibility = Visibility {
        term: 1,
        stable: [MakoTimestamp::MAX; 10],
        failed: MakoTimestamp::MAX,
    };
    visibility.stable[0] = stamp(10);
    let old = row.read(None, Some(visibility), false).unwrap();
    assert_eq!(old.value.bytes(), Some(b"old".as_slice()));
    visibility.stable[0] = stamp(20);
    let dead = row.read(None, Some(visibility), false).unwrap();
    assert_eq!(dead.commit_time, commit(20));
    assert_eq!(dead.value.bytes(), None);
    rows.advance_floor(stamp(20));
    visibility.stable[0] = stamp(10);
    assert!(row.read(None, Some(visibility), false).is_err());
    // No more writes are needed to collect a cold row. A floor between
    // versions must keep the delete, even after the next overwrite.
    rows.advance_floor(stamp(25));
    visibility.stable[0] = stamp(25);
    let anchor = row.read(None, Some(visibility), false).unwrap();
    assert_eq!(anchor.commit_time, commit(20));
    assert_eq!(anchor.value.bytes(), None);
    publish(&row, Some(b"last"), 5, commit(40));
    assert_eq!(
        row.read(None, Some(visibility), false).unwrap().commit_time,
        commit(20)
    );
    rows.advance_floor(stamp(35));
    visibility.stable[0] = stamp(35);
    let anchor = row.read(None, Some(visibility), false).unwrap();
    assert_eq!(anchor.commit_time, commit(30));
    assert_eq!(anchor.value.bytes(), Some(b"new".as_slice()));
    visibility.stable[0] = stamp(25);
    assert!(row.read(None, Some(visibility), false).is_err());
    visibility.stable[0] = stamp(10);
    assert!(row.read(None, Some(visibility), false).is_err());
    assert_eq!(old.value.bytes(), Some(b"old".as_slice()));
    visibility.stable[0] = MakoTimestamp::MAX;
    visibility.failed = stamp(39);
    assert!(row.read(None, Some(visibility), false).is_err());
}
#[test]
fn sweeping_while_publishing_keeps_the_exact_anchor_and_pinned_bytes() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"hot").unwrap();
    let payload = |n: u64| (!n.is_multiple_of(7)).then(|| n.to_be_bytes());
    publish(&row, Some(&1u64.to_be_bytes()), 2, commit(2));
    let first = row.read(None, None, false).unwrap();
    std::thread::scope(|scope| {
        let (published, receive) = std::sync::mpsc::sync_channel::<u64>(16);
        let sweep = rows.clone();
        let hot = row.clone();
        scope.spawn(move || {
            for n in receive {
                // Later publications can race the sweep. The next floor
                // cannot advance until this anchor has been inspected.
                let floor = stamp(2 * n - 1);
                sweep.advance_floor(floor);
                let mut view = Visibility {
                    term: 1,
                    stable: [MakoTimestamp::MAX; 10],
                    failed: MakoTimestamp::MAX,
                };
                view.stable[0] = floor;
                let anchor = hot.read(None, Some(view), true).unwrap();
                assert_eq!(anchor.commit_time, commit(2 * (n - 1)));
                assert_eq!(
                    anchor.value.bytes(),
                    payload(n - 1).as_ref().map(|v| &v[..])
                );
                view.stable[0] = stamp(2 * n - 3);
                assert!(matches!(
                    hot.read(None, Some(view), true),
                    Err(Error::Native(NativeStatus::Busy))
                ));
            }
        });
        for n in 2..=2048 {
            if n <= 16 {
                // Publish a new row at the head of the sweep list too.
                let (cold, _) = rows.resolve(&worker, &[n as u8]).unwrap();
                publish(&cold, Some(b"cold"), 2, commit(2 * n));
            }
            publish(
                &row,
                payload(n).as_ref().map(|v| &v[..]),
                n + 1,
                commit(2 * n),
            );
            published.send(n).unwrap();
        }
    });
    assert_eq!(first.value.bytes(), Some(1u64.to_be_bytes().as_slice()));
}
#[test]
fn native_directory_owns_binary_keys_and_enforces_capacity() {
    let (runtime, worker, _) = setup();
    let rows = Rows::new(&runtime, &worker, 4, 16).unwrap();
    for key in [b"".as_slice(), b"\0", b"a\0", b"\xff"] {
        rows.resolve(&worker, key).unwrap();
    }
    assert_eq!(rows.generation(), 4);
    assert!(!rows.resolve(&worker, b"a\0").unwrap().1);
    assert!(matches!(
        rows.resolve(&worker, b"extra"),
        Err(Error::Native(NativeStatus::OutOfMemory))
    ));
    for direction in [ScanDirection::Forward, ScanDirection::Reverse] {
        let scan = rows.scan(&worker, ScanRequest::new(direction)).unwrap();
        assert!(scan.end);
        let mut expected = vec![vec![], vec![0], vec![b'a', 0], vec![255]];
        if direction == ScanDirection::Reverse {
            expected.reverse();
        }
        assert_eq!(
            scan.entries
                .iter()
                .map(|r| r.key().to_vec())
                .collect::<Vec<_>>(),
            expected
        );
    }
}
#[test]
fn abandoning_a_native_lock_fences_the_table() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"key").unwrap();
    drop(row.lock(0).unwrap());
    assert!(matches!(
        row.read(None, None, false),
        Err(Error::Native(NativeStatus::Poisoned))
    ));
    assert!(rows.resolve(&worker, b"another").is_err());
}
#[test]
fn exhausted_budget_rejects_before_directory_allocation_and_reclaims_row_owners() {
    let (runtime, worker, _) = setup();
    let before = runtime.created_tree_count();
    let tiny = sto_masstree::rows::Budget::new(1).unwrap();
    assert!(Rows::with_budget(&runtime, &worker, 10, 100, &tiny).is_err());
    assert_eq!(runtime.created_tree_count(), before);
    assert_eq!(tiny.used(), 0);
    let budget = sto_masstree::rows::Budget::new(8192).unwrap();
    let rows = Rows::with_budget(&runtime, &worker, 10, 100, &budget).unwrap();
    let (row, _) = rows.resolve(&worker, b"key").unwrap();
    publish(&row, Some(b"snapshot"), 2, commit(10));
    let snapshot = row.read(None, None, false).unwrap();
    assert!(budget.used() > 0);
    drop(rows);
    assert!(budget.used() > 0);
    drop(row);
    assert_eq!(budget.used(), 0);
    assert_eq!(snapshot.value.bytes(), Some(b"snapshot".as_slice()));
}

#[test]
fn borrowed_row_tokens_require_the_original_live_table() {
    let (runtime, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"kept").unwrap();
    publish(&row, Some(b"bytes"), 2, CommitTime::ZERO);
    let token = row.token();
    drop(row);
    let borrowed = rows.borrow(token).unwrap();
    assert_eq!(borrowed.key(), b"kept");
    let owning = borrowed.into_owned();
    let other = Rows::new(&runtime, &worker, 16, 4096).unwrap();
    assert!(matches!(other.borrow(token), Err(Error::WrongRuntime)));
    drop(rows);
    assert_eq!(
        owning.read(None, None, false).unwrap().value.bytes(),
        Some(b"bytes".as_slice())
    );
    drop(owning);
    let later = Rows::new(&runtime, &worker, 16, 4096).unwrap();
    assert!(matches!(later.borrow(token), Err(Error::WrongRuntime)));
}

#[test]
fn atomic_owner_version_word_preserves_the_full_core_domain() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"edge").unwrap();
    let mut guard = row.lock(65534).unwrap();
    assert!(row.check(1, None).is_err());
    row.check(1, Some(65534)).unwrap();
    assert!(row.lock(65535).is_err());
    let value = Value::new(Some(b"last")).unwrap();
    let mut write = guard.prepare(&value).unwrap();
    let maximum = u64::MAX >> 16;
    guard
        .install(&mut write, maximum, CommitTime::ZERO)
        .unwrap();
    row.check(maximum, Some(65534)).unwrap();
    assert!(row.check(1, Some(65534)).is_err());
    guard.release(1).unwrap();
    row.check(maximum, None).unwrap();
    assert_eq!(row.read(None, None, false).unwrap().version, maximum);
}

#[test]
fn leaf_observations_keep_native_storage_alive_across_splits_and_threads() {
    let (runtime, worker, _) = setup();
    let rows = Rows::new(&runtime, &worker, 4096, 1 << 20).unwrap();
    let mut key = vec![0; 1024];
    let first = rows.lookup(&worker, &key).unwrap().observed.unwrap();
    let other = rows.clone();
    let native = runtime.clone();
    std::thread::spawn(move || {
        let worker = native.attach().unwrap();
        for i in 0..100u64 {
            key[1016..].copy_from_slice(&i.to_be_bytes());
            other.resolve(&worker, &key).unwrap();
        }
    })
    .join()
    .unwrap();
    assert!(first.leaf.check(first.version).is_err());
    let miss = rows.lookup(&worker, b"z").unwrap().observed.unwrap();
    drop(rows);
    drop(worker);
    drop(runtime);
    miss.leaf.check(miss.version).unwrap();
}

#[test]
fn private_write_preparation_cannot_publish_without_the_matching_guard() {
    let (_, worker, rows) = setup();
    let (one, _) = rows.resolve(&worker, b"one").unwrap();
    let (two, _) = rows.resolve(&worker, b"two").unwrap();
    let value = Value::new(Some(b"prepared")).unwrap();
    let mut write = one.prepare(&value).unwrap();
    assert_eq!(one.read(None, None, false).unwrap().value.bytes(), None);
    let mut wrong = two.lock(0).unwrap();
    assert!(wrong.install(&mut write, 2, CommitTime::ZERO).is_err());
    wrong.release(0).unwrap();
    let mut right = one.lock(0).unwrap();
    right.install(&mut write, 2, CommitTime::ZERO).unwrap();
    right.release(1).unwrap();
    assert_eq!(
        one.read(None, None, false).unwrap().value.bytes(),
        Some(b"prepared".as_slice())
    );
    assert_eq!(two.read(None, None, false).unwrap().value.bytes(), None);
}

#[test]
fn embedded_values_copy_on_shared_snapshot_and_outlive_the_table() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"inline").unwrap();
    publish(&row, Some(b"original"), 2, CommitTime::ZERO);
    let old = row.read(None, None, false).unwrap().value;
    let original_address = old.bytes().unwrap().as_ptr();
    assert_eq!(
        row.read(None, None, false)
            .unwrap()
            .value
            .bytes()
            .unwrap()
            .as_ptr(),
        original_address
    );
    publish(&row, Some(b"new"), 3, CommitTime::ZERO);
    assert_eq!(old.bytes(), Some(b"original".as_slice()));
    let mut buffer = Vec::new();
    assert_eq!(row.read_into(&mut buffer).unwrap(), (true, 3));
    assert_eq!(buffer, b"new");
    drop(old);
    // The old embedded allocation is now free for reuse, but a held heap
    // snapshot must still survive the transition back to embedded storage.
    let heap = row.read(None, None, false).unwrap().value;
    publish(&row, Some(b"reused"), 4, CommitTime::ZERO);
    let last = row.read(None, None, false).unwrap().value;
    assert_eq!(last.bytes().unwrap().as_ptr(), original_address);
    assert_eq!(heap.bytes(), Some(b"new".as_slice()));
    drop(row);
    drop(rows);
    drop(worker);
    assert_eq!(last.bytes(), Some(b"reused".as_slice()));
    assert_eq!(heap.bytes(), Some(b"new".as_slice()));
}

#[test]
fn copy_reads_resize_and_distinguish_empty_values_from_tombstones() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"copy").unwrap();
    let mut buffer = Vec::new();
    for (index, size) in [0, 8, 16, 17, 1024, 65537, 1].into_iter().enumerate() {
        let bytes: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        let version = index as u64 + 2;
        publish(&row, Some(&bytes), version, CommitTime::ZERO);
        assert_eq!(row.read_into(&mut buffer).unwrap(), (true, version));
        assert_eq!(buffer, bytes);
    }
    publish(&row, None, 20, CommitTime::ZERO);
    assert_eq!(row.read_into(&mut buffer).unwrap(), (false, 20));
    assert!(buffer.is_empty());
    let mut guard = row.lock(7).unwrap();
    assert_eq!(
        row.read_into(&mut buffer),
        Err(Error::Native(NativeStatus::Busy))
    );
    guard.release(0).unwrap();
}

#[test]
fn fused_point_reads_preserve_absence_buffers_history_and_deferred_errors() {
    use sto_masstree::rows::Located;
    let (_, worker, rows) = setup();
    let missing = rows.locate_read(&worker, b"binary\0key", None).unwrap();
    assert!(matches!(missing.location, Located::Missing(..)));
    assert!(missing.read.unwrap().is_none());
    assert_eq!(rows.len(), 0);
    let mut buffer = Vec::with_capacity(32);
    buffer.extend_from_slice(b"stale");
    let missing = rows.locate_copy(&worker, b"absent", &mut buffer).unwrap();
    assert!(matches!(missing.location, Located::Missing(..)));
    assert!(buffer.is_empty());
    let (row, _) = rows.resolve(&worker, b"binary\0key").unwrap();
    publish(&row, Some(b"old"), 2, commit(10));
    let pinned = rows
        .locate_read(&worker, b"binary\0key", None)
        .unwrap()
        .read
        .unwrap()
        .unwrap();
    for (n, bytes) in [Some(b"".as_slice()), None, Some(b"new".as_slice())]
        .into_iter()
        .enumerate()
    {
        publish(&row, bytes, n as u64 + 3, commit((n as u64 + 2) * 10));
        let copied = rows
            .locate_copy(&worker, b"binary\0key", &mut buffer)
            .unwrap();
        assert!(matches!(copied.location, Located::Row(_)));
        assert_eq!(copied.read.unwrap(), (bytes.is_some(), n as u64 + 3));
        assert_eq!(buffer, bytes.unwrap_or_default());
        let owned = rows
            .locate_read(&worker, b"binary\0key", None)
            .unwrap()
            .read
            .unwrap()
            .unwrap();
        assert_eq!(owned.value.bytes(), bytes);
        assert_eq!(owned.version, n as u64 + 3);
    }
    let mut visibility = Visibility {
        term: 1,
        stable: [MakoTimestamp::MAX; 10],
        failed: MakoTimestamp::MAX,
    };
    visibility.stable[0] = stamp(10);
    let historical = rows
        .locate_read(&worker, b"binary\0key", Some(visibility))
        .unwrap()
        .read
        .unwrap()
        .unwrap();
    assert_eq!(historical.value.bytes(), Some(b"old".as_slice()));
    assert_eq!(historical.version, 5); // Current OCC version covers old history.
    let large = vec![0x91; 65537];
    publish(&row, Some(&large), 6, commit(50));
    let short = rows
        .locate_copy(&worker, b"binary\0key", &mut buffer)
        .unwrap();
    assert_eq!(short.read, Err(Error::Native(NativeStatus::BufferTooSmall)));
    assert_eq!(short.required, large.len());
    assert!(buffer.is_empty());
    buffer.reserve(short.required);
    assert_eq!(
        rows.locate_copy(&worker, b"binary\0key", &mut buffer)
            .unwrap()
            .read
            .unwrap(),
        (true, 6)
    );
    assert_eq!(buffer, large);
    let mut lock = row.lock(7).unwrap();
    let blocked = rows.locate_read(&worker, b"binary\0key", None).unwrap();
    assert!(matches!(blocked.location, Located::Row(_)));
    assert!(matches!(
        blocked.read,
        Err(Error::Native(NativeStatus::Busy))
    ));
    assert_eq!(
        rows.locate_copy(&worker, b"binary\0key", &mut buffer)
            .unwrap()
            .read,
        Err(Error::Native(NativeStatus::Busy))
    );
    assert!(buffer.is_empty());
    lock.release(0).unwrap();
    drop(lock);
    drop(row);
    drop(rows);
    assert_eq!(pinned.value.bytes(), Some(b"old".as_slice()));
}

#[test]
fn protocol_tickets_validate_table_lifetime_and_write_identity() {
    let (runtime, worker, rows) = setup();
    let other = Rows::new(&runtime, &worker, 16, 4096).unwrap();
    let (row, _) = rows.resolve(&worker, b"ticket").unwrap();
    let token = row.token();
    let sto_masstree::rows::Located::Missing(leaf, version) =
        rows.locate(&worker, b"missing").unwrap()
    else {
        panic!("unexpected row");
    };
    rows.check_leaf(leaf, version).unwrap();
    assert_eq!(other.check_leaf(leaf, version), Err(Error::WrongRuntime));
    let value = Value::new(Some(b"new")).unwrap();
    let mut write = row.prepare(&value).unwrap();
    let mut ticket = rows.lock_ticket(token, 0).unwrap();
    assert_eq!(
        other.install_ticket(&mut ticket, &mut write, 2, CommitTime::ZERO),
        Err(Error::WrongRuntime)
    );
    assert_eq!(
        other.release_ticket(&mut ticket, 0),
        Err(Error::WrongRuntime)
    );
    rows.install_ticket(&mut ticket, &mut write, 2, CommitTime::ZERO)
        .unwrap();
    rows.release_ticket(&mut ticket, 1).unwrap();
    assert!(rows.release_ticket(&mut ticket, 1).is_err());
    let pending = row.prepare(&value).unwrap();
    let abandoned = rows.lock_ticket(token, 1).unwrap();
    drop(row);
    drop(rows);
    assert_eq!(
        other.release_ticket(&mut { abandoned }, 0),
        Err(Error::WrongRuntime)
    );
    // Dropping private scratch never dereferences its now-destroyed row.
    drop(pending);
    drop(write);
}

#[test]
fn native_scratch_can_be_returned_from_later_thread_local_destructors() {
    std::thread::spawn(|| {
        thread_local! {
            static LATE: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
        }
        // Register the Rust owner before the native pool's TLS cleanup. Its
        // value may be destroyed after the native scratch pool already closed.
        LATE.with(|slot| assert!(slot.borrow().is_none()));
        for _ in 0..128 { drop(Value::new(Some(b"scratch")).unwrap()); }
        let value = Value::new(Some(b"late")).unwrap();
        LATE.with(|slot| *slot.borrow_mut() = Some(value));
    }).join().unwrap();
}

#[test]
fn optimistic_copies_never_mix_versions_across_inline_and_heap_updates() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Barrier,
    };
    fn payload(n: u64) -> Vec<u8> {
        let word = n.wrapping_mul(0x9e3779b97f4a7c15);
        let mut value = Vec::new();
        for _ in 0..if n.is_multiple_of(8) { 16 } else { 1 } {
            value.extend_from_slice(&word.to_le_bytes());
            value.extend_from_slice(&(!word).to_le_bytes());
        }
        value
    }
    let (runtime, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"seqlock").unwrap();
    publish(&row, Some(&payload(0)), 2, CommitTime::ZERO);
    let row = Arc::new(row);
    let rows = Arc::new(rows);
    let start = Arc::new(Barrier::new(4));
    let finished = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..3)
        .map(|reader| {
            let (row, rows, runtime, start, finished) = (
                row.clone(),
                rows.clone(),
                runtime.clone(),
                start.clone(),
                finished.clone(),
            );
            std::thread::spawn(move || {
                let worker = runtime.attach().unwrap();
                let mut bytes = Vec::with_capacity(256);
                let mut successes = 0;
                start.wait();
                while !finished.load(Ordering::Acquire) || successes < 100 {
                    let read = match reader {
                        0 => row.read_into(&mut bytes),
                        1 => {
                            rows.locate_copy(&worker, b"seqlock", &mut bytes)
                                .unwrap()
                                .read
                        }
                        _ => rows
                            .locate_read(&worker, b"seqlock", None)
                            .unwrap()
                            .read
                            .map(|snapshot| {
                                let snapshot = snapshot.unwrap();
                                bytes.clear();
                                bytes.extend_from_slice(snapshot.value.bytes().unwrap());
                                (true, snapshot.version)
                            }),
                    };
                    match read {
                        Ok((true, version)) => {
                            assert_eq!(bytes, payload(version - 2));
                            successes += 1;
                        }
                        Err(Error::Native(NativeStatus::Busy)) => {}
                        other => panic!("unexpected copy result: {other:?}"),
                    }
                }
            })
        })
        .collect();
    start.wait();
    for n in 1..5000 {
        publish(&row, Some(&payload(n)), n + 2, CommitTime::ZERO);
    }
    finished.store(true, Ordering::Release);
    for reader in readers {
        reader.join().unwrap();
    }
}

#[test]
fn local_and_timestamped_updates_preserve_pins_across_history_pruning() {
    let (_, worker, rows) = setup();
    let (row, _) = rows.resolve(&worker, b"mixed-history").unwrap();
    publish(&row, Some(b"local"), 2, CommitTime::ZERO);
    let local = row.read(None, None, false).unwrap();
    publish(&row, Some(b"remote-one"), 3, commit(10));
    let mut visibility = Visibility {
        term: 1,
        stable: [MakoTimestamp::MAX; 10],
        failed: MakoTimestamp::MAX,
    };
    visibility.stable[0] = stamp(0);
    assert_eq!(
        row.read(None, Some(visibility), false)
            .unwrap()
            .value
            .bytes(),
        Some(b"local".as_slice())
    );
    rows.advance_floor(stamp(10));
    publish(&row, Some(b"remote-two"), 4, commit(20));
    visibility.stable[0] = stamp(10);
    let historical = row.read(None, Some(visibility), false).unwrap();
    assert_eq!(historical.value.bytes(), Some(b"remote-one".as_slice()));

    // Two consecutive local publications discard timestamped history. Retained
    // snapshots must survive, including the original embedded allocation.
    publish(&row, Some(b"local-again"), 5, CommitTime::ZERO);
    let large = vec![0x91; 4096];
    publish(&row, Some(&large), 6, CommitTime::ZERO);
    publish(&row, Some(b"remote-three"), 7, commit(30));
    visibility.stable[0] = stamp(20);
    // The earlier floor already excludes the timestamp-zero local version.
    assert!(row.read(None, Some(visibility), false).is_err());
    publish(&row, Some(b"remote-four"), 8, commit(40));
    visibility.stable[0] = stamp(30);
    assert_eq!(
        row.read(None, Some(visibility), false)
            .unwrap()
            .value
            .bytes(),
        Some(b"remote-three".as_slice())
    );
    rows.advance_floor(stamp(50));
    publish(&row, Some(b"remote-five"), 9, commit(50));
    visibility.stable[0] = stamp(40);
    assert!(row.read(None, Some(visibility), false).is_err());
    drop(row);
    drop(rows);
    drop(worker);
    assert_eq!(local.value.bytes(), Some(b"local".as_slice()));
    assert_eq!(historical.value.bytes(), Some(b"remote-one".as_slice()));
}

fn stamp(physical: u64) -> MakoTimestamp {
    if physical == 0 {
        MakoTimestamp::ZERO
    } else {
        MakoTimestamp::new((1 << 48) + physical, 17, 3).unwrap()
    }
}
fn commit(physical: u64) -> CommitTime {
    CommitTime::new(stamp(physical), DistributedTerm::new(0).unwrap())
}
