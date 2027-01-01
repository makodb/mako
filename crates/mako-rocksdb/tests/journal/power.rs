//! Cut an actual running journal after its last requested sync. A killed
//! writer leaves every acknowledged WAL byte in the OS. A power cut need
//! only retain the forced prefix, plus part of a later logical batch.
use super::*;
use mako_rocksdb::{HistoryWindow, WriteBatch, WriteOptions};
use std::{collections::BTreeSet, process::Command};

const CHILD: &str = "MAKO_POWER_CUT_ROOT";
const CHECKPOINT_POINTS: [&str; 11] = [
    "checkpoint.before-freeze",
    "checkpoint.frozen",
    "checkpoint.sealed",
    "checkpoint.validated",
    "checkpoint.manifest",
    "checkpoint.synced",
    "checkpoint.reference",
    "checkpoint.trimmed",
    "snapshot.authority",
    "checkpoint.receipts",
    "checkpoint.collected",
];

fn transaction(db: &DB, n: u8, sync: bool) {
    let mut options = WriteOptions::default();
    options.set_sync(sync);
    let tx = db.transaction_opt(&options, &Default::default());
    // No two different prefixes have the same set of keys. The two head
    // keys and the delete also expose partial application of a transaction.
    tx.put([b'k', n], [n]).unwrap();
    tx.put(b"left", [n]).unwrap();
    tx.put(b"right", [n]).unwrap();
    if n.is_multiple_of(2) {
        tx.delete(b"odd").unwrap();
    } else {
        tx.put(b"odd", [n]).unwrap();
    }
    if n == 3 {
        tx.put(b"large", vec![LARGE; 3 * WAL_BLOCK]).unwrap();
    }
    tx.commit().unwrap();
}

fn prefix(db: &DB, n: u8) {
    let head = db.get(b"left").unwrap().unwrap();
    assert_eq!(head, vec![n]);
    assert_eq!(db.get(b"right").unwrap(), Some(head));
    for i in 1..=4 {
        assert_eq!(db.get([b'k', i]).unwrap(), (i <= n).then_some(vec![i]));
    }
    assert_eq!(
        db.get(b"odd").unwrap(),
        (!n.is_multiple_of(2)).then_some(vec![n])
    );
    assert_eq!(
        db.get(b"large").unwrap(),
        (n >= 3).then(|| vec![LARGE; 3 * WAL_BLOCK])
    );
}

fn crash() -> ! {
    // SAFETY: this process only signals itself.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    unreachable!("survived SIGKILL");
}

fn child(name: &str, root: &Path, point: Option<&str>) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", &format!("power::{name}"), "--nocapture"])
        .env(CHILD, root);
    if let Some(point) = point {
        cmd.env("RAFT_HOST_CRASH_POINT", point);
    }
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.signal(),
        Some(if point.is_some() {
            libc::SIGABRT
        } else {
            libc::SIGKILL
        }),
        "{name} {point:?} {:?}: {stderr}",
        out.status
    );
    if let Some(point) = point {
        assert!(stderr.contains(&format!("crash point {point}")), "{stderr}");
    }
}

// Cover the physical header, body, padding, fragment and logical record
// boundaries in the pinned 32 KiB RocksDB log format, including every
// independently appended phase of the transactions.
fn wal_records(bytes: &[u8], mut at: usize) -> (Vec<usize>, BTreeSet<usize>) {
    let mut ends = vec![at];
    let mut positions = BTreeSet::from([at, bytes.len()]);
    while at < bytes.len() {
        let rest = WAL_BLOCK - at % WAL_BLOCK;
        if rest < 7 {
            assert!(bytes[at..at + rest].iter().all(|&b| b == 0));
            at += rest;
            positions.insert(at);
            continue;
        }
        let len = usize::from(u16::from_le_bytes(
            bytes[at + 4..at + 6].try_into().unwrap(),
        ));
        let kind = bytes[at + 6];
        assert!(
            (1..=4).contains(&kind),
            "unexpected WAL type {kind} at {at}"
        );
        assert!(7 + len <= rest);
        positions.extend([
            at + 3,
            at + 6,
            at + 7,
            at + 7 + len / 2,
            at + 6 + len,
            at + 7 + len,
        ]);
        at += 7 + len;
        if kind == 1 || kind == 4 {
            ends.push(at);
        }
    }
    assert_eq!(ends.last(), Some(&bytes.len()));
    (ends, positions)
}

