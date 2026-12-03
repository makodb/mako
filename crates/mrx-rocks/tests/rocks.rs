//! The RocksDB-backed [`Blobs`], against a real database.
//!
//! Skipped when librocksdb is not present — see `build.rs`. The gate is
//! `cfg(have_rocksdb)` so a missing library shows up as "0 tests run"
//! rather than a green suite that tested nothing.

#![cfg(have_rocksdb)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use mrx_core::{BlobError, BlobOp, Blobs};
#[cfg(feature = "test-hooks")]
use mrx_rocks::WriteBatchHookPoint;
use mrx_rocks::{BlockLayout, Durability, OptimisticCommitError, OptimisticDatabase, RocksBlobs};

#[test]
fn physical_range_sizes_follow_flush_and_retain_the_database_lease() {
    use std::sync::Arc;
    let directory = Scratch::new("physical-range-sizes");
    let database = Arc::new(RocksBlobs::open_strict(&directory.0, Durability::Sync).unwrap());
    let mut state = 41_u64;
    let payload = (0..8192)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect::<Vec<_>>();
    for prefix in *b"am" {
        for number in 0..100_u16 {
            let key = [prefix, (number >> 8) as u8, number as u8];
            database
                .write_batch(&[BlobOp::Put {
                    key: &key,
                    val: &payload,
                }])
                .unwrap();
        }
    }
    assert_eq!(database.approximate_disk_size(b"", b"z").unwrap(), 0);
    let snapshot = database.snapshot().unwrap();
    database.flush().unwrap();
    let first = database.approximate_disk_size(b"a", b"b").unwrap();
    let second = database.approximate_disk_size(b"m", b"n").unwrap();
    let total = database.approximate_disk_size(b"", b"z").unwrap();
    assert!(first > 0 && second > 0 && total >= first + second);
    assert_eq!(database.approximate_disk_size(b"b", b"b").unwrap(), 0);
    assert_eq!(database.approximate_disk_size(b"z", b"a").unwrap(), 0);
    assert_eq!(database.approximate_disk_size(b"x", b"z").unwrap(), 0);
    drop(database);
    assert_eq!(snapshot.approximate_disk_size(b"", b"z").unwrap(), total);
    drop(snapshot);
    let database = RocksBlobs::open_existing_strict(&directory.0, Durability::Sync).unwrap();
    assert_eq!(database.approximate_disk_size(b"", b"z").unwrap(), total);
}

