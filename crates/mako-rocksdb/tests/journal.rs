//! Exercise the public open path. A refused journal must not cause even a
//! native recovery, a placement switch or repair of the convenience link.
//! Only an omitted, empty controller LOCK may be created before the checks.
#![cfg(feature = "rocksdb-engine")]

#[path = "support/client_loss.rs"]
mod client_loss;
#[path = "support/live.rs"]
mod live;
use client_loss::crash_handle;
use mako_rocksdb::{
    ApplicationOptions, DatabaseGroup, Error, ErrorKind, GroupOptions, IteratorMode, Options,
    ReplicaPeer, ReplicationOptions, DB,
};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::{
        fs::{symlink, MetadataExt},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(feature = "native-fixtures")]
#[allow(dead_code)]
#[path = "native/layout.rs"]
mod layout;

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("mako-journal-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy(&entry.path(), &dest);
        } else if kind.is_symlink() {
            symlink(fs::read_link(entry.path()).unwrap(), dest).unwrap();
        } else {
            assert!(kind.is_file());
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

#[derive(PartialEq)]
struct FileState {
    inode: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
    target: Option<PathBuf>,
    bytes: Vec<u8>,
}

fn inventory(path: &Path, files: &mut BTreeMap<PathBuf, FileState>) {
    let m = fs::symlink_metadata(path).unwrap();
    files.insert(
        path.to_owned(),
        FileState {
            inode: m.ino(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
            target: m.is_symlink().then(|| fs::read_link(path).unwrap()),
            bytes: if m.is_file() {
                fs::read(path).unwrap()
            } else {
                Vec::new()
            },
        },
    );
    if m.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            inventory(&entry.unwrap().path(), files);
        }
    }
}

fn unchanged<T, E: std::fmt::Display>(dir: &Directory, open: impl FnOnce() -> Result<T, E>) -> E {
    let mut before = BTreeMap::new();
    inventory(&dir.0, &mut before);
    let error = open().err().expect("journal accepted");
    let mut after = BTreeMap::new();
    inventory(&dir.0, &mut after);
    for path in before.keys().chain(after.keys()) {
        assert!(
            before.get(path) == after.get(path),
            "changed {} on {error}",
            path.display()
        );
    }
    error
}

fn refused<T>(
    dir: &Directory,
    kind: ErrorKind,
    reason: &str,
    open: impl FnOnce() -> Result<T, Error>,
) {
    let error = unchanged(dir, open);
    assert_eq!(error.kind(), kind, "{error}");
    assert!(error.to_string().contains(reason), "{error}");
}

fn data(root: &Path) -> PathBuf {
    root.join("data")
}
fn log(root: &Path) -> PathBuf {
    root.join("data.mako/node/log")
}
fn open_lock(path: impl AsRef<Path>) -> fs::File {
    fs::File::options()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}
fn create(root: &Path, value: Option<&[u8]>) {
    let db = DB::open_default(data(root)).unwrap();
    if let Some(v) = value {
        db.put(b"shared", v).unwrap();
    }
}
fn replace(root: &Path, source: &Path) {
    fs::rename(log(root), root.join("original")).unwrap();
    fs::rename(log(source), log(root)).unwrap();
}
fn check(dir: &Directory, root: &Path, reason: &str) {
    refused(dir, ErrorKind::Corruption, reason, || {
        DB::open_default(data(root))
    });
}

#[test]
fn foreign_journal_shorter_equal_longer_and_empty() {
    let dir = Directory::new();
    for (i, writes) in [0, 1, 2, 0].into_iter().enumerate() {
        let a = dir.0.join(format!("a{i}"));
        let b = dir.0.join(format!("b{i}"));
        create(&a, (i != 3).then_some(b"A"));
        create(&b, (writes > 0).then_some(b"B"));
        if writes == 2 {
            DB::open_default(data(&b))
                .unwrap()
                .put(b"extra", b"B-only")
                .unwrap();
        }
        replace(&a, &b);
        check(&dir, &a, "journal database ID mismatch");
        fs::rename(log(&a), log(&b)).unwrap();
        fs::rename(a.join("original"), log(&a)).unwrap();
        let db = DB::open_default(data(&a)).unwrap();
        assert_eq!(db.get(b"shared").unwrap(), (i != 3).then(|| b"A".to_vec()));
        assert_eq!(db.get(b"extra").unwrap(), None);
    }
}

// A fork that compares positions must not pick up a timed history
// command on just one of its branches. Persist this across every reopen.
fn fork_seed(root: &Path, value: &[u8]) {
    let db = DB::open_default(data(root)).unwrap();
    db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
        .unwrap();
    db.put(b"shared", value).unwrap();
}

#[test]
fn divergent_snapshot_settings_at_equal_checkpoint_positions_do_not_match() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&a, b"identical");
    copy(&a, &b);
    let branch = |root: &Path, seconds| {
        DB::open_default(data(root))
            .unwrap()
            .set_max_snapshot_age_seconds(seconds)
            .unwrap();
        checkpoint(root)
    };
    assert_eq!(branch(&a, 600), branch(&b, 7200));
    replace(&a, &b);
    check(&dir, &a, "history mismatch");
}

#[test]
fn diverged_copies_match_ids_but_not_history() {
    let dir = Directory::new();
    for longer in [false, true] {
        let a = dir.0.join(format!("a{longer}"));
        let b = dir.0.join(format!("b{longer}"));
        fork_seed(&a, b"common");
        copy(&a, &b);
        create(&a, Some(b"A"));
        create(&b, Some(b"B"));
        if longer {
            DB::open_default(data(&b))
                .unwrap()
                .put(b"extra", b"B-only")
                .unwrap();
        }
        replace(&a, &b);
        check(&dir, &a, "journal history mismatch");
    }
}

#[test]
fn stale_journal_refused_but_old_data_accepts_its_suffix() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    create(&a, Some(b"first"));
    copy(&a, &b);
    create(&a, Some(b"second"));
    replace(&a, &b);
    check(&dir, &a, "journal behind");
    fs::rename(a.join("original"), log(&b)).unwrap();
    for _ in 0..2 {
        let db = DB::open_default(data(&b)).unwrap();
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"second");
    }
}

#[test]
fn a_stopped_restore_resumes_the_original_voter_and_transaction_history() {
    for shared in [false, true] {
        let dir = Directory::new();
        let original = dir.0.join("original");
        let restored = dir.0.join("restored");
        let open = |root: &Path, create| {
            if shared {
                group(root, create).unwrap().database(11).unwrap()
            } else {
                DB::open_default(data(root)).unwrap()
            }
        };
        let (before, id) = {
            let db = open(&original, true);
            // Compare exact positions across the crash without a history tick.
            db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
                .unwrap();
            let tx = db.transaction();
            tx.put(b"key", b"saved").unwrap();
            let id = tx.transaction_id().unwrap();
            tx.commit().unwrap();
            let status = db.replica_status().unwrap();
            crash_handle(db);
            (status, id)
        };
        // Stop the original first and keep it stopped. A full restore copies
        // the very same voter, including its authority to write on its own.
        copy(&original, &restored);
        let db = open(&restored, false);
        let after = db.check_authority(Duration::from_secs(5)).unwrap();
        assert!(before.group_id.is_some());
        if shared {
            let marker = fs::read(restored.join("GROUP")).unwrap();
            assert_eq!(marker[..8], before.group_id.unwrap().to_be_bytes());
        }
        assert_eq!(after.group_id, before.group_id);
        assert_eq!(after.replica_id, before.replica_id);
        assert_eq!(after.voters, before.voters);
        assert_eq!(after.applied_index, before.applied_index);
        assert_eq!(db.resolve(id).unwrap(), mako_rocksdb::Outcome::Commit);
        assert_eq!(db.get(b"key").unwrap().unwrap(), b"saved");
        db.put(b"key", b"resumed").unwrap();
    }
}