fn before_checkpoint(root: &Path, journal: &Path) {
    let len = last_wal(&journal.join("base")).metadata().unwrap().len();
    fs::write(root.join("before-checkpoint"), len.to_string()).unwrap();
}

#[test]
fn controls_replay_after_kill_and_power_cut_without_per_session_files() {
    use mako_rocksdb::{HistoryOptions, SessionLimits};
    use mako_runtime::{
        rpc::Network,
        wire::{ErrorCode, GatewaySession, Message, Reply},
    };
    const WAIT: Duration = Duration::from_secs(15);
    const LIMIT: u64 = 403 << 20;
    let limits = SessionLimits {
        window: 9,
        ..SessionLimits::default()
    };
    let open = |root: &Path, create| {
        let mut cfg = config(root);
        cfg.persistence.as_mut().unwrap().create = create;
        let address = cfg.listen.clone();
        let db = DB::open_config(cfg).unwrap();
        db.wait_ready(WAIT).unwrap();
        (db, address)
    };
    let net = Network::default();
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let (db, address) = open(&root, true);
        let session = || match net
            .call(&address, Message::OpenSession(None), WAIT)
            .unwrap()
        {
            Reply::Session(Ok(Some(session))) => session,
            r => panic!("open session: {r:?}"),
        };
        // Count actual row flushes. Bottommost compaction can replace
        // bootstrap files independently of the sessions being tested.
        let flushes = || {
            Ok(fs::read_to_string(data(&root).join("LOG"))?
                .lines()
                .filter(|line| line.contains(r#""event": "flush_started""#))
                .count())
        };
        let before = live::baseline(&[&db], flushes);
        assert!(before > 0, "missing bootstrap flush event");
        db.set_session_limits(limits).unwrap();
        db.set_checkpoint_bytes(LIMIT).unwrap();
        db.put(b"covered", b"row").unwrap();
        let at = db.snapshot().timestamp().unwrap();
        db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        while db.history_status().unwrap().cutoff < at {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let cutoff = db
            .set_history(HistoryOptions {
                window: Some(HistoryWindow::KeepAll),
                max_snapshot_age_seconds: Some(7200),
            })
            .unwrap()
            .cutoff;
        let first = db.replica_status().unwrap().applied_index;
        let mut closed = Vec::new();
        for _ in 0..32 {
            let s = session();
            assert!(matches!(
                net.call(&address, Message::CloseSession(s.client), WAIT)
                    .unwrap(),
                Reply::SessionClosed(Ok(()))
            ));
            closed.push(s);
        }
        let active = session();
        assert_eq!(db.replica_status().unwrap().applied_index, first + 65);
        assert_eq!(flushes().unwrap(), before);
        let forced = last_wal(&log(&root).join("base")).metadata().unwrap().len();
        fs::write(
            root.join("controls"),
            serde_json::to_vec(&(forced, cutoff.to_be_bytes(), closed, active)).unwrap(),
        )
        .unwrap();
        db.put(b"tail", b"unforced").unwrap();
        crash();
    }

    let dir = Directory::new();
    let source = dir.0.join("source");
    child(
        "controls_replay_after_kill_and_power_cut_without_per_session_files",
        &source,
        None,
    );
    let (forced, cutoff, closed, active): (usize, [u8; 16], Vec<GatewaySession>, GatewaySession) =
        serde_json::from_slice(&fs::read(source.join("controls")).unwrap()).unwrap();
    let wal = last_wal(&log(&source).join("base"));
    let (ends, _) = wal_records(&fs::read(&wal).unwrap(), forced);
    assert_eq!(ends.len(), 5);
    // No durable copy of the covered write or the cutoff in the row DB.
    #[cfg(feature = "native-fixtures")]
    {
        let raw = layout::reopen(&data(&source), true);
        assert_eq!(layout::get(&raw, "default", b"covered"), None);
        assert!(raw
            .get_full_history_ts_low(raw.cf_handle("default").unwrap())
            .unwrap()
            .is_empty());
    }
    // A kill retains every byte. Power can leave no tail or a torn record.
    for cut in [
        None,
        Some(forced),
        Some(forced + 3),
        Some((forced + ends[1]) / 2),
    ] {
        let copy_dir = Directory::new();
        let root = copy_dir.0.join("cut");
        copy(&source, &root);
        if let Some(size) = cut {
            cut_wal(&root.join(wal.strip_prefix(&source).unwrap()), size);
        }
        let (db, address) = open(&root, false);
        assert_eq!(db.get(b"covered").unwrap(), Some(b"row".to_vec()));
        assert_eq!(
            db.get(b"tail").unwrap(),
            cut.is_none().then(|| b"unforced".to_vec())
        );
        assert_eq!(db.session_limits().unwrap(), limits);
        assert_eq!(db.replica_status().unwrap().checkpoint_bytes, LIMIT);
        let status = db.history_status().unwrap();
        assert_eq!(status.cutoff.to_be_bytes(), cutoff);
        assert_eq!(status.window, HistoryWindow::KeepAll);
        assert_eq!(status.max_snapshot_age_seconds, 7200);
        let resume = |s: GatewaySession| {
            net.call(&address, Message::OpenSession(Some((s.client, 1))), WAIT)
                .unwrap()
        };
        assert!(matches!(resume(active), Reply::Session(Ok(Some(s))) if s == active));
        for &s in &closed {
            assert!(
                matches!(resume(s), Reply::Session(Err(e)) if e.code == ErrorCode::SessionExpired)
            );
        }
    }
}

// A stop after the selector write lets us simulate cuts *inside* that
// synchronous batch, before its barrier completed. Retain every earlier
// record, including a setting that triggered the cut. The image, selector
// and range deletion must never leave a hole in the selected history.
fn checkpoint_cuts(source: &Path, journal: &Path, point: &str, check: impl Fn(&Path)) {
    let run = |cut: Option<(&Path, usize)>| {
        let dir = Directory::new();
        let root = dir.0.join("cut");
        copy(source, &root);
        if let Some((path, size)) = cut {
            cut_wal(&root.join(path.strip_prefix(source).unwrap()), size);
        }
        check(&root);
    };
    run(None);
    match point {
        "checkpoint.manifest" => {
            let file = only_checkpoint(journal).join("RAFT-HOST-MANIFEST");
            let size = file.metadata().unwrap().len() as usize;
            run(Some((&file, size / 2)));
        }
        "checkpoint.trimmed" => {
            let at = fs::read_to_string(source.join("before-checkpoint"))
                .unwrap()
                .parse()
                .unwrap();
            let file = last_wal(&journal.join("base"));
            let bytes = fs::read(&file).unwrap();
            let (ends, _) = wal_records(&bytes, at);
            assert!(ends.len() >= 2);
            let selector = ends[ends.len() - 2];
            let (_, positions) = wal_records(&bytes, selector);
            for size in positions.into_iter().filter(|&pos| pos < bytes.len()) {
                run(Some((&file, size)));
            }
        }
        _ => {}
    }
}

#[test]
fn journal_prefix_during_first_checkpoint() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = DB::open_default(data(&root)).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        transaction(&db, 1, false);
        transaction(&db, 2, true);
        transaction(&db, 3, false);
        before_checkpoint(&root, &log(&root));
        db.set_checkpoint_bytes(1).unwrap();
        std::thread::sleep(Duration::from_secs(20));
        panic!("checkpoint did not reach crash point");
    }
    for point in CHECKPOINT_POINTS {
        let dir = Directory::new();
        let source = dir.0.join("source");
        child(
            "journal_prefix_during_first_checkpoint",
            &source,
            Some(point),
        );
        checkpoint_cuts(&source, &log(&source), point, |root| {
            // The setting itself is structural and forces through the third write.
            for _ in 0..2 {
                let db = DB::open_default(data(root)).unwrap_or_else(|e| panic!("{point}: {e}"));
                prefix(&db, 3);
            }
        });
    }
}