#[test]
fn large_values_do_not_expand_cold_metadata_reads() {
    // These counters measure actual native block reads, avoiding a wall-clock
    // threshold that would depend on the machine running the regression test.
    #[repr(C)]
    struct PerfContext {
        _private: [u8; 0],
    }
    extern "C" {
        fn rocksdb_set_perf_level(level: std::ffi::c_int);
        fn rocksdb_perfcontext_create() -> *mut PerfContext;
        fn rocksdb_perfcontext_reset(context: *mut PerfContext);
        fn rocksdb_perfcontext_metric(context: *mut PerfContext, metric: std::ffi::c_int) -> u64;
        fn rocksdb_perfcontext_destroy(context: *mut PerfContext);
    }
    struct Counters(*mut PerfContext);
    impl Drop for Counters {
        fn drop(&mut self) {
            // SAFETY: this owns the live context and only changes this thread's
            // performance counters. Reset to disabled even if an assertion fails.
            unsafe {
                rocksdb_perfcontext_destroy(self.0);
                rocksdb_set_perf_level(1);
            }
        }
    }
    for length in [0, 8, 16, 64] {
        let directory = Scratch::new("large-block-layout");
        let metadata = vec![7u8; length];
        let payload = vec![b'x'; 16 * 1024 * 1024];
        {
            let database = RocksBlobs::open_strict_with_layout(
                &directory.0,
                Durability::Sync,
                BlockLayout::LargeValues,
            )
            .unwrap();
            database
                .write_batch(&[
                    BlobOp::Put {
                        key: b"a",
                        val: &metadata,
                    },
                    BlobOp::Put {
                        key: b"m0000",
                        val: &payload,
                    },
                    BlobOp::Put {
                        key: b"z",
                        val: &metadata,
                    },
                ])
                .unwrap();
            database.flush().unwrap();
        }
        // Reopening ensures the block cache is cold and the rows reside in SSTs.
        let database = std::sync::Arc::new(
            RocksBlobs::open_existing_strict_with_layout(
                &directory.0,
                Durability::Sync,
                BlockLayout::LargeValues,
            )
            .unwrap(),
        );
        // SAFETY: native constructors have no preconditions. The owner releases
        // the context after all reads and metric access on this same thread.
        let counters = unsafe {
            rocksdb_set_perf_level(2);
            let counters = Counters(rocksdb_perfcontext_create());
            assert!(!counters.0.is_null());
            rocksdb_perfcontext_reset(counters.0);
            counters
        };
        assert_eq!(
            database.get(b"a").unwrap().as_deref(),
            Some(metadata.as_slice())
        );
        // SAFETY: context is live; metric 3 is block_read_byte in rocksdb/c.h.
        let bytes = unsafe { rocksdb_perfcontext_metric(counters.0, 3) };
        assert!(
            bytes > 0 && bytes < 16 * 1024,
            "{length}-byte metadata read fetched {bytes} compressed block bytes"
        );
        // An absent key between metadata and a large value must not force a
        // large decompression merely to discover that the key is absent.
        // SAFETY: the context is still live and used on its creating thread.
        unsafe { rocksdb_perfcontext_reset(counters.0) };
        assert_eq!(database.get(b"b").unwrap(), None);
        // SAFETY: metric 3 and the context are valid as above.
        let bytes = unsafe { rocksdb_perfcontext_metric(counters.0, 3) };
        assert!(
            bytes < 16 * 1024,
            "absent metadata read fetched {bytes} compressed block bytes"
        );
        let snapshot = database.snapshot().unwrap();
        for (start, end, reverse, limit, count) in [
            (&b"a"[..], Some(&b"b"[..]), false, 10, 1),
            (b"b", Some(&b"l"[..]), false, 10, 0),
            (b"m0001", Some(&b"m0002"[..]), false, 10, 0),
            (b"a", None, false, 1, 1),
        ] {
            // SAFETY: counters stay on the creating thread, as above.
            unsafe { rocksdb_perfcontext_reset(counters.0) };
            let mut rows = Vec::new();
            snapshot
                .scan(start, end, reverse, limit, &mut |key, value| {
                    rows.push((key.to_vec(), value.to_vec()));
                    Ok(true)
                })
                .unwrap();
            assert_eq!(rows.len(), count, "{start:?} {end:?} {reverse}");
            if count != 0 {
                assert_eq!(rows[0], (b"a".to_vec(), metadata.clone()));
            }
            // SAFETY: metric 3 is block_read_byte; context is live.
            let bytes = unsafe { rocksdb_perfcontext_metric(counters.0, 3) };
            assert!(
                bytes < 16 * 1024,
                "scan {start:?} {end:?} {reverse} read {bytes} compressed block bytes"
            );
        }
        // Reverse seeks can still materialize the block beyond the endpoint in
        // RocksDB 8.9.1. Check the returned range without claiming a read bound.
        let mut reversed = Vec::new();
        snapshot
            .scan(b"a", Some(b"b"), true, 10, &mut |key, value| {
                reversed.push((key.to_vec(), value.to_vec()));
                Ok(true)
            })
            .unwrap();
        assert_eq!(reversed, vec![(b"a".to_vec(), metadata.clone())]);
        snapshot
            .scan(b"b", Some(b"m0000"), true, 10, &mut |_, _| {
                panic!("excluded endpoint appeared in a reverse scan")
            })
            .unwrap();
        drop(counters);
        assert_eq!(
            database.get(b"m0000").unwrap().as_deref(),
            Some(payload.as_slice())
        );
    }
}