#[test]
fn a_stopped_backup_can_omit_only_the_empty_controller_lock_on_reopen() {
    let dir = Directory::new();
    let original = dir.0.join("original");
    let restored = dir.0.join("restored");
    let other = dir.0.join("other");
    create(&original, Some(b"saved"));
    copy(&original, &restored);
    let controller = restored.join("data.mako");
    let lock = controller.join("LOCK");
    fs::remove_file(&lock).unwrap();
    {
        let db = DB::open_default(data(&restored)).unwrap();
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"saved");
        assert!(matches!(
            open_lock(&lock).try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
    }
    assert!(fs::read(&lock).unwrap().is_empty());
    create(&other, Some(b"foreign"));
    replace(&restored, &other);
    fs::remove_file(&lock).unwrap();
    let mut before = BTreeMap::new();
    inventory(&dir.0, &mut before);
    let error = DB::open_default(data(&restored))
        .err()
        .expect("foreign journal");
    assert_eq!(error.kind(), ErrorKind::Corruption, "{error}");
    assert!(error.to_string().contains("journal database ID mismatch"));
    let mut after = BTreeMap::new();
    inventory(&dir.0, &mut after);
    assert!(fs::symlink_metadata(&lock).unwrap().is_file());
    assert!(after.remove(&lock).unwrap().bytes.is_empty());
    // Adding a single directory entry updates its parent's timestamps.
    let parent = before.get_mut(&controller).unwrap();
    parent.modified = after[&controller].modified;
    parent.changed = after[&controller].changed;
    assert!(
        before == after,
        "unexpected modification when restoring LOCK"
    );
    check(&dir, &restored, "journal database ID mismatch");
}

#[test]
fn journal_link_checks_the_target_before_repairing_any_public_link() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    create(&a, Some(b"A"));
    create(&b, Some(b"B"));
    let saved = a.join("saved");
    fs::rename(log(&a), &saved).unwrap();
    fs::remove_file(data(&a)).unwrap();
    symlink(log(&b), log(&a)).unwrap();
    check(&dir, &a, "journal database ID mismatch");
    fs::remove_file(log(&a)).unwrap();
    symlink(saved, log(&a)).unwrap();
    let db = DB::open_default(data(&a)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"A");
    assert!(data(&a).is_symlink());
}

#[test]
fn journal_link_honors_the_target_lease_even_in_a_backup_without_a_lock_file() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    create(&a, Some(b"same"));
    copy(&a, &b);
    fs::rename(log(&a), a.join("saved")).unwrap();
    symlink(log(&b), log(&a)).unwrap();
    let lease = log(&b).with_file_name(".log.lock");
    for path in [&lease, &log(&b)] {
        let lock = if path == &lease {
            open_lock(path)
        } else {
            fs::File::open(path).unwrap()
        };
        lock.try_lock().unwrap();
        refused(&dir, ErrorKind::Busy, "log directory is locked", || {
            DB::open_default(data(&a))
        });
        drop(lock);
        if path == &lease {
            fs::remove_file(path).unwrap();
        }
    }
    let db = DB::open_default(data(&a)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"same");
}

#[test]
fn controller_busy_read_error_and_invalid_selector_are_distinct() {
    let dir = Directory::new();
    let root = dir.0.join("db");
    create(&root, Some(b"saved"));
    let control = root.join("data.mako");
    let lease = open_lock(control.join("LOCK"));
    lease.try_lock().unwrap();
    let busy = unchanged(&dir, || DB::open_default(data(&root)));
    assert_eq!(busy.kind(), ErrorKind::Busy, "{busy}");
    drop(lease);
    let current = control.join("CURRENT");
    let saved = fs::read(&current).unwrap();
    fs::write(&current, [0xff]).unwrap();
    let invalid = unchanged(&dir, || DB::open_default(data(&root)));
    assert_eq!(invalid.kind(), ErrorKind::Corruption, "{invalid}");
    fs::remove_file(&current).unwrap();
    fs::create_dir(&current).unwrap();
    let retry = unchanged(&dir, || DB::open_default(data(&root)));
    assert_eq!(retry.kind(), ErrorKind::IOError, "{retry}");
    fs::remove_dir(&current).unwrap();
    fs::write(&current, saved).unwrap();
    let db = DB::open_default(data(&root)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"saved");
}

const STOP_ROOT: &str = "MAKO_SUDDEN_STOP_ROOT";
const STOP_ENGINE: &str = "MAKO_SUDDEN_STOP_MASSTREE";

/// The acknowledged state after `round`. Every key gets several versions per
/// round, and odd rounds leave a delete as the newest version.
fn rows(round: u32) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut rows = BTreeMap::from([
        (b"back".to_vec(), format!("back-{round}").into_bytes()),
        (b"empty".to_vec(), Vec::new()),
        (b"over".to_vec(), format!("second-{round}").into_bytes()),
    ]);
    if round.is_multiple_of(2) {
        rows.insert(b"gone".to_vec(), format!("kept-{round}").into_bytes());
    }
    rows
}

fn open_engine(root: &Path, masstree: bool) -> DB {
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_masstree(masstree);
    let db = DB::open(&options, data(root)).unwrap();
    db.wait_ready(Duration::from_secs(20)).unwrap();
    db
}

/// Check the previous round first, so each open proves the last stop.
fn next_round(db: &DB, round: u32) {
    let read = |mode| {
        db.iterator(mode)
            .map(|row| row.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
            .collect::<Vec<_>>()
    };
    let expected = match round.checked_sub(1) {
        Some(prior) => rows(prior),
        None => BTreeMap::new(),
    };
    let mut forward = expected.clone().into_iter().collect::<Vec<_>>();
    assert_eq!(read(IteratorMode::Start), forward, "round {round}");
    forward.reverse();
    assert_eq!(read(IteratorMode::End), forward, "round {round}");
    for key in [b"back".as_slice(), b"empty", b"gone", b"over"] {
        assert_eq!(db.get(key).unwrap().as_ref(), expected.get(key));
    }
    db.put(b"over", b"first").unwrap();
    db.put(b"over", format!("second-{round}")).unwrap();
    db.put(b"back", b"before").unwrap();
    db.delete(b"back").unwrap();
    db.put(b"back", format!("back-{round}")).unwrap();
    db.put(b"empty", b"").unwrap();
    db.put(b"gone", format!("kept-{round}")).unwrap();
    if round % 2 == 1 {
        db.delete(b"gone").unwrap();
    }
}

/// Child of the next test. It dies without closing anything.
#[test]
fn sudden_stop_child() {
    let Some(root) = std::env::var_os(STOP_ROOT).map(PathBuf::from) else {
        return;
    };
    let round = std::env::var("MAKO_SUDDEN_STOP_ROUND")
        .unwrap()
        .parse()
        .unwrap();
    let db = open_engine(&root, std::env::var_os(STOP_ENGINE).is_some());
    next_round(&db, round);
    // SAFETY: this process only signals itself.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    unreachable!("survived SIGKILL");
}

#[test]
fn overwrites_and_deletes_reopen_after_clean_and_sudden_stops() {
    let engines: &[bool] = if cfg!(feature = "masstree-engine") {
        &[false, true]
    } else {
        &[false]
    };
    for &masstree in engines {
        let dir = Directory::new();
        // Clean and sudden stops follow both an even and an odd round, and
        // each kind also follows itself.
        for (round, sudden) in [false, false, true, true, false, true, false]
            .into_iter()
            .enumerate()
        {
            let round = round as u32;
            if !sudden {
                next_round(&open_engine(&dir.0, masstree), round);
                continue;
            }
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["sudden_stop_child", "--exact", "--nocapture"])
                .env(STOP_ROOT, &dir.0)
                .env("MAKO_SUDDEN_STOP_ROUND", round.to_string());
            if masstree {
                child.env(STOP_ENGINE, "1");
            }
            let status = child.status().unwrap();
            assert_eq!(status.signal(), Some(libc::SIGKILL), "round {round}");
        }
        next_round(&open_engine(&dir.0, masstree), 7);
    }
}