#[test]
fn first_unforced_transaction_can_disappear_entirely() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = open_engine(&root, root.ends_with("accelerated"));
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        let tx = db.transaction();
        tx.put(b"first", b"a").unwrap();
        tx.put(b"second", b"b").unwrap();
        let journal = last_wal(&log(&root).join("base"));
        let forced = journal.metadata().unwrap().len();
        let rows = live::baseline(&[&db], || wal_sizes(&data(&root)));
        tx.commit().unwrap();
        assert_eq!(db.replica_status().unwrap().checkpoint_index, 0);
        assert_eq!(wal_sizes(&data(&root)).unwrap(), rows);
        fs::write(root.join("length"), forced.to_string()).unwrap();
        crash();
    }
    let dir = Directory::new();
    for mode in ["direct", "accelerated"] {
        let accelerated = mode == "accelerated";
        if accelerated && !cfg!(feature = "masstree-engine") {
            continue;
        }
        let source = dir.0.join(mode);
        child(
            "first_unforced_transaction_can_disappear_entirely",
            &source,
            None,
        );
        let forced = fs::read_to_string(source.join("length"))
            .unwrap()
            .parse()
            .unwrap();
        let (ends, _) = wal_records(
            &fs::read(last_wal(&log(&source).join("base"))).unwrap(),
            forced,
        );
        assert_eq!(ends.len(), 5, "{mode} {ends:?}");
        for (phase, &cut) in ends.iter().enumerate() {
            let copy_dir = Directory::new();
            let root = copy_dir.0.join("cut");
            copy(&source, &root);
            if phase < 4 {
                cut_wal(&last_wal(&log(&root).join("base")), cut);
            }
            let mut options = Options::default();
            options.set_masstree(accelerated);
            let db =
                DB::open(&options, data(&root)).unwrap_or_else(|e| panic!("{mode} {phase}: {e}"));
            assert_eq!(
                db.get(b"first").unwrap(),
                (phase >= 3).then(|| b"a".to_vec())
            );
            assert_eq!(
                db.get(b"second").unwrap(),
                (phase >= 3).then(|| b"b".to_vec())
            );
            db.put(b"next", b"c").unwrap();
            drop(db);
            let db = DB::open(&Options::default(), data(&root)).unwrap();
            assert_eq!(
                db.get(b"first").unwrap(),
                (phase >= 3).then(|| b"a".to_vec())
            );
            assert_eq!(db.get(b"next").unwrap(), Some(b"c".to_vec()));
        }
    }
}