/// A scratch database that removes itself.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let mut p = std::env::temp_dir();
        p.push(format!(
            "mrx-rocks-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(s: &Scratch) -> RocksBlobs {
    RocksBlobs::open(&s.0, Durability::Wal).expect("open")
}

#[test]
fn values_round_trip() {
    let s = Scratch::new("round-trip");
    let db = open(&s);
    db.write_batch(&[BlobOp::Put {
        key: b"k",
        val: b"v",
    }])
    .expect("write");
    assert_eq!(db.get(b"k").expect("get").as_deref(), Some(&b"v"[..]));
    assert_eq!(db.get(b"absent").expect("get"), None);
}

#[test]
fn binary_and_empty_values_survive() {
    // The cache stores opaque bytes. A value that happens to contain NUL,
    // or that is empty, must come back byte-identical — an empty value is
    // NOT the same as an absent key, and conflating them silently deletes
    // data.
    let s = Scratch::new("binary");
    let db = open(&s);
    let cases: [(&[u8], &[u8]); 4] = [
        (b"empty", b""),
        (b"nul", &[0u8, 1, 0, 2]),
        (b"high", &[0xFFu8; 64]),
        (&[0u8, 0xFF], b"binary key"),
    ];
    let ops: Vec<BlobOp<'_>> = cases
        .iter()
        .map(|(k, v)| BlobOp::Put { key: k, val: v })
        .collect();
    db.write_batch(&ops).expect("write");
    for (k, v) in cases {
        assert_eq!(db.get(k).expect("get").as_deref(), Some(v), "{k:?} altered");
    }
    assert!(
        db.get(b"empty").expect("get").is_some(),
        "an empty value must read back as present, not absent"
    );
}

#[test]
fn a_batch_is_all_or_nothing() {
    let s = Scratch::new("atomic");
    let db = open(&s);
    db.write_batch(&[
        BlobOp::Put {
            key: b"a",
            val: b"1",
        },
        BlobOp::Put {
            key: b"b",
            val: b"2",
        },
        BlobOp::Put {
            key: b"c",
            val: b"3",
        },
    ])
    .expect("write");
    for (k, v) in [(&b"a"[..], &b"1"[..]), (b"b", b"2"), (b"c", b"3")] {
        assert_eq!(db.get(k).expect("get").as_deref(), Some(v));
    }
}

#[test]
fn deletes_apply_and_a_batch_may_mix_them() {
    let s = Scratch::new("delete");
    let db = open(&s);
    db.write_batch(&[
        BlobOp::Put {
            key: b"keep",
            val: b"1",
        },
        BlobOp::Put {
            key: b"drop",
            val: b"2",
        },
    ])
    .expect("write");
    db.write_batch(&[
        BlobOp::Delete { key: b"drop" },
        BlobOp::Put {
            key: b"new",
            val: b"3",
        },
    ])
    .expect("write");
    assert_eq!(db.get(b"drop").expect("get"), None);
    assert_eq!(db.get(b"keep").expect("get").as_deref(), Some(&b"1"[..]));
    assert_eq!(db.get(b"new").expect("get").as_deref(), Some(&b"3"[..]));
}

#[test]
fn duplicate_keys_apply_in_slice_order() {
    let s = Scratch::new("duplicate-key-order");
    let db = open(&s);

    db.write_batch(&[
        BlobOp::Put {
            key: b"put-wins",
            val: b"old",
        },
        BlobOp::Delete { key: b"put-wins" },
        BlobOp::Put {
            key: b"put-wins",
            val: b"new",
        },
        BlobOp::Put {
            key: b"delete-wins",
            val: b"present",
        },
        BlobOp::Delete {
            key: b"delete-wins",
        },
    ])
    .expect("ordered duplicate-key batch");

    assert_eq!(
        db.get(b"put-wins").expect("get").as_deref(),
        Some(&b"new"[..])
    );
    assert_eq!(db.get(b"delete-wins").expect("get"), None);
}

#[test]
fn empty_batches_are_a_no_op() {
    let s = Scratch::new("empty-batch");
    let db = open(&s);
    db.write_batch(&[]).expect("an empty batch must succeed");
}

#[cfg(feature = "test-hooks")]
#[test]
fn batch_observer_is_per_database_synchronous_and_ordered() {
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    let observed_scratch = Scratch::new("observed-hooks");
    let unobserved_scratch = Scratch::new("unobserved-hooks");
    let mut observed = open(&observed_scratch);
    let unobserved = open(&unobserved_scratch);
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed_events = Arc::clone(&events);
    let (reached_tx, reached_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    let resume_rx = Mutex::new(resume_rx);
    observed.set_write_batch_observer(move |point| {
        observed_events.lock().expect("event lock").push(point);
        if point == WriteBatchHookPoint::BeforeWrite {
            reached_tx.send(()).expect("announce BeforeWrite");
            resume_rx
                .lock()
                .expect("resume lock")
                .recv()
                .expect("resume BeforeWrite");
        }
    });

    unobserved
        .write_batch(&[BlobOp::Put {
            key: b"outside",
            val: b"ignored",
        }])
        .expect("unobserved write");
    assert!(events.lock().expect("event lock").is_empty());

    let before_write = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            observed.write_batch(&[BlobOp::Put {
                key: b"inside",
                val: b"seen",
            }])
        });
        reached_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("writer must rendezvous at BeforeWrite");
        let before_write = observed.get(b"inside");
        resume_tx.send(()).expect("resume writer");
        writer
            .join()
            .expect("writer thread")
            .expect("observed write");
        before_write
    });
    assert_eq!(
        before_write.expect("get before write"),
        None,
        "BeforeWrite must run before RocksDB can expose the batch"
    );
    assert_eq!(
        *events.lock().expect("event lock"),
        [
            WriteBatchHookPoint::BatchConstructed,
            WriteBatchHookPoint::BeforeWrite,
            WriteBatchHookPoint::AfterWrite,
        ]
    );
    assert_eq!(
        observed.get(b"inside").expect("get").as_deref(),
        Some(&b"seen"[..]),
        "AfterWrite must run before a successful write returns"
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn empty_batches_and_cleared_observers_emit_nothing() {
    use std::sync::{Arc, Mutex};

    let scratch = Scratch::new("hook-boundaries");
    let mut db = open(&scratch);
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed_events = Arc::clone(&events);
    db.set_write_batch_observer(move |point| {
        observed_events.lock().expect("event lock").push(point);
    });

    db.write_batch(&[]).expect("empty batch");
    assert!(events.lock().expect("event lock").is_empty());

    db.clear_write_batch_observer();
    db.write_batch(&[BlobOp::Put {
        key: b"after-clear",
        val: b"value",
    }])
    .expect("write after clear");
    assert!(events.lock().expect("event lock").is_empty());
}

#[test]
fn for_each_key_visits_everything_in_order() {
    // This is what establishes the key-resident invariant at open. A key
    // it misses is a key the cache will report as absent forever.
    let s = Scratch::new("iterate");
    let db = open(&s);
    let keys: Vec<String> = (0..500).map(|i| format!("k{i:04}")).collect();
    let ops: Vec<BlobOp<'_>> = keys
        .iter()
        .map(|k| BlobOp::Put {
            key: k.as_bytes(),
            val: b"v",
        })
        .collect();
    db.write_batch(&ops).expect("write");

    let mut seen = Vec::new();
    db.for_each_key(&mut |k| seen.push(k.to_vec()))
        .expect("iterate");
    assert_eq!(seen.len(), 500);
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "must be ascending");
    let unique: BTreeSet<_> = seen.iter().collect();
    assert_eq!(unique.len(), 500);
}

