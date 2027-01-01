//! Mako book, "Read-only snapshots" and "Automatic checkpoints and log size".
#![cfg(feature = "rocksdb-engine")]

mod model;

use mako_rocksdb::{
    ErrorKind, HistoryLimit, HistoryWindow, IteratorMode, MakoTimestamp, Options, ReadOptions,
    Snapshot, WriteBatch, DB,
};
use model::Rng;
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const FAMILIES: [&str; 3] = ["default", "orders", "receipts"];
const KEYS: [&[u8]; 5] = [b"a", b"a\0", b"a\xff", b"b", b"\xff"];
type Rows = [model::Rows; 3];
const LIMIT: u64 = 48 << 10;
const PAYLOAD: u64 = 64 << 10;

fn check(db: &DB, view: &Snapshot<'_>, rows: &Rows) {
    let at = view.timestamp().unwrap();
    for (name, table) in FAMILIES.iter().zip(rows) {
        let cf = db.cf_handle(name).unwrap();
        let actual = model::scan(view.iterator_cf(cf, IteratorMode::Start));
        assert_eq!(&actual, table, "scan {name} at {at:?}");
        let values = view.multi_get_cf(KEYS.map(|key| (cf, key)));
        assert_eq!(values.len(), KEYS.len());
        for (key, value) in KEYS.iter().zip(values) {
            assert_eq!(
                value.unwrap().as_ref(),
                table.get(*key),
                "point {name} {key:?} at {at:?}"
            );
        }
    }
}

fn edit(db: &DB, rng: &mut Rng, rows: &mut Rows) {
    let mut batch = WriteBatch::default();
    for _ in 0..1 + rng.pick(6) {
        let index = rng.pick(FAMILIES.len());
        let cf = db.cf_handle(FAMILIES[index]).unwrap();
        let key = KEYS[rng.pick(KEYS.len())];
        if rng.pick(3) == 0 {
            batch.delete_cf(cf, key);
            rows[index].remove(key);
        } else {
            let bytes = rng.next().to_be_bytes();
            let value = &bytes[..rng.pick(9)];
            batch.put_cf(cf, key, value);
            rows[index].insert(key.to_vec(), value.to_vec());
        }
    }
    db.write(batch).unwrap();
}

fn snapshots(db: &DB, rng: &mut Rng, edits: usize) -> Vec<(MakoTimestamp, Rows)> {
    let mut rows = Rows::default();
    db.put(b"always", b"sentinel").unwrap();
    rows[0].insert(b"always".to_vec(), b"sentinel".to_vec());
    db.put(KEYS[0], b"original").unwrap();
    rows[0].insert(KEYS[0].to_vec(), b"original".to_vec());
    let mut past = vec![];
    let mut held = Vec::new();
    let mut cutoff = MakoTimestamp::ZERO;
    // Only one writer. Every timestamp here is between completed batches.
    for step in 0..edits {
        let view = db.snapshot();
        let at = view.timestamp().unwrap();
        check(db, &view, &rows);
        past.push((at, rows.clone()));
        if step == 0 || rng.pick(2) == 0 {
            held.push((view, step));
        } else {
            drop(view);
        }
        if held.len() > 3 || (held.len() > 1 && rng.pick(3) == 0) {
            held.remove(1 + rng.pick(held.len() - 1));
        }
        if step == 4 {
            db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
        }
        edit(db, rng, &mut rows);
        let status = db.history_status().unwrap();
        assert!(
            status.cutoff >= cutoff && status.cutoff <= past[0].0,
            "{status:?}"
        );
        assert_eq!(status.oldest_snapshot, Some(past[0].0));
        cutoff = status.cutoff;
        for (pin, index) in &held {
            assert_eq!(pin.timestamp().unwrap(), past[*index].0);
            check(db, pin, &past[*index].1);
        }
    }
    let last = db.snapshot();
    check(db, &last, &rows);
    past.push((last.timestamp().unwrap(), rows));
    db.set_history_window(HistoryWindow::KeepAll).unwrap();
    past
}

fn expire(db: &DB) {
    db.set_max_snapshot_age_seconds(1).unwrap();
    let view = db.snapshot();
    let mut options = ReadOptions::default();
    options.set_snapshot(&view);
    let mut raw = view.raw_iterator();
    raw.seek_to_first();
    assert!(raw.valid());
    thread::sleep(Duration::from_millis(1010));
    assert_eq!(
        view.get(KEYS[0]).unwrap_err().kind(),
        ErrorKind::SnapshotTooOld
    );
    assert!(!raw.valid());
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::SnapshotTooOld);
    drop(view);
    db.set_max_snapshot_age_seconds(600).unwrap();
    assert_eq!(
        db.get_opt(KEYS[0], &options).unwrap_err().kind(),
        ErrorKind::SnapshotTooOld
    );
}