#[test]
fn concurrent_decisions_recover_in_one_order() {
    const WRITERS: u8 = 4;
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = DB::open_default(data(&root)).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        let mut options = WriteOptions::default();
        options.set_sync(true);
        db.put_opt(b"forced", b"seed", &options).unwrap();
        let wal = last_wal(&log(&root).join("base"));
        let forced = wal.metadata().unwrap().len();
        let rows = live::baseline(&[&db], || wal_sizes(&data(&root)));
        let start = std::sync::Barrier::new(usize::from(WRITERS));
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let (start, db) = (&start, &db);
                scope.spawn(move || {
                    start.wait();
                    for n in 1..=2u8 {
                        let tx = db.transaction();
                        for key in [0, 1] {
                            tx.put([writer, n, key], [n]).unwrap();
                        }
                        tx.commit().unwrap();
                    }
                });
            }
        });
        assert_eq!(wal_sizes(&data(&root)).unwrap(), rows);
        fs::write(root.join("length"), forced.to_string()).unwrap();
        crash();
    }
    let dir = Directory::new();
    let source = dir.0.join("source");
    child("concurrent_decisions_recover_in_one_order", &source, None);
    let forced = fs::read_to_string(source.join("length"))
        .unwrap()
        .parse()
        .unwrap();
    let bytes = fs::read(last_wal(&log(&source).join("base"))).unwrap();
    let (ends, _) = wal_records(&bytes, forced);
    assert_eq!(ends.len(), 1 + usize::from(WRITERS) * 2 * 4);
    // Each successive WAL record can add at most one entire transaction.
    // The nested sets define one serialization extending every writer's
    // order, even when several indicated votes need recovery at the cut.
    let mut prior = BTreeSet::new();
    for cut in ends {
        let copy_dir = Directory::new();
        let root = copy_dir.0.join("cut");
        copy(&source, &root);
        if cut < bytes.len() {
            cut_wal(&last_wal(&log(&root).join("base")), cut);
        }
        let db = DB::open_default(data(&root)).unwrap_or_else(|e| panic!("{cut}: {e}"));
        assert_eq!(db.get(b"forced").unwrap(), Some(b"seed".to_vec()));
        let mut current = BTreeSet::new();
        for writer in 0..WRITERS {
            for n in 1..=2 {
                let left = db.get([writer, n, 0]).unwrap();
                assert_eq!(left, db.get([writer, n, 1]).unwrap());
                if let Some(value) = left {
                    assert_eq!(value, vec![n]);
                    assert!(n == 1 || current.contains(&(writer, 1)));
                    current.insert((writer, n));
                }
            }
        }
        assert!(prior.is_subset(&current));
        assert!(current.len() <= prior.len() + 1);
        prior = current;
    }
    assert_eq!(prior.len(), usize::from(WRITERS) * 2);
}