#[test]
fn entry_visitor_streams_ordered_binary_rows_and_empty_values() {
    let scratch = Scratch::new("entry-visitor");
    let db = open(&scratch);
    let expected = [
        (b"".as_slice(), b"empty-key".as_slice()),
        (b"\0\xff".as_slice(), b"".as_slice()),
        (b"z".as_slice(), b"\0\xffvalue".as_slice()),
    ];
    db.write_batch(
        &expected
            .iter()
            .map(|(key, val)| BlobOp::Put { key, val })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let mut observed = Vec::new();
    db.for_each_entry(&mut |key, value| {
        // A visitor can read another key without reentering iterator state.
        assert_eq!(db.get(key)?.as_deref(), Some(value));
        observed.push((key.to_vec(), value.to_vec()));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        observed,
        expected
            .iter()
            .map(|(k, v)| (k.to_vec(), v.to_vec()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn bounded_entry_seek_is_inclusive_and_stops_at_limit_or_callback() {
    let scratch = Scratch::new("bounded-entry-seek");
    let db = open(&scratch);
    let expected = [
        (b"".as_slice(), b"".as_slice()),
        (b"a\0".as_slice(), b"first".as_slice()),
        (b"a\xff".as_slice(), b"second".as_slice()),
        (b"b".as_slice(), b"last".as_slice()),
    ];
    db.write_batch(
        &expected
            .iter()
            .map(|(key, val)| BlobOp::Put { key, val })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    db.for_each_entry_from(b"", 0, &mut |_, _| panic!("zero limit"))
        .unwrap();
    let mut rows = Vec::new();
    db.for_each_entry_from(b"a\0", 2, &mut |key, value| {
        assert_eq!(db.get(key)?.as_deref(), Some(value));
        rows.push(key.to_vec());
        Ok(true)
    })
    .unwrap();
    assert_eq!(rows, vec![b"a\0".to_vec(), b"a\xff".to_vec()]);
    rows.clear();
    db.for_each_entry_from(b"a\0\0", 99, &mut |key, _| {
        rows.push(key.to_vec());
        Ok(false)
    })
    .unwrap();
    assert_eq!(rows, vec![b"a\xff".to_vec()]);
    db.for_each_entry_from(b"z", 10, &mut |_, _| panic!("past the end"))
        .unwrap();
    let mut visits = 0;
    let error = db
        .for_each_entry_from(b"a", 3, &mut |_, _| {
            visits += 1;
            Err(BlobError("bounded visitor failure".into()))
        })
        .unwrap_err();
    assert_eq!(error.0, "bounded visitor failure");
    assert_eq!(visits, 1);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = db.for_each_entry_from(b"a", 3, &mut |_, _| panic!("bounded visitor panic"));
    }));
    assert!(panic.is_err());
    drop(db);
    assert_eq!(
        open(&scratch).get(b"b").unwrap().as_deref(),
        Some(b"last".as_slice())
    );
}

#[test]
fn entry_visitor_releases_resources_after_error_and_panic() {
    let scratch = Scratch::new("entry-visitor-error");
    {
        let db = open(&scratch);
        db.write_batch(&[
            BlobOp::Put {
                key: b"a",
                val: b"1",
            },
            BlobOp::Put {
                key: b"b",
                val: b"2",
            },
        ])
        .unwrap();
        let mut visits = 0;
        let error = db
            .for_each_entry(&mut |_, _| {
                visits += 1;
                Err(BlobError("visitor stopped".into()))
            })
            .unwrap_err();
        assert_eq!(error.0, "visitor stopped");
        assert_eq!(visits, 1);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = db.for_each_entry(&mut |_, _| panic!("visitor panic"));
        }));
        assert!(panic.is_err());
        db.write_batch(&[BlobOp::Put {
            key: b"c",
            val: b"3",
        }])
        .unwrap();
        let mut count = 0;
        db.for_each_entry(&mut |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 3);
    }
    // Closing the DB with a leaked native iterator can fail an assertion or
    // retain native resources. Reopening also checks that no lock is retained.
    assert_eq!(
        open(&scratch).get(b"c").unwrap().as_deref(),
        Some(b"3".as_slice())
    );
}

#[test]
fn disk_usage_observes_database_files_without_mutating_storage() {
    let scratch = Scratch::new("disk-usage");
    let db = std::sync::Arc::new(open(&scratch));
    db.write_batch(&[BlobOp::Put {
        key: b"key",
        val: b"value",
    }])
    .unwrap();
    let measured = db
        .disk_usage_bytes()
        .unwrap()
        .expect("file-backed database");
    assert!(measured > 0);
    assert_eq!(
        db.get(b"key").unwrap().as_deref(),
        Some(b"value".as_slice())
    );
    assert_eq!(
        mrx_core::fakes::MemBlobs::new().disk_usage_bytes().unwrap(),
        None
    );
}

#[test]
fn data_survives_reopen() {
    let s = Scratch::new("reopen");
    {
        let db = open(&s);
        db.write_batch(&[BlobOp::Put {
            key: b"k",
            val: b"v",
        }])
        .expect("write");
        db.flush().expect("flush");
    }
    let db = open(&s);
    assert_eq!(db.get(b"k").expect("get").as_deref(), Some(&b"v"[..]));
}

#[test]
fn concurrent_batches_all_land() {
    let s = Scratch::new("concurrent");
    let db = open(&s);
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            let db = &db;
            scope.spawn(move || {
                for i in 0..200u64 {
                    let k = format!("t{t}-{i:04}");
                    let v = format!("{t}:{i}");
                    db.write_batch(&[BlobOp::Put {
                        key: k.as_bytes(),
                        val: v.as_bytes(),
                    }])
                    .expect("write");
                }
            });
        }
    });
    for t in 0..8u64 {
        for i in 0..200u64 {
            assert_eq!(
                db.get(format!("t{t}-{i:04}").as_bytes())
                    .expect("get")
                    .as_deref(),
                Some(format!("{t}:{i}").as_bytes())
            );
        }
    }
}