#[cfg(feature = "native-fixtures")]
#[test]
fn keep_all_at_zero_is_bound_to_its_last_receipt_even_after_more_writes() {
    const META: &str = "__mako_internal_v2";
    let dir = Directory::new();
    for trimmed in [false, true] {
        let root = dir.0.join(format!("zero-{trimmed}"));
        let path = data(&root);
        let read = || {
            let db = layout::reopen(&path, true);
            let meta = db.cf_handle(META).unwrap();
            let stamp = db.get_cf(meta, [0, 16]).unwrap().unwrap();
            assert_eq!(stamp.len(), 24);
            assert_eq!(&stamp[..16], &[0; 16]);
            let index = u64::from_be_bytes(stamp[16..].try_into().unwrap());
            assert_ne!(index, 0);
            (index, db.get_cf(meta, [0, 10, 7]).unwrap().unwrap())
        };
        let edit = |record: Option<&[u8]>| {
            let db = layout::reopen(&path, false);
            let meta = db.cf_handle(META).unwrap();
            match record {
                None => db.delete_cf(meta, [0, 10, 7]).unwrap(),
                Some(bytes) => db.put_cf(meta, [0, 10, 7], bytes).unwrap(),
            }
        };
        DB::open_default(&path)
            .unwrap()
            .set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        let (first, older) = read();
        {
            let db = DB::open_default(&path).unwrap();
            db.set_max_snapshot_age_seconds(7200).unwrap();
            db.put(b"k", b"later").unwrap();
        }
        if trimmed {
            checkpoint(&root);
        }
        let (second, current) = read();
        assert!(first < second);
        assert_ne!(older, current);
        edit(None);
        check(&dir, &root, "journal and storage history cutoffs disagree");
        edit(Some(&older));
        check(
            &dir,
            &root,
            "history settings disagree with journal receipt",
        );
        edit(Some(&current));
        let db = DB::open_default(&path).unwrap();
        let status = db.history_status().unwrap();
        assert_eq!(status.window, mako_rocksdb::HistoryWindow::KeepAll);
        assert_eq!(status.max_snapshot_age_seconds, 7200);
        assert_eq!(db.get(b"k").unwrap(), Some(b"later".to_vec()));
    }
}

#[cfg(feature = "native-fixtures")]
#[test]
fn history_cutoff_must_match_the_journal_before_writable_recovery() {
    let dir = Directory::new();
    let root = dir.0.join("db");
    {
        let db = DB::open_default(data(&root)).unwrap();
        db.set_history_window(mako_rocksdb::HistoryWindow::Seconds(0))
            .unwrap();
        db.put(b"k", b"value").unwrap();
        let start = std::time::Instant::now();
        while db.history_status().unwrap().cutoff.is_zero() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    {
        let db = layout::reopen(&data(&root), false);
        let meta = db.cf_handle("__mako_internal_v2").unwrap();
        assert!(db.get_cf(meta, [0, 16]).unwrap().is_some());
        assert!(db.get_cf(meta, [0, 10, 7]).unwrap().is_some());
        db.delete_cf(meta, [0, 10, 7]).unwrap();
    }
    check(&dir, &root, "journal and storage history cutoffs disagree");
}

#[cfg(feature = "native-fixtures")]
#[test]
fn missing_internal_family_is_permanent_damage_before_writable_recovery() {
    let dir = Directory::new();
    let root = dir.0.join("db");
    create(&root, Some(b"saved"));
    {
        let families = rocksdb::DB::list_cf(&Default::default(), data(&root)).unwrap();
        assert_eq!(families.len(), 2);
        let mut db = layout::reopen(&data(&root), false);
        db.drop_cf(families.iter().find(|n| *n != "default").unwrap())
            .unwrap();
    }
    check(&dir, &root, "missing Mako metadata family");
}

#[test]
fn journal_placement_read_error_can_be_retried() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    create(&a, Some(b"preserved"));
    let format = log(&a).join("FORMAT");
    let saved = format.with_extension("saved");
    fs::rename(&format, &saved).unwrap();
    // Force read(2) to return EISDIR without relying on the caller's privileges.
    fs::create_dir(&format).unwrap();
    refused(&dir, ErrorKind::IOError, "directory", || {
        DB::open_default(data(&a))
    });
    fs::remove_dir(&format).unwrap();
    fs::rename(saved, format).unwrap();
    let db = DB::open_default(data(&a)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"preserved");
}

// Open a stopped raw store with its equivalent runtime configuration so we can
// request a real checkpoint without a test-only public DB method.
fn config(root: &Path) -> mako_runtime::node::Config {
    serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":data(root)},
        "persistence":{"directory":root.join("data.mako/node")},
        "owner":0,"nodes":1,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap()
}

fn checkpoint(root: &Path) -> (u64, u64) {
    let node = mako_runtime::node::RunningNode::start(config(root)).unwrap();
    let cut = node.store.log.checkpoint().unwrap();
    assert!(cut.0 > 0);
    cut
}

fn only_checkpoint(journal: &Path) -> PathBuf {
    let generations = fs::read_dir(journal.join("checkpoints"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(generations.len(), 1);
    generations[0].path()
}

// The pinned RocksDB format fragments a logical batch into 32 KiB blocks.
// Choose an interior block of the large value, never an arbitrary file offset
// that might just discard a complete record or an unrelated trailing batch.
const WAL_BLOCK: usize = 32 * 1024;
const LARGE: u8 = 0x5a;

fn wal_sizes(dir: &Path) -> std::io::Result<BTreeMap<PathBuf, u64>> {
    let mut sizes = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "log") {
            let len = path.metadata()?.len();
            sizes.insert(path, len);
        }
    }
    Ok(sizes)
}

fn last_wal(path: &Path) -> PathBuf {
    wal_sizes(path)
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|(path, size)| (size > 0).then_some(path))
        .expect("nonempty native WAL")
}

fn fragment(bytes: &[u8]) -> usize {
    let offset = bytes
        .chunks_exact(WAL_BLOCK)
        .rposition(|block| block[6] == 3 && block[7..].iter().all(|&b| b == LARGE))
        .expect("MIDDLE record of the last large write");
    assert!(offset > 0);
    offset * WAL_BLOCK
}

fn cut_wal(file: &Path, size: usize) {
    let writer = fs::OpenOptions::new().write(true).open(file).unwrap();
    assert!(writer.metadata().unwrap().len() > size as u64);
    writer.set_len(size as u64).unwrap();
    writer.sync_all().unwrap();
}

// The server path still uses the original synchronous working WAL.
// Keep exercising recovery of that format through the embedded API.
fn synchronous_rows(
    cfg: mako_runtime::node::Config,
    writes: &[(&[u8], &[u8])],
) -> mako_runtime::node::RunningNode {
    use mako_runtime::{
        client::Client,
        node::RunningNode,
        wire::{Mutation, Stream, TableKey},
    };
    let node = RunningNode::start(cfg).unwrap();
    let mut client = Client::new(
        node.network.clone(),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(10),
    )
    .unwrap();
    let mut worker = node.store.database.worker().unwrap();
    for &(key, value) in writes {
        client
            .run(node.store.clone(), &mut worker, |tx| {
                tx.mutate_routed(
                    &node.schema,
                    TableKey {
                        table: 1,
                        warehouse: 0,
                    },
                    Mutation::Put,
                    key,
                    value,
                )
            })
            .unwrap();
    }
    drop(worker);
    node
}

#[test]
fn incomplete_working_wal_replays_only_with_its_own_journal() {
    let dir = Directory::new();
    let source = dir.0.join("source");
    let value = vec![LARGE; 7 * WAL_BLOCK];
    // Keep the setting across the checkpoint and reopen. A later, synced
    // history mark would also make the large write durable, so tearing its
    // WAL fragments would no longer model a power loss.
    fork_seed(&source, b"base");
    checkpoint(&source);
    drop(synchronous_rows(config(&source), &[(b"shared", &value)]));
    for delta in [0, 3, 7, WAL_BLOCK / 2, WAL_BLOCK - 1] {
        let root = dir.0.join(delta.to_string());
        copy(&source, &root);
        let wal = last_wal(&data(&root));
        cut_wal(&wal, fragment(&fs::read(&wal).unwrap()) + delta);
        if delta == 3 {
            let other = dir.0.join("other");
            create(&other, Some(b"foreign"));
            replace(&root, &other);
            check(&dir, &root, "journal database ID mismatch");
            fs::rename(log(&root), log(&other)).unwrap();
            fs::rename(root.join("original"), log(&root)).unwrap();
        }
        if delta == WAL_BLOCK / 2 {
            // Another copy recovered this same prefix and passed the cut.
            // The restored copy must install that image, then replay the suffix.
            let later = dir.0.join("later");
            copy(&root, &later);
            checkpoint(&later);
            DB::open_default(data(&later))
                .unwrap()
                .put(b"extra", b"after")
                .unwrap();
            replace(&root, &later);
        }
        for _ in 0..2 {
            let db = DB::open_default(data(&root)).unwrap();
            assert!(db.get(b"shared").unwrap().as_ref() == Some(&value));
            if delta == WAL_BLOCK / 2 {
                assert_eq!(db.get(b"extra").unwrap().unwrap(), b"after");
                assert!(data(&root)
                    .canonicalize()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("install-"));
            }
        }
    }
}