#[test]
fn journal_prefix_before_first_checkpoint() {
    check_prefix("journal_prefix_before_first_checkpoint", false);
}

#[test]
fn journal_prefix_after_first_checkpoint() {
    check_prefix("journal_prefix_after_first_checkpoint", true);
}

fn check_prefix(name: &str, checkpointed: bool) {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = DB::open_default(data(&root)).unwrap();
        transaction(&db, 1, false);
        let rows = live::baseline(&[&db], || wal_sizes(&data(&root)));
        transaction(&db, 2, true);
        let journal = last_wal(&log(&root).join("base"));
        let forced = journal.metadata().unwrap().len();
        transaction(&db, 3, false);
        let third = journal.metadata().unwrap().len();
        transaction(&db, 4, false);
        let last = journal.metadata().unwrap().len();
        assert!(forced < third && third < last);
        assert_eq!(last_wal(&log(&root).join("base")), journal);
        // There is no unforced row WAL suffix to cut independently. A
        // machine loss can discard all the dirty rows at every journal cut.
        assert_eq!(wal_sizes(&data(&root)).unwrap(), rows);
        fs::write(root.join("lengths"), format!("{forced} {third} {last}")).unwrap();
        crash();
    }
    let dir = Directory::new();
    let source = dir.0.join("source");
    fork_seed(&source, b"base");
    if checkpointed {
        checkpoint(&source);
    }
    child(name, &source, None);
    let lengths = fs::read_to_string(source.join("lengths")).unwrap();
    let [forced, third, last]: [usize; 3] = lengths
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let bytes = fs::read(last_wal(&log(&source).join("base"))).unwrap();
    assert_eq!(bytes.len(), last);
    let (ends, positions) = wal_records(&bytes, forced);
    assert_eq!(
        ends.len(),
        9,
        "two Begin, Prepare, Decide, Complete sequences"
    );
    assert_eq!(ends[4], third);
    assert!(third - forced > 3 * WAL_BLOCK);
    for cut in positions {
        let copy_dir = Directory::new();
        let root = copy_dir.0.join("cut");
        copy(&source, &root);
        if cut < last {
            cut_wal(&last_wal(&log(&root).join("base")), cut);
        }
        // A complete Decide fixes the outcome even if Complete tears.
        let expected = 2 + u8::from(cut >= ends[3]) + u8::from(cut >= ends[7]);
        let db = DB::open_default(data(&root)).unwrap_or_else(|e| {
            panic!("checkpoint={checkpointed}, cut={cut}, lengths={lengths}: {e}")
        });
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"base");
        prefix(&db, expected);
        db.put(b"next", b"recovered").unwrap();
        drop(db);
        let db = DB::open_default(data(&root)).unwrap();
        prefix(&db, expected);
        assert_eq!(db.get(b"next").unwrap().unwrap(), b"recovered");
    }
}

#[test]
fn sync_on_one_member_covers_the_shared_prefix() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let group = group(&root, true).unwrap();
        let a = group.database(11).unwrap();
        let b = group.database(22).unwrap();
        for db in [&a, &b] {
            db.set_history_window(HistoryWindow::KeepAll).unwrap();
            transaction(db, 1, false);
        }
        let rows = || {
            Ok([
                wal_sizes(&root.join("databases/11"))?,
                wal_sizes(&root.join("databases/22"))?,
            ])
        };
        let before = live::baseline(&[&a, &b], rows);
        transaction(&a, 2, false);
        transaction(&b, 2, true);
        let wal = last_wal(&root.join("log/base"));
        fs::write(
            root.join("length"),
            wal.metadata().unwrap().len().to_string(),
        )
        .unwrap();
        transaction(&a, 3, false);
        transaction(&b, 3, false);
        assert_eq!(rows().unwrap(), before);
        crash();
    }
    let dir = Directory::new();
    let source = dir.0.join("source");
    child("sync_on_one_member_covers_the_shared_prefix", &source, None);
    let forced = fs::read_to_string(source.join("length"))
        .unwrap()
        .parse()
        .unwrap();
    let (ends, _) = wal_records(
        &fs::read(last_wal(&source.join("log/base"))).unwrap(),
        forced,
    );
    assert_eq!(ends.len(), 9);
    for (record, &cut) in ends.iter().enumerate() {
        let copy_dir = Directory::new();
        let root = copy_dir.0.join("cut");
        copy(&source, &root);
        if cut < ends[8] {
            cut_wal(&last_wal(&root.join("log/base")), cut);
        }
        let g = group(&root, false).unwrap();
        for (member, decide) in [(11, 3), (22, 7)] {
            let expected = 2 + u8::from(record >= decide);
            prefix(&g.database(member).unwrap(), expected);
        }
    }
}