#[test]
fn opening_a_bad_path_reports_an_error_rather_than_panicking() {
    // The error string RocksDB hands back is owned by the caller. This
    // path is where forgetting to free it would leak, so it is worth
    // taking deliberately.
    let err = RocksBlobs::open(
        std::path::Path::new("/proc/definitely/not/writable/mrx"),
        Durability::Wal,
    );
    assert!(err.is_err(), "opening an unwritable path must fail cleanly");
}

#[test]
fn snapshot_lease_preserves_points_and_both_iteration_directions() {
    use std::sync::Arc;
    let directory = Scratch::new("snapshot");
    let database = Arc::new(RocksBlobs::open_strict(&directory.0, Durability::Sync).unwrap());
    database
        .write_batch(&[
            BlobOp::Put {
                key: b"a",
                val: b"A",
            },
            BlobOp::Put {
                key: b"b",
                val: b"",
            },
            BlobOp::Put {
                key: b"c",
                val: b"C",
            },
            BlobOp::Put {
                key: b"d",
                val: b"D",
            },
        ])
        .unwrap();
    let snapshot = database.snapshot().unwrap();
    database
        .write_batch(&[
            BlobOp::Delete { key: b"b" },
            BlobOp::Put {
                key: b"c",
                val: b"changed",
            },
        ])
        .unwrap();
    assert_eq!(snapshot.get(b"b").unwrap(), Some(Vec::new()));
    assert_eq!(snapshot.get(b"c").unwrap(), Some(b"C".to_vec()));
    assert_eq!(database.get(b"b").unwrap(), None);
    let mut forward = Vec::new();
    snapshot
        .scan(b"b", Some(b"d"), false, 10, &mut |key, value| {
            forward.push((key.to_vec(), value.to_vec()));
            Ok(true)
        })
        .unwrap();
    let mut reverse = Vec::new();
    snapshot
        .scan(b"b", Some(b"d"), true, 10, &mut |key, value| {
            reverse.push((key.to_vec(), value.to_vec()));
            Ok(true)
        })
        .unwrap();
    forward.reverse();
    assert_eq!(reverse, forward);
    assert_eq!(reverse.len(), 2);
    drop(database);
    // The lease, not the caller's last Arc, owns the native DB lifetime.
    assert_eq!(snapshot.get(b"a").unwrap(), Some(b"A".to_vec()));
}