#[test]
fn incomplete_working_wal_at_checkpoint_receipt_pruning_reopens() {
    let dir = Directory::new();
    let source = dir.0.join("source");
    create(&source, Some(b"published"));
    let (index, _) = checkpoint(&source);
    let wal = last_wal(&data(&source));
    let bytes = fs::read(&wal).unwrap();
    // The live receipt boundary is the last batch after freezing the image.
    let marker = [&[0, b'F', 8][..], &index.to_be_bytes()].concat();
    let at = bytes
        .windows(marker.len())
        .rposition(|b| b == marker)
        .unwrap();
    for size in [at, at + 5, bytes.len() - 1] {
        let root = dir.0.join(size.to_string());
        copy(&source, &root);
        cut_wal(&last_wal(&data(&root)), size);
        for _ in 0..2 {
            let db = DB::open_default(data(&root)).unwrap();
            assert_eq!(db.get(b"shared").unwrap().unwrap(), b"published");
            assert_eq!(db.replica_status().unwrap().checkpoint_index, index);
        }
    }
}

#[test]
fn incomplete_journal_wal_discards_the_whole_last_batch() {
    let dir = Directory::new();
    let source = dir.0.join("source");
    create(&source, Some(b"previous"));
    let later = dir.0.join("later");
    copy(&source, &later);
    create(&later, Some(&vec![LARGE; 7 * WAL_BLOCK]));
    for delta in [0, 4, WAL_BLOCK / 2] {
        let root = dir.0.join(delta.to_string());
        copy(&source, &root);
        fs::rename(log(&root), root.join("original")).unwrap();
        copy(&log(&later), &log(&root));
        let wal = last_wal(&log(&root).join("base"));
        cut_wal(&wal, fragment(&fs::read(&wal).unwrap()) + delta);
        let db = DB::open_default(data(&root)).unwrap();
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"previous");
        db.put(b"next", b"after recovery").unwrap();
        drop(db);
        let db = DB::open_default(data(&root)).unwrap();
        assert_eq!(db.get(b"next").unwrap().unwrap(), b"after recovery");
    }
}

#[test]
fn middle_wal_damage_is_refused_before_writable_recovery() {
    for journal in [false, true] {
        let dir = Directory::new();
        let root = dir.0.join("db");
        create(&root, Some(b"earlier"));
        let prior = dir.0.join("prior");
        copy(&root, &prior);
        let value = vec![LARGE; 7 * WAL_BLOCK];
        let writes: &[(&[u8], &[u8])] = &[
            (b"before", b"saved"),
            (b"shared", &value),
            (b"after", b"intact"),
        ];
        if journal {
            let db = DB::open_default(data(&root)).unwrap();
            for &(key, value) in writes {
                db.put(key, value).unwrap();
            }
        } else {
            drop(synchronous_rows(config(&root), writes));
        }
        let folder = if journal {
            log(&root).join("base")
        } else {
            data(&root)
        };
        let wal = last_wal(&folder);
        let mut bytes = fs::read(&wal).unwrap();
        let at = fragment(&bytes);
        bytes[at + 29] ^= 1;
        fs::write(&wal, bytes).unwrap();
        // Older data cannot signal the loss of later journal commands.
        // A point-in-time recovery could silently omit the intact suffix.
        if journal {
            replace(&prior, &root);
            check(&dir, &prior, "checksum mismatch");
        } else {
            check(&dir, &root, "checksum mismatch");
        }
    }
}

#[cfg(feature = "native-fixtures")]
#[test]
fn changed_earlier_command_with_an_identical_last_entry_is_refused() {
    for trimmed in [false, true] {
        let dir = Directory::new();
        let root = dir.0.join("source");
        create(&root, Some(b"common"));
        let cut = if trimmed { checkpoint(&root).0 } else { 0 };
        {
            let db = DB::open_default(data(&root)).unwrap();
            db.put(b"shared", b"changed-earlier-payload").unwrap();
            db.put(b"shared", b"same end").unwrap();
        }
        {
            let journal = rocksdb::DB::open_default(log(&root).join("base")).unwrap();
            let hard = journal.get(b"h").unwrap().unwrap();
            let commit = u64::from_le_bytes(hard[10..].try_into().unwrap());
            let key = |i: u64| [b"e".as_slice(), &i.to_be_bytes()].concat();
            let end = journal.get(key(commit)).unwrap().unwrap();
            let find = b"changed-earlier-payload";
            let mut changed = false;
            for i in cut + 1..commit {
                let mut saved = journal.get(key(i)).unwrap().unwrap();
                if let Some(at) = saved.windows(find.len()).position(|s| s == find) {
                    assert!(at > 8);
                    saved[at] ^= 1;
                    journal.put(key(i), saved).unwrap();
                    changed = true;
                    break;
                }
            }
            assert!(changed);
            assert_eq!(journal.get(key(commit)).unwrap().unwrap(), end);
        }
        check(&dir, &root, "journal history mismatch");
    }
}

#[cfg(feature = "native-fixtures")]
#[test]
fn retained_gap_before_an_intact_head_is_refused_before_writing() {
    for trimmed in [false, true] {
        let dir = Directory::new();
        let root = dir.0.join("source");
        create(&root, Some(b"one"));
        if trimmed {
            checkpoint(&root);
            let db = DB::open_default(data(&root)).unwrap();
            db.put(b"shared", b"two").unwrap();
            db.put(b"extra", b"three").unwrap();
        }
        {
            let journal = rocksdb::DB::open_default(log(&root).join("base")).unwrap();
            let hard = journal.get(b"h").unwrap().unwrap();
            let commit = u64::from_le_bytes(hard[10..].try_into().unwrap());
            let gap = if trimmed {
                let cut = journal.get(b"s").unwrap().unwrap();
                u64::from_le_bytes(cut[..8].try_into().unwrap()) + 1
            } else {
                2
            };
            assert!(gap < commit);
            let key = |i: u64| [b"e".as_slice(), &i.to_be_bytes()].concat();
            assert!(journal.get(key(gap)).unwrap().is_some());
            journal.delete(key(gap)).unwrap();
            assert!(journal.get(key(commit)).unwrap().is_some());
        }
        check(&dir, &root, "was expected");
    }
}

#[test]
fn offline_rebuild_rejects_a_fork_before_writing_source_or_destination() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&a, b"common");
    copy(&a, &b);
    create(&a, Some(b"A"));
    create(&b, Some(b"B"));
    checkpoint(&a);
    checkpoint(&b);
    let cfg = config(&a);
    let token = mako_runtime::log::recovery_identity(&cfg).unwrap();
    replace(&a, &b);
    let error = unchanged(&dir, || {
        mako_runtime::log::rebuild(&cfg, &token, &dir.0.join("new"))
    });
    assert_eq!(
        error.code,
        mako_runtime::wire::ErrorCode::Corruption,
        "{error}"
    );
    assert!(error.message.contains("history mismatch"), "{error}");
}

#[test]
fn corrupt_checkpoint_with_a_retained_head_is_refused_before_recovery() {
    let dir = Directory::new();
    let root = dir.0.join("db");
    create(&root, Some(b"prefix"));
    checkpoint(&root);
    create(&root, Some(b"suffix"));
    let marker = only_checkpoint(&log(&root)).join("STO-CHECKPOINT");
    let original = fs::read(&marker).unwrap();
    fs::write(&marker, b"damaged").unwrap();
    check(&dir, &root, "checkpoint file STO-CHECKPOINT corrupt");
    fs::write(marker, original).unwrap();
    let db = DB::open_default(data(&root)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"suffix");
}

#[test]
fn trimmed_entry_checked_against_the_journal_checkpoint() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&a, b"first");
    copy(&a, &b);
    create(&a, Some(b"A"));
    create(&b, Some(b"B"));
    checkpoint(&a);
    checkpoint(&b);
    // Both have the same ID, last term, index and checkpoint position. A
    // receiver-side install directory is not proof of what this log contains.
    drop(DB::open_default(data(&a)).unwrap());
    replace(&a, &b);
    check(&dir, &a, "journal history mismatch");
}

#[test]
fn checkpoint_ahead_of_selected_data_checks_overlap_then_installs_and_restarts() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    create(&a, Some(b"first"));
    copy(&a, &b);
    create(&b, Some(b"checkpoint"));
    checkpoint(&b);
    DB::open_default(data(&b))
        .unwrap()
        .put(b"extra", b"suffix")
        .unwrap();
    replace(&a, &b);
    for _ in 0..2 {
        let db = DB::open_default(data(&a)).unwrap();
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"checkpoint");
        assert_eq!(db.get(b"extra").unwrap().unwrap(), b"suffix");
    }
}

