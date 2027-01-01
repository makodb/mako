//! Hold a real default-family rewrite in its filter. A two-file fixture
//! with slowdown at three exercises the same predicted stall as 19 / 20.
use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::time::Instant;

const WAIT: Duration = Duration::from_secs(20);
const KEYS: u8 = 64;

struct Gate {
    entered: mpsc::Receiver<()>,
    resume: mpsc::Sender<()>,
    expired: Arc<AtomicBool>,
    seen: Arc<AtomicUsize>,
}

impl Gate {
    fn assert_blocked(&self, operation: &str) {
        assert!(
            !self.expired.load(Ordering::SeqCst),
            "{operation} waited for compaction"
        );
        assert_eq!(self.seen.load(Ordering::SeqCst), 1);
    }
}

fn reopen(path: &Path, automatic: bool) -> (RocksBlobs, Gate) {
    let seed = RocksBlobs::open_rows(
        path,
        "meta",
        Durability::Journal,
        BlockLayout::Default,
        true,
    )
    .unwrap();
    seed.ensure_metadata("meta", BlockLayout::Default).unwrap();
    let keys: Vec<_> = (0..KEYS).map(|i| [i]).collect();
    for t in [1u128, 2] {
        let puts: Vec<_> = keys
            .iter()
            .map(|key| Put {
                family: "default",
                key,
                timestamp: t.to_be_bytes(),
                value: b"seed",
            })
            .collect();
        seed.write_versioned(&puts, "meta", &[]).unwrap();
        seed.flush().unwrap();
    }
    drop(seed);

    let (started, entered) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let seen = Arc::new(AtomicUsize::new(0));
    let expired = Arc::new(AtomicBool::new(false));
    let gate = Gate {
        entered,
        resume,
        expired: expired.clone(),
        seen: seen.clone(),
    };
    let db = RocksBlobs::open_row_families(
        path,
        "meta",
        Durability::Journal,
        BlockLayout::Default,
        false,
        DBRecoveryMode::AbsoluteConsistency,
        |rows| {
            rows.set_disable_auto_compactions(!automatic);
            rows.set_level_zero_file_num_compaction_trigger(2);
            rows.set_level_zero_slowdown_writes_trigger(3);
            rows.set_level_zero_stop_writes_trigger(3);
            rows.set_compaction_filter("block-first-key", move |_, _, _| {
                // Never panic across the C boundary or hang on a regression.
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    let _ = started.send(());
                    if release.recv_timeout(WAIT).is_err() {
                        expired.store(true, Ordering::SeqCst);
                    }
                } else if automatic {
                    // Make cancellation on shutdown observable between keys.
                    std::thread::sleep(Duration::from_millis(10));
                }
                Decision::Keep
            });
        },
    )
    .unwrap();
    (db, gate)
}

fn metadata(db: &RocksBlobs, n: u8) -> Result<(), BlobError> {
    db.write_versioned(
        &[],
        "meta",
        &[BlobOp::Put {
            key: b"index",
            val: &[n],
        }],
    )
}

#[test]
fn blocked_compaction_allows_open_checkpoint_metadata_compaction_and_close() {
    let root = std::env::temp_dir().join(format!("mako-stall-{}", std::process::id()));
    let path = root.join("live");
    std::fs::create_dir(&root).unwrap();
    let (db, gate) = reopen(&path, true);
    gate.entered.recv_timeout(WAIT).unwrap();
    // This is the final open barrier. Even empty families used to wait.
    assert!(db.bind_local_journal(Arc::new(|| Ok(()))).unwrap());
    gate.assert_blocked("open");
    metadata(&db, 1).unwrap();
    db.checkpoint(&root.join("image")).unwrap();
    gate.assert_blocked("checkpoint");
    let read = |path: &Path| {
        RocksBlobs::inspect_rows(path, "meta", BlockLayout::Default)
            .unwrap()
            .get_cf("meta", b"index")
            .unwrap()
    };
    assert_eq!(read(&root.join("image")), Some(vec![1]));
    // Restore normal L0 limits while the data rewrite is held. Metadata
    // pressure alone must be able to schedule a second compaction.
    let limits = |slow, stop| {
        db.db
            .set_options_cf(
                &db.family("default").unwrap(),
                &[
                    ("level0_slowdown_writes_trigger", slow),
                    ("level0_stop_writes_trigger", stop),
                ],
            )
            .unwrap();
    };
    limits("20", "36");
    for i in 2..=9 {
        metadata(&db, i).unwrap();
        db.flush().unwrap();
    }
    let deadline = Instant::now() + WAIT / 2;
    while !db
        .db
        .live_files()
        .unwrap()
        .iter()
        .any(|f| f.column_family_name == "meta" && f.level > 0)
    {
        assert!(Instant::now() < deadline, "metadata did not compact");
        std::thread::sleep(Duration::from_millis(5));
    }
    // A real row and its receipt can enter while compaction is blocked.
    // Flushing that batch reaches the hard stop. Further writes would
    // wait, but the clean close barrier must still finish.
    limits("3", "3");
    let stopped = || db.property_int_value("rocksdb.is-write-stopped").unwrap();
    assert_eq!(stopped(), Some(0));
    db.write_versioned(
        &[Put {
            family: "default",
            key: &[1],
            timestamp: 3u128.to_be_bytes(),
            value: b"written",
        }],
        "meta",
        &[BlobOp::Put {
            key: b"index",
            val: &[10],
        }],
    )
    .unwrap();
    gate.assert_blocked("write");
    db.flush_local(true).unwrap();
    gate.assert_blocked("close");
    assert_eq!(stopped(), Some(1));
    // Native close must join the callback. Once it can return, RocksDB
    // cancels the remaining rewrite instead of finishing the whole file.
    gate.resume.send(()).unwrap();
    drop(db);
    assert!(gate.seen.load(Ordering::SeqCst) < usize::from(KEYS));
    assert_eq!(read(&path), Some(vec![10]));
    RocksBlobs::inspect_rows(&path, "meta", BlockLayout::Default)
        .unwrap()
        .read_at("default", &[1], [255; 16], |v| {
            assert_eq!(v.unwrap(), b"written")
        })
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn manual_rewrite_releases_row_lock_and_forces_overlapping_batches() {
    let path = std::env::temp_dir().join(format!("mako-rewrite-{}", std::process::id()));
    let (db, gate) = reopen(&path, false);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    assert!(db
        .bind_local_journal(Arc::new(move || {
            if count.fetch_add(1, Ordering::SeqCst) == 1 {
                return Err(std::io::Error::other("injected barrier failure"));
            }
            Ok(())
        }))
        .unwrap());
    std::thread::scope(|scope| {
        scope.spawn(|| db.compact_history("default").unwrap());
        gate.entered.recv_timeout(WAIT).unwrap();
        metadata(&db, 1).unwrap();
        assert!(metadata(&db, 2).is_err());
        assert_eq!(db.get_cf("meta", b"index").unwrap(), Some(vec![1]));
        gate.assert_blocked("overlapping write");
        gate.resume.send(()).unwrap();
    });
    metadata(&db, 3).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    db.flush_local(true).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}