// Overwrite one hot row through repeated automatic cuts. Sample after each cut,
// excluding the interval where an admitted write may cross the hard limit.
fn overwrite(
    db: &DB,
    rng: &mut Rng,
    cuts: usize,
    rows: &mut Rows,
    mut floor: MakoTimestamp,
) -> MakoTimestamp {
    let mut previous = db.replica_status().unwrap().checkpoint_index;
    let mut pin = Some((db.snapshot(), rows.clone()));
    for round in 0..cuts {
        let mut value = vec![0; PAYLOAD as usize];
        for chunk in value.chunks_exact_mut(8) {
            chunk.copy_from_slice(&rng.next().to_le_bytes());
        }
        db.put(KEYS[0], &value).unwrap();
        rows[0].insert(KEYS[0].to_vec(), value);
        let start = Instant::now();
        let mut sample = None;
        loop {
            let s = db.replica_status().unwrap();
            assert_eq!(s.checkpoint_bytes, LIMIT);
            assert_eq!(s.hard_log_limit_bytes, LIMIT + (1 << 20));
            assert_eq!(s.checkpoint_error, None);
            if s.checkpoint_index > previous && !s.checkpointing && s.applied_log_bytes < LIMIT {
                assert!(s.retained_log_bytes < LIMIT, "{s:?}");
                let prop = |name| db.property_int_value(name).unwrap().unwrap();
                let files = prop("rocksdb.total-sst-files-size");
                let buffered = prop("rocksdb.num-entries-active-mem-table")
                    + prop("rocksdb.num-entries-imm-mem-tables");
                // One incompressible payload per hot version. Count every
                // unflushed entry as a whole payload. After warm-up, even
                // including compaction slack, this must stay bounded as the
                // number of rounds grows. Cold files have no short deadline.
                let bytes = files + buffered * PAYLOAD;
                eprintln!(
                    "round={round} cut={} log={} sst={files} buffered={buffered}",
                    s.checkpoint_index, s.retained_log_bytes
                );
                if round >= 8 {
                    assert!(
                        (1..=9 * PAYLOAD).contains(&bytes),
                        "hot rows: {bytes} bytes after {} overwrites",
                        round + 1
                    );
                }
                // These counters are separate reads. Check the bound even
                // during compaction, then require stable counts for this cut.
                // Other families can have pending work until the next write.
                let current = (s.checkpoint_index, files, buffered);
                if sample.replace(current) == Some(current) {
                    previous = s.checkpoint_index;
                    break;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "no settled cut in round {round}: {s:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        check(db, &db.snapshot(), rows);
        if let Some((view, saved)) = &pin {
            check(db, view, saved);
            let at = view.timestamp().unwrap();
            assert!(db.history_status().unwrap().cutoff <= at);
            if round == 1 {
                // Keep the old view through two cuts, then allow cleanup.
                pin = None;
            }
        }
        if round % 4 == 3 || round + 1 == cuts {
            // Separate cleanup epochs even on a very fast disk.
            let start = Instant::now();
            loop {
                let s = db.history_status().unwrap();
                assert!(s.cutoff >= floor, "{s:?}");
                if s.held_by == HistoryLimit::CaughtUp {
                    assert!(s.cutoff > floor);
                    floor = s.cutoff;
                    check(db, &db.snapshot_at(floor).unwrap(), rows);
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(4),
                    "no cleanup: {s:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    floor
}

fn gone(db: &DB, at: MakoTimestamp) {
    match db.snapshot_at(at) {
        Err(e) => assert_eq!(e.kind(), ErrorKind::SnapshotTooOld, "old time {at:?}"),
        Ok(_) => panic!("accepted expired time {at:?}"),
    }
}

fn history(root: &Path, rng: &mut Rng, scale: usize) {
    // Keep two measured cuts beyond warm-up, including a final cleanup
    // check. Scaled runs retain their full number of edits and cuts.
    let (edits, cuts) = if scale == 1 {
        (10, 10)
    } else {
        (16 * scale + 1, 16 * scale)
    };
    let path = root.join("history");
    let mut opts = Options::default();
    opts.create_if_missing(true);
    opts.set_history_window(HistoryWindow::Seconds(1));
    opts.set_checkpoint_bytes(LIMIT).unwrap();
    let db = DB::open_cf(&opts, &path, FAMILIES).unwrap();
    let past = snapshots(&db, rng, edits);
    let floor = db.history_status().unwrap().cutoff;
    let mut saved = ReadOptions::default();
    saved.set_snapshot(&db.snapshot());
    assert_eq!(
        db.get_opt(b"always", &saved).unwrap(),
        Some(b"sentinel".to_vec())
    );
    drop(db);

    let reopen = || DB::open_cf(&Options::default(), &path, FAMILIES).unwrap();
    let db = reopen();
    assert!(
        db.get_opt(b"always", &saved).is_err(),
        "accepted another handle's snapshot"
    );
    drop(saved);
    assert_eq!(db.history_status().unwrap().window, HistoryWindow::KeepAll);
    for (at, rows) in &past {
        check(&db, &db.snapshot_at(*at).unwrap(), rows);
    }
    expire(&db);
    db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    let mut rows = past.last().unwrap().1.clone();
    let edge = overwrite(&db, rng, cuts, &mut rows, floor);
    for &(at, _) in &past {
        gone(&db, at);
    }
    assert!(edge > past.last().unwrap().0);
    check(&db, &db.snapshot_at(edge).unwrap(), &rows);
    db.set_history_window(HistoryWindow::KeepAll).unwrap();
    drop(db);

    let db = reopen();
    assert_eq!(db.history_status().unwrap().cutoff, edge);
    for (at, _) in past {
        gone(&db, at);
    }
    check(&db, &db.snapshot_at(edge).unwrap(), &rows);
    check(&db, &db.snapshot(), &rows);
}

#[test]
fn retained_versions() {
    model::run("history", history);
}