#[test]
fn newer_checkpoint_must_cover_the_same_applied_history() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&a, b"common");
    copy(&a, &b);
    create(&a, Some(b"A"));
    create(&b, Some(b"B"));
    DB::open_default(data(&b))
        .unwrap()
        .put(b"extra", b"B-only")
        .unwrap();
    checkpoint(&b);
    replace(&a, &b);
    check(&dir, &a, "journal history mismatch");
}

fn group(root: &Path, create: bool) -> Result<DatabaseGroup, Error> {
    let mut options = GroupOptions::new(root);
    options.create = create;
    DatabaseGroup::open(options, [11, 22, 33].map(ApplicationOptions::new).to_vec())
}

#[cfg(feature = "native-fixtures")]
#[test]
fn routed_history_cannot_hide_a_later_setting_or_change_members() {
    let dir = Directory::new();
    for trimmed in [false, true] {
        let root = dir.0.join(format!("routed-{trimmed}"));
        let path = root.join("databases/22");
        let keys: [&[u8]; 3] = [&[0, 16], &[0, 17], &[0, 10, 7]];
        let read = || {
            let db = layout::reopen(&path, true);
            let meta = db.cf_handle("__mako_internal_v2").unwrap();
            keys.map(|k| db.get_cf(meta, k).unwrap().unwrap())
        };
        let replace = |values: &[Vec<u8>; 3]| {
            let db = layout::reopen(&path, false);
            let meta = db.cf_handle("__mako_internal_v2").unwrap();
            for (key, value) in keys.iter().zip(values) {
                db.put_cf(meta, key, value).unwrap();
            }
        };
        group(&root, true)
            .unwrap()
            .database(22)
            .unwrap()
            .set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        let older = read();
        {
            let g = group(&root, false).unwrap();
            g.database(11).unwrap().put(b"key", b"sibling").unwrap();
            g.database(22)
                .unwrap()
                .set_max_snapshot_age_seconds(1800)
                .unwrap();
            g.database(22).unwrap().put(b"key", b"later").unwrap();
            if trimmed {
                g.checkpoint().unwrap();
            }
        }
        let current = read();
        assert_eq!(&older[0][..16], &current[0][..16]);
        assert_ne!(older[1], current[1]);
        // All three older records still agree with each other, but this
        // prefix contained a later history command for the same database.
        replace(&older);
        refused(&dir, ErrorKind::Corruption, "history", || {
            group(&root, false)
        });
        let mut wrong = current.clone();
        assert_eq!(&wrong[2][8..16], &22u64.to_be_bytes());
        wrong[2][8..16].copy_from_slice(&11u64.to_be_bytes());
        replace(&wrong);
        refused(&dir, ErrorKind::Corruption, "history", || {
            group(&root, false)
        });
        replace(&current);
        let g = group(&root, false).unwrap();
        assert_eq!(
            g.database(22)
                .unwrap()
                .history_status()
                .unwrap()
                .max_snapshot_age_seconds,
            1800
        );
        assert_eq!(
            g.database(11).unwrap().get(b"key").unwrap().unwrap(),
            b"sibling"
        );
    }
}

#[test]
fn group_and_offline_inspection_preserve_lock_and_selector_errors() {
    use mako_runtime::{log::recovery_identity, wire::ErrorCode};
    let dir = Directory::new();
    let root = dir.0.join("group");
    drop(group(&root, true).unwrap());
    let member = root.join("databases/33.mako");
    let lease = open_lock(member.join("LOCK"));
    lease.try_lock().unwrap();
    let busy = unchanged(&dir, || group(&root, false));
    assert_eq!(busy.kind(), ErrorKind::Busy, "{busy}");
    drop(lease);
    let current = member.join("CURRENT");
    let saved = fs::read(&current).unwrap();
    fs::write(&current, [0xff]).unwrap();
    let bad = unchanged(&dir, || group(&root, false));
    assert_eq!(bad.kind(), ErrorKind::Corruption, "{bad}");
    fs::write(&current, saved).unwrap();
    drop(group(&root, false).unwrap());

    let source = dir.0.join("source");
    create(&source, Some(b"saved"));
    checkpoint(&source);
    let cfg = config(&source);
    let lease = open_lock(source.join("data.mako/LOCK"));
    lease.try_lock().unwrap();
    let busy = unchanged(&dir, || recovery_identity(&cfg));
    assert_eq!(busy.code, ErrorCode::Busy, "{busy}");
    drop(lease);
    let current = source.join("data.mako/CURRENT");
    let saved = fs::read(&current).unwrap();
    fs::write(&current, [0xff]).unwrap();
    let bad = unchanged(&dir, || recovery_identity(&cfg));
    assert_eq!(bad.code, ErrorCode::Corruption, "{bad}");
    fs::write(&current, saved).unwrap();
    recovery_identity(&cfg).unwrap();
}

#[test]
fn group_identity_refusals_leave_the_whole_directory_unchanged() {
    let dir = Directory::new();
    let root = dir.0.join("group");
    let sockets = [(); 2].map(|_| mako_test_ports::listener());
    let peer = ReplicaPeer {
        id: 1,
        raft_address: sockets[0].local_addr().unwrap().to_string(),
        transaction_address: sockets[1].local_addr().unwrap().to_string(),
    };
    drop(sockets);
    let open = |create, group_id| {
        let mut options = GroupOptions::new(&root);
        options.create = create;
        options.replication = Some(ReplicationOptions {
            group_id,
            replica_id: 1,
            peers: vec![peer.clone()],
            initial_voters: vec![1],
        });
        DatabaseGroup::open(options, vec![ApplicationOptions::new(7)])
    };
    let assigned = {
        let group = open(true, 123).unwrap();
        let db = group.database(7).unwrap();
        db.wait_ready(Duration::from_secs(30)).unwrap();
        db.put(b"saved", b"before").unwrap();
        group.checkpoint().unwrap();
        db.replica_status().unwrap().group_id.unwrap()
    };
    let manifest = root.join("GROUP");
    let bytes = fs::read(&manifest).unwrap();
    assert_eq!(&bytes[..8], &assigned.to_be_bytes());
    assert_ne!(assigned, 123);
    let wrong = if assigned == 124 { 125 } else { 124 };
    refused(&dir, ErrorKind::Corruption, "authority mismatch", || {
        open(false, wrong)
    });
    let mut changed = bytes.clone();
    changed[..8].copy_from_slice(&wrong.to_be_bytes());
    fs::write(&manifest, &changed).unwrap();
    refused(&dir, ErrorKind::Corruption, "catalog", || open(false, 123));
    fs::write(&manifest, &bytes[..7]).unwrap();
    refused(&dir, ErrorKind::Corruption, "manifest length", || {
        open(false, assigned)
    });
    fs::write(&manifest, bytes).unwrap();
    let group = open(false, assigned).unwrap();
    let db = group.database(7).unwrap();
    db.wait_ready(Duration::from_secs(30)).unwrap();
    assert_eq!(db.get(b"saved").unwrap().unwrap(), b"before");
}