#[test]
fn bounded_snapshot_options_are_scoped_to_each_scan() {
    use std::{collections::BTreeMap, sync::Arc};
    let directory = Scratch::new("snapshot-bounds");
    let mut expected = BTreeMap::new();
    for key in [
        &b""[..],
        b"a",
        b"a\0",
        b"a\0x",
        b"b",
        b"d",
        b"z",
        b"\xff",
        b"\xff\0",
    ] {
        expected.insert(key.to_vec(), key.to_vec());
    }
    {
        let database = RocksBlobs::open_strict(&directory.0, Durability::Sync).unwrap();
        let writes = expected
            .iter()
            .map(|(key, val)| BlobOp::Put { key, val })
            .collect::<Vec<_>>();
        database.write_batch(&writes).unwrap();
        database.flush().unwrap();
    }
    // Read SSTs made with both index layouts through the same snapshot.
    let database = Arc::new(
        RocksBlobs::open_existing_strict_with_layout(
            &directory.0,
            Durability::Sync,
            BlockLayout::LargeValues,
        )
        .unwrap(),
    );
    database
        .write_batch(&[BlobOp::Put {
            key: b"c",
            val: b"C",
        }])
        .unwrap();
    database.flush().unwrap();
    expected.insert(b"c".to_vec(), b"C".to_vec());
    let snapshot = Arc::new(database.snapshot().unwrap());
    database
        .write_batch(&[
            BlobOp::Delete { key: b"b" },
            BlobOp::Put {
                key: b"e",
                val: b"E",
            },
        ])
        .unwrap();
    drop(database);
    assert!(snapshot
        .scan(b"", None, false, 100, &mut |_, _| Err(BlobError(
            "visitor error".into()
        )))
        .is_err());
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = snapshot.scan(b"", None, true, 100, &mut |_, _| panic!("visitor panic"));
    }));
    assert!(panic.is_err());
    std::thread::scope(|scope| {
        for reverse in [false, true] {
            for limit in [0, 1, 3, usize::MAX] {
                let snapshot = &snapshot;
                let expected = &expected;
                scope.spawn(move || {
                    for start in [&b""[..], b"a", b"a\0", b"aa", b"c", b"y", b"\xff\0"] {
                        for end in [
                            None,
                            Some(&b""[..]),
                            Some(b"a"),
                            Some(b"b"),
                            Some(b"d"),
                            Some(b"z"),
                            Some(b"\xff\0"),
                        ] {
                            let mut wanted = expected
                                .iter()
                                .filter(|(key, _)| {
                                    key.as_slice() >= start
                                        && end.is_none_or(|end| key.as_slice() < end)
                                })
                                .map(|(key, value)| (key.clone(), value.clone()))
                                .collect::<Vec<_>>();
                            if reverse {
                                wanted.reverse();
                            }
                            wanted.truncate(limit);
                            let mut actual = Vec::new();
                            snapshot
                                .scan(start, end, reverse, limit, &mut |key, value| {
                                    actual.push((key.to_vec(), value.to_vec()));
                                    Ok(true)
                                })
                                .unwrap();
                            assert_eq!(actual, wanted, "{start:?} {end:?} {reverse} {limit}");
                        }
                    }
                });
            }
        }
    });
    let mut count = 0;
    snapshot
        .scan(b"", None, false, usize::MAX, &mut |_, _| {
            count += 1;
            Ok(false)
        })
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(snapshot.get(b"b").unwrap(), Some(b"b".to_vec()));
    assert_eq!(snapshot.get(b"e").unwrap(), None);
}

#[test]
fn native_checkpoint_reopens_exact_bytes_and_missing_authority_is_not_created() {
    let source = Scratch::new("checkpoint-source");
    let target = Scratch::new("checkpoint-target");
    let missing = Scratch::new("must-not-create");
    assert!(RocksBlobs::open_existing_strict(&missing.0, Durability::Sync).is_err());
    let database = RocksBlobs::open_strict(&source.0, Durability::Sync).unwrap();
    database
        .write_batch(&[BlobOp::Put {
            key: b"key",
            val: b"durable",
        }])
        .unwrap();
    database.checkpoint(&target.0).unwrap();
    database
        .write_batch(&[BlobOp::Put {
            key: b"key",
            val: b"later",
        }])
        .unwrap();
    let checkpoint = RocksBlobs::open_existing_strict(&target.0, Durability::Sync).unwrap();
    assert_eq!(checkpoint.get(b"key").unwrap(), Some(b"durable".to_vec()));
}