#[test]
fn shared_journal_forces_every_member_before_checkpoint_publication() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let group = group(&root, true).unwrap();
        let a = group.database(11).unwrap();
        let b = group.database(22).unwrap();
        for db in [&a, &b] {
            db.set_history_window(HistoryWindow::KeepAll).unwrap();
            transaction(db, 1, false);
        }
        transaction(&a, 2, false);
        transaction(&b, 2, true);
        transaction(&a, 3, false);
        transaction(&b, 3, false);
        before_checkpoint(&root, &root.join("log"));
        group.checkpoint().unwrap();
        panic!("checkpoint crash point was not reached");
    }
    for point in CHECKPOINT_POINTS {
        let dir = Directory::new();
        let source = dir.0.join("source");
        child(
            "shared_journal_forces_every_member_before_checkpoint_publication",
            &source,
            Some(point),
        );
        checkpoint_cuts(&source, &source.join("log"), point, |root| {
            // The freeze barrier covers both third transactions, even if a
            // failure interrupted the very first member's checkpoint.
            for _ in 0..2 {
                let members = group(root, false).unwrap_or_else(|e| panic!("{point}: {e}"));
                for id in [11, 22] {
                    prefix(&members.database(id).unwrap(), 3);
                }
            }
        });
    }
}

#[test]
fn full_journal_recovers_a_prepare_during_the_first_checkpoint() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = DB::open_default(data(&root)).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        db.set_checkpoint_bytes(64 << 10).unwrap();
        transaction(&db, 1, true);
        // The Prepare crosses both the trigger and the hard limit. The
        // checkpoint can run before a decision fits in the journal.
        let _ = db.put(b"oversized", vec![LARGE; 2 << 20]);
        std::thread::sleep(Duration::from_secs(20));
        panic!("checkpoint did not reach crash point");
    }
    for point in [
        "checkpoint.before-freeze",
        "checkpoint.synced",
        "checkpoint.trimmed",
    ] {
        let dir = Directory::new();
        let source = dir.0.join("source");
        child(
            "full_journal_recovers_a_prepare_during_the_first_checkpoint",
            &source,
            Some(point),
        );
        let root = dir.0.join("cut");
        copy(&source, &root);
        let db = DB::open_default(data(&root)).unwrap_or_else(|e| panic!("{point}: {e}"));
        prefix(&db, 1);
        assert_eq!(db.get(b"oversized").unwrap(), None);
        db.put(b"oversized", b"retry").unwrap();
        drop(db);
        assert_eq!(
            DB::open_default(data(&root))
                .unwrap()
                .get(b"oversized")
                .unwrap(),
            Some(b"retry".to_vec())
        );
    }
}

#[test]
fn empty_sync_batch_forces_an_earlier_transaction() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let db = DB::open_default(data(&root)).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        transaction(&db, 1, false);
        let mut sync = WriteOptions::default();
        sync.set_sync(true);
        db.write_opt(WriteBatch::default(), &sync).unwrap();
        let wal = last_wal(&log(&root).join("base"));
        fs::write(
            root.join("length"),
            wal.metadata().unwrap().len().to_string(),
        )
        .unwrap();
        transaction(&db, 2, false);
        crash();
    }
    let dir = Directory::new();
    let root = dir.0.join("db");
    child(
        "empty_sync_batch_forces_an_earlier_transaction",
        &root,
        None,
    );
    let cut = fs::read_to_string(root.join("length"))
        .unwrap()
        .parse()
        .unwrap();
    cut_wal(&last_wal(&log(&root).join("base")), cut);
    prefix(&DB::open_default(data(&root)).unwrap(), 1);
}