#[test]
fn repeated_identical_settings_do_not_hide_a_fork_in_a_single_or_shared_log() {
    for shared in [false, true] {
        for trim in [false, true] {
            let dir = Directory::new();
            let a = dir.0.join("source");
            let b = dir.0.join("fork");
            let open = |path: &Path, create| {
                if shared {
                    group(path, create)?.database(11)
                } else {
                    DB::open_default(data(path))
                }
            };
            drop(open(&a, true).unwrap());
            copy(&a, &b);
            let settings = |path: &Path, first| {
                let db = open(path, false).unwrap();
                let start = db.replica_status().unwrap().applied_index;
                db.set_checkpoint_bytes(first).unwrap();
                let same = if trim { 1 } else { 16 << 20 };
                db.set_checkpoint_bytes(same).unwrap();
                db.set_checkpoint_bytes(same).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(30);
                loop {
                    let s = db.replica_status().unwrap();
                    assert!(s.healthy && s.checkpoint_error.is_none(), "{s:?}");
                    assert_eq!(s.applied_index, start + 3);
                    assert_eq!(s.checkpoint_bytes, same);
                    if !trim || s.checkpoint_index == s.applied_index && !s.checkpointing {
                        return (s.group_id, s.term, s.applied_index, s.checkpoint_index);
                    }
                    assert!(std::time::Instant::now() < deadline, "{s:?}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            assert_eq!(settings(&a, 4 << 20), settings(&b, 8 << 20));
            if shared {
                fs::rename(a.join("log"), a.join("saved")).unwrap();
                fs::rename(b.join("log"), a.join("log")).unwrap();
            } else {
                replace(&a, &b);
            }
            refused(&dir, ErrorKind::Corruption, "history mismatch", || {
                open(&a, false)
            });
        }
    }
}

#[test]
fn group_checks_all_databases_before_replay_or_checkpoint_publication() {
    let dir = Directory::new();
    for trim in [false, true] {
        let a = dir.0.join(format!("a{trim}"));
        let b = dir.0.join(format!("b{trim}"));
        drop(group(&a, true).unwrap());
        copy(&a, &b);
        {
            let group = group(&a, false).unwrap();
            group.database(22).unwrap().put(b"key", b"A").unwrap();
        }
        {
            let group = group(&b, false).unwrap();
            group
                .database(11)
                .unwrap()
                .put(b"extra", b"B-only")
                .unwrap();
            group.database(22).unwrap().put(b"key", b"B").unwrap();
            if trim {
                group.checkpoint().unwrap();
            }
        }
        fs::rename(a.join("log"), a.join("saved")).unwrap();
        fs::rename(b.join("log"), a.join("log")).unwrap();
        refused(&dir, ErrorKind::Corruption, "history mismatch", || {
            group(&a, false)
        });
    }
}

fn single_voter() -> Options {
    let raft = mako_test_ports::listener();
    let tx = mako_test_ports::listener();
    let mut options = Options::default();
    options.create_if_missing(true);
    options
        .set_replication(ReplicationOptions {
            group_id: 912,
            replica_id: 1,
            initial_voters: vec![1],
            peers: vec![ReplicaPeer {
                id: 1,
                raft_address: raft.local_addr().unwrap().to_string(),
                transaction_address: tx.local_addr().unwrap().to_string(),
            }],
        })
        .unwrap();
    drop((raft, tx));
    options
}

#[test]
fn independent_raft_replicas_with_identical_bootstrap_cannot_swap_journals() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    let options = single_voter();
    for root in [&a, &b] {
        let db = DB::open(&options, data(root)).unwrap();
        db.wait_ready(Duration::from_secs(30)).unwrap();
        db.put(b"shared", b"identical").unwrap();
    }
    replace(&a, &b);
    refused(
        &dir,
        ErrorKind::Corruption,
        "journal database ID mismatch",
        || DB::open(&options, data(&a)),
    );
    fs::rename(log(&a), log(&b)).unwrap();
    fs::rename(a.join("original"), log(&a)).unwrap();
    let db = DB::open(&options, data(&a)).unwrap();
    db.wait_ready(Duration::from_secs(30)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"identical");
}

#[cfg(feature = "native-fixtures")]
#[test]
fn installed_learner_checks_its_own_id_and_the_founders_origin_before_replay() {
    let dir = Directory::new();
    let source = dir.0.join("source");
    let replica = dir.0.join("learner");
    let wait = Duration::from_secs(45);
    {
        let raw = layout::create(&source, &["default", "other"]);
        layout::seed(&raw, "other", b"adopted", b"original");
    }
    let mut options = Options::default();
    options.create_if_missing(true);
    {
        let founder = DB::open_cf(&options, &source, ["other"]).unwrap();
        let s = founder.check_authority(wait).unwrap();
        let addresses = [(); 2].map(|_| mako_test_ports::listener());
        let added = founder
            .change_membership(
                s.term,
                s.membership_index,
                mako_rocksdb::MembershipChange::AddPeer(ReplicaPeer {
                    id: 2,
                    raft_address: addresses[0].local_addr().unwrap().to_string(),
                    transaction_address: addresses[1].local_addr().unwrap().to_string(),
                }),
                wait,
            )
            .unwrap();
        drop(addresses);
        options
            .set_replication(added.learner_options(2).unwrap())
            .unwrap();
        let learner = DB::open_cf(&options, &replica, ["other"]).unwrap();
        let start = std::time::Instant::now();
        loop {
            let s = learner.replica_status().unwrap();
            if s.checkpoint_index >= added.membership_index && !s.awaiting_snapshot {
                assert!(s.applied_index >= added.membership_index);
                break;
            }
            assert!(start.elapsed() < wait, "{s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    options.create_if_missing(false);
    let read = |path: &Path, key| {
        let db = layout::reopen(path, true);
        db.get_cf(db.cf_handle("__mako_internal_v2").unwrap(), key)
            .unwrap()
            .unwrap()
    };
    let write = |key: [u8; 2], value: &[u8]| {
        let db = layout::reopen(&replica, false);
        db.put_cf(db.cf_handle("__mako_internal_v2").unwrap(), key, value)
            .unwrap();
    };
    let open = || DB::open_cf(&options, &replica, ["other"]);
    let id = [0, b'J'];
    let origin = [0, 14];
    let own = read(&replica, id);
    let foreign = read(&source, id);
    assert_ne!(own, foreign);
    let baseline = read(&source, origin);
    assert_ne!(baseline, [0; 32]);
    assert_eq!(read(&replica, origin), baseline);
    write(id, &foreign);
    refused(
        &dir,
        ErrorKind::Corruption,
        "journal database ID mismatch",
        open,
    );
    write(id, &own);
    write(origin, &[0; 32]);
    refused(&dir, ErrorKind::Corruption, "wrong journal origin", open);
    write(origin, &baseline);
    assert!(!open().unwrap().replica_status().unwrap().awaiting_snapshot);
}

#[cfg(feature = "native-fixtures")]
#[test]
fn identical_raft_elections_cannot_mask_the_last_application_command() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    // The two branches must have the same number of commands and end
    // with the divergent puts, regardless of how long an election takes.
    let mut options = single_voter();
    options.set_history_window(mako_rocksdb::HistoryWindow::KeepAll);
    let start = |root: &Path| {
        let db = DB::open(&options, data(root)).unwrap();
        db.wait_ready(Duration::from_secs(30)).unwrap();
        db
    };
    {
        let db = start(&a);
        db.put(b"shared", b"common").unwrap();
        // Start the election driver before forking. A founding voter now
        // stays on the direct path until its first membership change.
        let (raft, transaction) = (mako_test_ports::listener(), mako_test_ports::listener());
        let learner = ReplicaPeer {
            id: 2,
            raft_address: raft.local_addr().unwrap().to_string(),
            transaction_address: transaction.local_addr().unwrap().to_string(),
        };
        let s = db.replica_status().unwrap();
        let timeout = Duration::from_secs(10);
        let added = db.change_membership(
            s.term, s.membership_index, mako_rocksdb::MembershipChange::AddPeer(learner), timeout,
        ).unwrap();
        let removed = db.change_membership(
            added.term, added.membership_index, mako_rocksdb::MembershipChange::Remove(2), timeout,
        ).unwrap();
        assert_eq!(removed.voters, [1]);
        assert_eq!(removed.removed, [2]);
    }
    copy(&a, &b);
    start(&a).put(b"shared", b"A").unwrap();
    start(&b).put(b"shared", b"B").unwrap();
    let election = |root: &Path| {
        let status = start(root).replica_status().unwrap();
        let index = status.applied_index;
        assert_eq!(index, status.committed_index);
        let journal = rocksdb::DB::open_for_read_only(
            &rocksdb::Options::default(),
            log(root).join("base"),
            false,
        )
        .unwrap();
        let key = [b"e".as_slice(), &index.to_be_bytes()].concat();
        let entry = journal.get(key).unwrap().unwrap();
        assert_eq!(&entry[8..], &[0], "expected an election no-op");
        (index, entry)
    };
    assert_eq!(election(&a), election(&b));
    replace(&a, &b);
    refused(
        &dir,
        ErrorKind::Corruption,
        "journal history mismatch",
        || DB::open(&options, data(&a)),
    );
}

#[cfg(feature = "native-fixtures")]
#[test]
fn an_uncommitted_raft_tail_cannot_cover_applied_data() {
    let dir = Directory::new();
    let root = dir.0.join("voter");
    let mut options = single_voter();
    options.set_history_window(mako_rocksdb::HistoryWindow::KeepAll);
    let db = DB::open(&options, data(&root)).unwrap();
    db.wait_ready(Duration::from_secs(30)).unwrap();
    db.put(b"shared", b"committed").unwrap();
    // The final DB handle commits a session close on this same log.
    let applied = db.replica_status().unwrap().applied_index + 1;
    drop(db);
    {
        // Model an older hard state with the same final entry still on disk.
        // The store encodes term (u64), vote (u16), commit (u64).
        let journal = rocksdb::DB::open_default(log(&root).join("base")).unwrap();
        let mut hard = journal.get(b"h").unwrap().unwrap();
        assert_eq!(&hard[10..], &applied.to_le_bytes());
        assert!(applied > 1);
        let entry = [b"e".as_slice(), &applied.to_be_bytes()].concat();
        assert!(journal.get(entry).unwrap().is_some());
        hard[10..].copy_from_slice(&(applied - 1).to_le_bytes());
        journal.put(b"h", hard).unwrap();
    }
    refused(&dir, ErrorKind::Corruption, "journal behind", || {
        DB::open(&options, data(&root))
    });
}

#[test]
fn idle_member_at_zero_still_has_an_owner() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    for path in [&a, &b] {
        drop(group(path, true).unwrap());
    }
    // Keep both groups' existing GROUP and native journal IDENTITY pins.
    let member = "databases/33.mako";
    fs::rename(a.join(member), a.join("saved")).unwrap();
    fs::rename(b.join(member), a.join(member)).unwrap();
    refused(
        &dir,
        ErrorKind::Corruption,
        "journal database ID mismatch",
        || group(&a, false),
    );
}

#[cfg(feature = "native-fixtures")]
#[test]
fn missing_identity_and_inconsistent_receipt_are_never_repaired_on_open() {
    check_required_evidence(false);
    check_required_evidence(true);
}

#[cfg(feature = "native-fixtures")]
fn check_required_evidence(pending: bool) {
    let dir = Directory::new();
    let root = dir.0.join("source");
    if pending {
        // The applied founding no-op needs exactly the same authentication
        // as a later entry, even while the creation marker still exists.
        bootstrap::stop(&root, "before-remove");
    } else {
        create(&root, Some(b"preserved"));
    }
    let no_log_id = dir.0.join("no-log-id");
    copy(&root, &no_log_id);
    {
        let journal = rocksdb::DB::open_default(log(&no_log_id).join("base")).unwrap();
        assert_eq!(journal.get(b"d").unwrap().unwrap().len(), 32);
        journal.delete(b"d").unwrap();
    }
    check(&dir, &no_log_id, "missing journal database ID");
    let no_id = dir.0.join("no-id");
    copy(&root, &no_id);
    for path in [&no_id, &root] {
        let families = rocksdb::DB::list_cf(&Default::default(), data(path)).unwrap();
        let db = layout::reopen(&data(path), false);
        let name = families.iter().find(|n| *n != "default").unwrap();
        let meta = db.cf_handle(name).unwrap();
        if path == &no_id {
            assert_eq!(db.get_cf(meta, [0, b'J']).unwrap().unwrap().len(), 32);
            db.delete_cf(meta, [0, b'J']).unwrap();
        } else {
            let (key, mut value) = db
                .iterator_cf(meta, rocksdb::IteratorMode::End)
                .map(Result::unwrap)
                .find(|(k, _)| k.starts_with(&[0, 8]))
                .unwrap();
            assert_eq!(value.len(), 40);
            value[39] ^= 1;
            db.put_cf(meta, key, value).unwrap();
        }
    }
    check(&dir, &no_id, "missing or invalid database ID");
    check(&dir, &root, "inconsistent applied journal fingerprints");
}

#[test]
fn linked_base_cannot_split_authority_from_its_journal() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    create(&a, Some(b"A"));
    create(&b, Some(b"B"));
    let base = log(&a).join("base");
    fs::rename(&base, a.join("saved")).unwrap();
    symlink(log(&b).join("base"), base).unwrap();
    check(&dir, &a, "invalid journal base");
}

#[test]
fn pending_install_must_match_the_selected_journal_image() {
    let dir = Directory::new();
    let old = dir.0.join("old");
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&old, b"common");
    let branch = |root: &Path, value: &[u8]| {
        copy(&old, root);
        create(root, Some(value));
        checkpoint(root)
    };
    let (index, term) = branch(&a, b"A");
    assert_eq!(branch(&b, b"B"), (index, term));
    // Both snapshot positions cover the selected data. Simulate a completed
    // staging copy of A with B's snapshot authority durable before selection.
    let name = format!("install-{index}-{term}");
    assert!(!a.join("data.mako").join(&name).exists());
    copy(
        &only_checkpoint(&log(&a)),
        &old.join("data.mako").join(&name),
    );
    replace(&old, &b);
    check(&dir, &old, "staged checkpoint history mismatch");

    let unused = a.join("data.mako").join(name);
    copy(&only_checkpoint(&log(&a)), &unused);
    fs::remove_file(unused.join("CURRENT")).unwrap();
    let db = DB::open_default(data(&a)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"A");
    assert!(!unused.join("CURRENT").exists());
}

#[test]
fn group_only_uses_an_installation_that_can_advance_its_member() {
    let dir = Directory::new();
    let old = dir.0.join("old");
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    drop(group(&old, true).unwrap());
    let branch = |root: &Path, value: &[u8]| {
        copy(&old, root);
        let group = group(root, false).unwrap();
        group.database(11).unwrap().put(b"key", value).unwrap();
        group.checkpoint().unwrap()
    };
    // The first member owns the initial control and all application entries.
    let (index, term) = branch(&a, b"A");
    assert_eq!(branch(&b, b"B"), (index, term));
    let name = format!("install-{index}-{term}");
    let image = only_checkpoint(&a.join("log"));
    let first = image.join("db-000000000000000b");
    // Give the lagging receiver a complete copy before A retires this image.
    let pending = old.join("databases/11.mako").join(&name);
    copy(&first, &pending);
    let active = a.join("databases/11.mako").join(&name);
    let idle = a.join("databases/22.mako/install-0-0");
    assert!(!active.exists() && !idle.exists());
    // Older binaries could leave a partial copy under a reusable name.
    copy(&first, &active);
    fs::remove_file(active.join("STO-CHECKPOINT")).unwrap();
    copy(&image.join("db-0000000000000016"), &idle);
    fs::remove_file(idle.join("CURRENT")).unwrap();
    for value in [b"A".as_slice(), b"suffix"] {
        let group = group(&a, false).unwrap();
        let db = group.database(11).unwrap();
        assert_eq!(db.get(b"key").unwrap().unwrap(), value);
        assert_eq!(group.database(22).unwrap().get(b"key").unwrap(), None);
        assert!(!active.join("STO-CHECKPOINT").exists());
        assert!(!idle.join("CURRENT").exists());
        if value == b"A" {
            db.put(b"key", b"suffix").unwrap();
        } else {
            group.checkpoint().unwrap();
            assert!(!active.exists() && !idle.exists());
        }
    }

    // The old receiver still needs this cut. Refuse a complete but divergent
    // installation without even sweeping an interrupted deletion on a sibling.
    let discard = old.join("databases/22.mako/.mako-reclaim");
    fs::create_dir(&discard).unwrap();
    fs::write(discard.join("leftover"), b"partial").unwrap();
    fs::rename(old.join("log"), old.join("saved")).unwrap();
    fs::rename(b.join("log"), old.join("log")).unwrap();
    refused(
        &dir,
        ErrorKind::Corruption,
        "staged checkpoint history mismatch",
        || group(&old, false),
    );
    fs::rename(&pending, dir.0.join("divergent")).unwrap();
    copy(
        &only_checkpoint(&old.join("log")).join("db-000000000000000b"),
        &pending,
    );
    let recovered = group(&old, false).unwrap();
    assert_eq!(
        recovered
            .database(11)
            .unwrap()
            .get(b"key")
            .unwrap()
            .unwrap(),
        b"B"
    );
    assert!(!discard.exists());
    assert_eq!(
        fs::read_to_string(old.join("databases/11.mako/CURRENT")).unwrap(),
        name
    );
}

/// Start identical stopped copies with one voter. Change only the learner,
/// then compare the application against the other copy's ordered history.
#[cfg(feature = "native-fixtures")]
fn membership_fork(grouped: bool) {
    use mako_runtime::{
        node::{
            group::{Member, RunningGroup, StoragePlacement},
            EngineConfig, Handle, ReplicaConfig, RunningNode,
        },
        replication::ReplicaChange,
        wire::ErrorCode,
    };
    let dir = Directory::new();
    let ports = mako_test_ports::addresses(6);
    let base = |root: &Path| {
        if grouped {
            root.to_owned()
        } else {
            root.join("data.mako/node")
        }
    };
    let open = |root: &Path, create, change: Option<(u16, bool)>| {
        let mut cfg = config(root);
        cfg.persistence = None;
        cfg.listen = ports[1].clone();
        cfg.replication = Some(ReplicaConfig {
            promotion: Default::default(),
            group: 913,
            id: 1,
            address: None,
            listen: ports[0].clone(),
            peers: vec![mako_runtime::node::ReplicaPeer {
                id: 1,
                address: ports[0].clone(),
                endpoint: ports[1].clone(),
            }],
            directory: base(root),
            create,
            sync_writes: true,
        });
        let run = |handle: Handle| {
            let until = std::time::Instant::now() + Duration::from_secs(30);
            let status = loop {
                let s = handle.raft_status().unwrap();
                if s.is_leader && s.applied == s.committed && s.applied.term == s.term {
                    break s;
                }
                assert!(std::time::Instant::now() < until, "{s:?}");
                std::thread::sleep(Duration::from_millis(10));
            };
            if let Some((id, trim)) = change {
                handle
                    .change_embedded_membership(
                        status.term,
                        status.membership.index,
                        ReplicaChange::AddLearner {
                            id,
                            raft: ports[2 * id as usize - 2].clone(),
                            endpoint: ports[2 * id as usize - 1].clone(),
                        },
                        Duration::from_secs(10),
                    )
                    .unwrap();
                let s = handle.raft_status().unwrap();
                assert_eq!(s.membership.learners[0].id, id);
                assert_eq!(s.membership.index, s.applied.index);
                assert_eq!(s.applied, s.committed);
                if trim {
                    assert_eq!(
                        handle.store.log.checkpoint().unwrap(),
                        (s.applied.index, s.term)
                    );
                }
                return (s.applied.index, s.term, id);
            }
            (
                status.applied.index,
                status.term,
                status.membership.learners.first().map_or(0, |p| p.id),
            )
        };
        if grouped {
            let members = [7, 9]
                .into_iter()
                .map(|id| {
                    let mut config = cfg.clone();
                    config.engine = EngineConfig::RocksDb {
                        history: Default::default(),
                        directory: root.join("databases").join(id.to_string()),
                        masstree: false,
                    };
                    Member {
                        id,
                        config,
                        placement: StoragePlacement::Local,
                    }
                })
                .collect();
            let group = RunningGroup::start(members, StoragePlacement::Local)?;
            Ok(run(group.handle(9)?))
        } else {
            let node = RunningNode::start(cfg)?;
            Ok(run(Handle::from(&node)))
        }
    };
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    let c = dir.0.join("c");
    assert_eq!(open(&a, true, None).unwrap().2, 0);
    copy(&a, &b);
    copy(&a, &c);
    let (index, term, _) = open(&a, false, Some((2, false))).unwrap();
    let journal = |root: &Path| base(root).join("log");
    for (other, trim) in [(&b, false), (&c, true)] {
        assert_eq!(
            open(other, false, Some((3, trim))).unwrap(),
            (index, term, 3)
        );
        let key = [b"e".as_slice(), &index.to_be_bytes()].concat();
        let entry = |root: &Path| {
            rocksdb::DB::open_for_read_only(
                &rocksdb::Options::default(),
                journal(root).join("base"),
                false,
            )
            .unwrap()
            .get(&key)
            .unwrap()
        };
        if trim {
            assert_eq!(entry(other), None);
        } else {
            let first = entry(&a).unwrap();
            let second = entry(other).unwrap();
            assert_eq!(&first[..9], &second[..9]);
            assert_eq!(first[8], 2);
            assert_ne!(first, second);
        }
        fs::rename(journal(&a), a.join("saved")).unwrap();
        fs::rename(journal(other), journal(&a)).unwrap();
        let error: mako_runtime::wire::Error = unchanged(&dir, || open(&a, false, None));
        assert_eq!(error.code, ErrorCode::Corruption, "{error}");
        assert!(error.message.contains("history mismatch"), "{error}");
        fs::rename(journal(&a), journal(other)).unwrap();
        fs::rename(a.join("saved"), journal(&a)).unwrap();
        assert_eq!(open(other, false, None).unwrap().2, 3);
    }
    assert_eq!(open(&a, false, None).unwrap().2, 2);
}

#[cfg(feature = "native-fixtures")]
#[test]
fn membership_changes_are_receipted_before_and_after_trimming() {
    membership_fork(false);
}

#[cfg(feature = "native-fixtures")]
#[test]
fn group_receipts_include_membership_before_and_after_trimming() {
    membership_fork(true);
}

#[cfg(target_os = "linux")]
#[path = "journal/allocation.rs"]
mod allocation;

#[cfg(feature = "native-fixtures")]
#[path = "journal/bootstrap.rs"]
mod bootstrap;

#[cfg(feature = "native-fixtures")]
#[path = "journal/checkpoints.rs"]
mod checkpoints;

#[cfg(feature = "native-fixtures")]
#[path = "journal/retained.rs"]
mod retained;

#[test]
fn direct_log_crashes_between_persist_apply_cache_and_eviction() {
    const CHILD: &str = "MAKO_DIRECT_CACHE_CRASH_ROOT";
    const SAVED: u64 = 333 << 20;
    if let Some(root) = std::env::var_os(CHILD) {
        mako_rocksdb::set_log_cache_limits(1024, 1).unwrap();
        let db = DB::open_default(data(Path::new(&root))).unwrap();
        db.set_checkpoint_bytes(SAVED).unwrap();
        // With the first command still cached this must evict it before
        // saving the next one. No intervening application write is needed.
        db.set_checkpoint_bytes(SAVED + 1).unwrap();
        panic!("missed direct log crash point");
    }
    for point in ["direct.persisted", "direct.applied", "direct.cached", "direct.evicted"] {
        let dir = Directory::new();
        let root = dir.0.join("source");
        let before = {
            let db = DB::open_default(data(&root)).unwrap();
            db.put(b"earlier", vec![42; 128 * 1024]).unwrap();
            db.replica_status().unwrap().committed_index
        };
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "direct_log_crashes_between_persist_apply_cache_and_eviction", "--nocapture"])
            .env(CHILD, &root)
            .env("RAFT_HOST_CRASH_POINT", point)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.signal(), Some(libc::SIGABRT), "{point}: {stderr}");
        assert!(stderr.contains(&format!("crash point {point}")), "{stderr}");
        for _ in 0..2 {
            let db = DB::open_default(data(&root)).unwrap();
            let s = db.replica_status().unwrap();
            assert!(s.committed_index > before, "{point}: {s:?}");
            assert_eq!(s.applied_index, s.committed_index);
            assert_eq!(s.checkpoint_bytes, SAVED);
            assert_eq!(db.get(b"earlier").unwrap().unwrap(), vec![42; 128 * 1024]);
        }
    }
}