#[test]
fn optimistic_native_conflict_rolls_back_the_entire_write_set() {
    let scratch = Scratch::new("optimistic-conflict");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"counter", b"0").unwrap();
    initial.put(b"keep", b"present").unwrap();
    initial.commit().unwrap();

    let mut winner = database.begin().unwrap();
    let mut loser = database.begin().unwrap();
    assert_eq!(winner.get(b"counter").unwrap(), Some(b"0".to_vec()));
    assert_eq!(loser.get(b"counter").unwrap(), Some(b"0".to_vec()));
    winner.put(b"counter", b"1").unwrap();
    loser.put(b"counter", b"2").unwrap();
    loser.put(b"must-not-appear", b"value").unwrap();
    loser.delete(b"keep").unwrap();
    winner.commit().unwrap();
    assert!(matches!(
        loser.commit(),
        Err(OptimisticCommitError::Conflict)
    ));

    let mut observer = database.begin().unwrap();
    assert_eq!(observer.get(b"counter").unwrap(), Some(b"1".to_vec()));
    assert_eq!(observer.get(b"keep").unwrap(), Some(b"present".to_vec()));
    assert_eq!(observer.get(b"must-not-appear").unwrap(), None);
    observer.commit().unwrap();
}

#[test]
fn optimistic_native_tracks_reads_not_just_overlapping_writes() {
    let scratch = Scratch::new("optimistic-tracked-read");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"watched", b"before").unwrap();
    initial.commit().unwrap();

    let mut reader = database.begin().unwrap();
    assert_eq!(reader.get(b"watched").unwrap(), Some(b"before".to_vec()));
    reader
        .put(b"disjoint-result", b"derived-from-before")
        .unwrap();
    let mut writer = database.begin().unwrap();
    writer.put(b"watched", b"after").unwrap();
    writer.commit().unwrap();
    assert!(matches!(
        reader.commit(),
        Err(OptimisticCommitError::Conflict)
    ));
    let mut observer = database.begin().unwrap();
    assert_eq!(observer.get(b"disjoint-result").unwrap(), None);
    observer.commit().unwrap();
}

#[test]
fn optimistic_native_tracks_absent_point_reads() {
    let scratch = Scratch::new("optimistic-absent");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut reader = database.begin().unwrap();
    assert_eq!(reader.get(b"missing").unwrap(), None);
    reader.put(b"decision", b"absent").unwrap();
    let mut writer = database.begin().unwrap();
    writer.put(b"missing", b"inserted").unwrap();
    writer.commit().unwrap();
    assert!(matches!(
        reader.commit(),
        Err(OptimisticCommitError::Conflict)
    ));
}

#[test]
fn optimistic_native_snapshot_starts_at_begin_and_multikey_commit_is_atomic() {
    let scratch = Scratch::new("optimistic-snapshot");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Sync).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"a", b"old-a").unwrap();
    initial.put(b"b", b"old-b").unwrap();
    initial.commit().unwrap();

    // No reads before the competing commit: this proves begin-time, rather
    // than first-read, snapshot establishment. Both rows must remain old.
    let mut before = database.begin().unwrap();
    let mut writer = database.begin().unwrap();
    writer.put(b"a", b"new-a").unwrap();
    writer.delete(b"b").unwrap();
    writer.put(b"c", b"new-c").unwrap();
    let mut unpublished = database.begin().unwrap();
    assert_eq!(unpublished.get(b"a").unwrap(), Some(b"old-a".to_vec()));
    assert_eq!(unpublished.get(b"b").unwrap(), Some(b"old-b".to_vec()));
    assert_eq!(unpublished.get(b"c").unwrap(), None);
    unpublished.rollback().unwrap();
    writer.commit().unwrap();
    assert_eq!(before.get(b"a").unwrap(), Some(b"old-a".to_vec()));
    assert_eq!(before.get(b"b").unwrap(), Some(b"old-b".to_vec()));
    assert_eq!(before.get(b"c").unwrap(), None);
    assert_eq!(before.get(b"a").unwrap(), Some(b"old-a".to_vec()));
    before.rollback().unwrap();
    drop(database);

    // Reopening also exercises transaction/snapshot/DB cleanup and persistence.
    let reopened = OptimisticDatabase::open(&scratch.0, Durability::Sync).unwrap();
    let mut after = reopened.begin().unwrap();
    assert_eq!(after.get(b"a").unwrap(), Some(b"new-a".to_vec()));
    assert_eq!(after.get(b"b").unwrap(), None);
    assert_eq!(after.get(b"c").unwrap(), Some(b"new-c".to_vec()));
    after.commit().unwrap();
}

#[test]
fn optimistic_native_reads_local_writes_and_discards_rollback_and_drop() {
    let scratch = Scratch::new("optimistic-rollback");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"existing", b"old").unwrap();
    initial.commit().unwrap();

    let mut transaction = database.begin().unwrap();
    transaction.put(b"existing", b"replacement").unwrap();
    transaction.put(b"new", b"").unwrap();
    assert_eq!(
        transaction.get(b"existing").unwrap(),
        Some(b"replacement".to_vec())
    );
    assert_eq!(transaction.get(b"new").unwrap(), Some(Vec::new()));
    transaction.delete(b"existing").unwrap();
    assert_eq!(transaction.get(b"existing").unwrap(), None);
    transaction.put(b"existing", b"last").unwrap();
    assert_eq!(
        transaction.get(b"existing").unwrap(),
        Some(b"last".to_vec())
    );
    transaction.rollback().unwrap();
    {
        let mut abandoned = database.begin().unwrap();
        abandoned.delete(b"existing").unwrap();
        abandoned.put(b"dropped", b"uncommitted").unwrap();
    }
    let mut observer = database.begin().unwrap();
    assert_eq!(observer.get(b"existing").unwrap(), Some(b"old".to_vec()));
    assert_eq!(observer.get(b"new").unwrap(), None);
    assert_eq!(observer.get(b"dropped").unwrap(), None);
    observer.commit().unwrap();
}