// Local shards have independent journals. Each log record is forced before
// its receipt. Model a failure inside a *later* record, retaining all earlier
// forced bytes. Reuse the same loopback endpoints for participant recovery.
fn shards(root: &Path, create: bool) -> [DB; 2] {
    shard_configs(root, create).map(open_shard)
}

fn open_shard(cfg: mako_runtime::node::Config) -> DB {
    let db = DB::open_config(cfg).unwrap();
    db.wait_ready(Duration::from_secs(20)).unwrap();
    db
}

fn shard_configs(root: &Path, create: bool) -> [mako_runtime::node::Config; 2] {
    let addresses = root.join("endpoints");
    if create {
        fs::create_dir_all(root).unwrap();
        fs::write(&addresses, mako_test_ports::addresses(2).join("\n")).unwrap();
    }
    let peers: BTreeMap<u32, String> = fs::read_to_string(addresses)
        .unwrap()
        .lines()
        .enumerate()
        .map(|(i, a)| (i as u32, a.to_owned()))
        .collect();
    [0, 1].map(|owner| {
        let path = root.join(owner.to_string());
        let mut cfg = config(&path);
        cfg.nodes = 2;
        cfg.workers = 2;
        cfg.owner = owner;
        cfg.peers = peers.clone();
        cfg.listen = peers[&owner].clone();
        cfg.persistence.as_mut().unwrap().create = create;
        let mut other = cfg.tables[0].clone();
        other.id = 2;
        other.name = "other".into();
        other.initial_owner = 1;
        cfg.tables.push(other);
        let mako_runtime::node::EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
            unreachable!()
        };
        history.window = Some(HistoryWindow::KeepAll);
        cfg
    })
}

fn cross(db: &DB, n: u8, sync: bool) {
    let mut options = WriteOptions::default();
    options.set_sync(sync);
    let tx = db.transaction_opt(&options, &Default::default());
    tx.put(b"key", [n]).unwrap();
    tx.put_cf(db.cf_handle("other").unwrap(), b"key", [n])
        .unwrap();
    tx.commit().unwrap();
}

fn check_shards(root: &Path, expected: u8) {
    check_pair(shards(root, false), expected);
}

fn check_pair([db, _other]: [DB; 2], expected: u8) {
    let other = db.cf_handle("other").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        // Current reads start participant recovery. A historical snapshot
        // overlapping an unresolved vote is intentionally unavailable.
        let values = [db.get(b"key"), db.get_cf(other, b"key")];
        for value in &values {
            match value {
                Ok(row) => assert_eq!(row, &Some(vec![expected])),
                Err(error) => assert_eq!(error.kind(), ErrorKind::Busy, "{error}"),
            }
        }
        if values.iter().all(Result::is_ok) {
            let a = db.cf_handle("default").unwrap();
            let results = db.snapshot().multi_get_cf([(a, b"key"), (other, b"key")]);
            assert_eq!(results.len(), 2);
            for value in results {
                assert_eq!(value.unwrap(), Some(vec![expected]));
            }
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "unresolved participants: {values:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shard_wals(root: &Path) -> [PathBuf; 4] {
    let a = root.join("0");
    let b = root.join("1");
    [
        last_wal(&log(&a).join("base")),
        last_wal(&data(&a)),
        last_wal(&log(&b).join("base")),
        last_wal(&data(&b)),
    ]
}

#[test]
fn independent_shards_during_checkpoint() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let pair = shards(&root, true);
        cross(&pair[0], 1, true);
        before_checkpoint(&root, &log(&root.join("0")));
        pair[0].set_checkpoint_bytes(1).unwrap();
        std::thread::sleep(Duration::from_secs(20));
        panic!("checkpoint did not reach crash point");
    }
    for point in CHECKPOINT_POINTS {
        let dir = Directory::new();
        let source = dir.0.join("source");
        child("independent_shards_during_checkpoint", &source, Some(point));
        checkpoint_cuts(&source, &log(&source.join("0")), point, |root| {
            check_shards(root, 1);
        });
    }
}