#[test]
fn direct_open_streams_a_long_suffix_to_an_older_working_generation() {
    const CHILD: &str = "MAKO_TINY_DIRECT_LOG_CACHE";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "direct_open_streams_a_long_suffix_to_an_older_working_generation", "--nocapture"])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = Directory::new();
    let live = dir.0.join("live");
    let backup = dir.0.join("backup");
    mako_rocksdb::set_log_cache_limits(4096, 2).unwrap();
    create(&live, Some(b"old"));
    copy(&live, &backup);
    let head = {
        let db = DB::open_default(data(&live)).unwrap();
        db.set_max_snapshot_age_seconds(900).unwrap();
        for n in 0..24u8 {
            db.put([n], vec![n; 32 * 1024]).unwrap();
        }
        for limit in [401, 402, 403] {
            db.set_checkpoint_bytes(limit << 20).unwrap();
        }
        let s = db.replica_status().unwrap();
        assert_eq!(s.checkpoint_index, 0);
        assert!(s.retained_log_bytes > 180 * 4096);
        s.applied_index
    };
    replace(&backup, &live);
    for _ in 0..2 {
        let db = DB::open_default(data(&backup)).unwrap();
        let s = db.replica_status().unwrap();
        assert!(s.applied_index >= head);
        assert_eq!(s.applied_index, s.committed_index);
        assert_eq!(s.checkpoint_bytes, 403 << 20);
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"old");
        for n in 0..24u8 {
            assert_eq!(db.get([n]).unwrap().unwrap(), vec![n; 32 * 1024]);
        }
    }
}

#[path = "journal/power.rs"]
mod power;