#[test]
fn optimistic_native_scan_is_bounded_ordered_and_reads_local_writes() {
    let scratch = Scratch::new("optimistic-scan");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    for key in [b"a", b"c", b"e", b"g"] {
        initial.put(key, key).unwrap();
    }
    initial.commit().unwrap();
    let mut transaction = database.begin().unwrap();
    transaction.delete(b"c").unwrap();
    transaction.put(b"b", b"local-b").unwrap();
    transaction.put(b"e", b"local-e").unwrap();
    assert_eq!(
        transaction.scan(b"b", b"g", 8).unwrap(),
        vec![
            (b"b".to_vec(), b"local-b".to_vec()),
            (b"e".to_vec(), b"local-e".to_vec()),
        ],
    );
    assert_eq!(
        transaction.scan(b"a", b"z", 1).unwrap(),
        vec![(b"a".to_vec(), b"a".to_vec())],
    );
    assert!(transaction.scan(b"a", b"z", 0).unwrap().is_empty());
    assert!(transaction.scan(b"g", b"b", 10).unwrap().is_empty());
    assert!(transaction.scan(b"b", b"b", 10).unwrap().is_empty());
    transaction.rollback().unwrap();
}

#[test]
fn optimistic_native_scan_tracks_returned_keys_but_not_range_phantoms() {
    let scratch = Scratch::new("optimistic-scan-conflicts");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"a", b"original").unwrap();
    initial.commit().unwrap();

    let mut changed_row_reader = database.begin().unwrap();
    assert_eq!(changed_row_reader.scan(b"a", b"z", 4).unwrap().len(), 1);
    changed_row_reader.put(b"derived", b"old").unwrap();
    let mut changer = database.begin().unwrap();
    changer.put(b"a", b"changed").unwrap();
    changer.commit().unwrap();
    assert!(matches!(
        changed_row_reader.commit(),
        Err(OptimisticCommitError::Conflict)
    ));

    let mut range_reader = database.begin().unwrap();
    let before = range_reader.scan(b"a", b"z", 4).unwrap();
    assert_eq!(before, vec![(b"a".to_vec(), b"changed".to_vec())]);
    let mut inserter = database.begin().unwrap();
    inserter.put(b"m", b"phantom").unwrap();
    inserter.commit().unwrap();
    assert_eq!(range_reader.scan(b"a", b"z", 4).unwrap(), before);
    range_reader
        .put(b"derived", b"range-was-singleton")
        .unwrap();
    // This success is the native engine's documented range-phantom limitation,
    // NOT evidence of serializable scans. No key was read at the absent gap.
    range_reader.commit().unwrap();
}

#[test]
fn optimistic_native_disjoint_transactions_do_not_spuriously_conflict() {
    let scratch = Scratch::new("optimistic-disjoint");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut left = database.begin().unwrap();
    let mut right = database.begin().unwrap();
    assert_eq!(left.get(b"left").unwrap(), None);
    assert_eq!(right.get(b"right").unwrap(), None);
    left.put(b"left", b"L").unwrap();
    right.put(b"right", b"R").unwrap();
    left.commit().unwrap();
    right.commit().unwrap();
}

#[test]
fn optimistic_native_open_rejects_non_database_paths() {
    let scratch = Scratch::new("optimistic-invalid-path");
    std::fs::write(&scratch.0, b"not a database directory").unwrap();
    let result = OptimisticDatabase::open(&scratch.0, Durability::Sync);
    std::fs::remove_file(&scratch.0).unwrap();
    assert!(result.is_err());
}

#[test]
fn optimistic_native_read_only_commit_validates_tracked_reads() {
    let scratch = Scratch::new("optimistic-read-only");
    let database = OptimisticDatabase::open(&scratch.0, Durability::Wal).unwrap();
    let mut initial = database.begin().unwrap();
    initial.put(b"watched", b"before").unwrap();
    initial.commit().unwrap();
    let mut reader = database.begin().unwrap();
    assert_eq!(reader.get(b"watched").unwrap(), Some(b"before".to_vec()));
    let mut writer = database.begin().unwrap();
    writer.put(b"watched", b"after").unwrap();
    writer.commit().unwrap();
    assert!(matches!(
        reader.commit(),
        Err(OptimisticCommitError::Conflict)
    ));
}