// Number of complete batches, and whether the next is torn. Each shard
// forces its journal before applying the corresponding working row batch.
type FileCut = (usize, bool);
fn phase(n: usize) -> [[FileCut; 2]; 5] {
    let old = (n, false);
    let partial = (n, true);
    let saved = (n + 1, false);
    [
        [old, old],
        [partial, old],
        [saved, old],
        [saved, partial],
        [saved, saved],
    ]
}

#[test]
fn independent_shards_force_each_phase_across_power_cuts() {
    shard_cuts(
        "independent_shards_force_each_phase_across_power_cuts",
        false,
    );
}

#[test]
fn independent_shards_after_checkpoint() {
    shard_cuts("independent_shards_after_checkpoint", true);
}

fn shard_cuts(name: &str, checkpointed: bool) {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        let pair = shards(&root, true);
        cross(&pair[0], 1, true);
        if checkpointed {
            for db in &pair {
                db.set_checkpoint_bytes(1).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                loop {
                    let s = db.replica_status().unwrap();
                    if !s.checkpointing && s.checkpoint_index == s.applied_index {
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline, "{s:?}");
                    std::thread::sleep(Duration::from_millis(20));
                }
                db.set_checkpoint_bytes(2 << 30).unwrap();
            }
            // Start each tail in a live WAL after checkpoint rotation.
            cross(&pair[0], 1, true);
        }
        let files = shard_wals(&root);
        let lengths = files
            .each_ref()
            .map(|p| p.metadata().unwrap().len().to_string());
        cross(&pair[0], 2, false);
        assert_eq!(files, shard_wals(&root));
        fs::write(root.join("lengths"), lengths.join(" ")).unwrap();
        crash();
    }
    let dir = Directory::new();
    let source = dir.0.join("source");
    child(name, &source, None);
    let lengths = fs::read_to_string(source.join("lengths")).unwrap();
    let files = shard_wals(&source);
    let ends: Vec<_> = lengths
        .split_whitespace()
        .zip(files.iter())
        .map(|(s, f)| wal_records(&fs::read(f).unwrap(), s.parse().unwrap()).0)
        .collect();
    // Coordinator Begin, Prepare, Decide, Complete. The other journal
    // has Prepare and Complete. Each has a matching working batch.
    assert_eq!(
        ends.iter().map(Vec::len).collect::<Vec<_>>(),
        [5, 5, 3, 3],
        "{ends:?}"
    );
    let mut cases = BTreeSet::new();
    // A alone records Begin and Decide. The decision requires both votes.
    for (n, b) in [(0, 0), (2, 1)] {
        for [log, rows] in phase(n) {
            cases.insert([log, rows, (b, false), (b, false)]);
        }
    }
    // Take the product of the two shards' independent Prepare cuts and
    // again for Complete. Include both orders and simultaneous torn tails.
    for (a, b) in [(1, 0), (3, 1)] {
        for [aj, ar] in phase(a) {
            for [bj, br] in phase(b) {
                cases.insert([aj, ar, bj, br]);
            }
        }
    }
    assert_eq!(cases.len(), 57);
    for cuts in cases {
        let fixture = Directory::new();
        let root = fixture.0.join("cut");
        copy(&source, &root);
        for (i, path) in shard_wals(&root).iter().enumerate() {
            let (count, torn) = cuts[i];
            let mut cut = ends[i][count];
            if torn {
                cut += (ends[i][count + 1] - cut) / 2;
            }
            if cut < *ends[i].last().unwrap() {
                cut_wal(path, cut);
            }
        }
        let expected = 1 + u8::from(cuts[0].0 >= 3);
        eprintln!("checkpoint={checkpointed} cuts={cuts:?} expected={expected}");
        if !checkpointed
            && matches!(cuts, [(2 | 3, false), _, (1, false), (1, false)])
            && cuts[0] == cuts[1]
        {
            // The participant can receive a read before the coordinator
            // has restarted. Never guess the missing decision. Once the
            // coordinator returns, even continuous reads must make progress.
            let late = fixture.0.join("participant-first");
            copy(&root, &late);
            let [a, b] = shard_configs(&late, false);
            let b = open_shard(b);
            let other = b.cf_handle("other").unwrap();
            assert_eq!(b.get_cf(other, b"key").unwrap_err().kind(), ErrorKind::Busy);
            check_pair([open_shard(a), b], expected);
        }
        check_shards(&root, expected);
    }
}
