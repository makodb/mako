//! Mako book, "Rust RocksDB compatibility" and "Native RocksDB directories and adoption".
#![cfg(feature = "rocksdb-engine")]

#[path = "support/live.rs"]
mod live;
mod model;

use mako_rocksdb::{
    ErrorKind, HistoryWindow, IteratorMode, Options, ReplicaPeer, ReplicationOptions, WriteBatch,
    DB,
};
use model::{Rng, Rows};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    os::unix::{fs::MetadataExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::Command,
    sync::Barrier,
    thread,
    time::{Duration, Instant, SystemTime},
};

const TABLES: [&str; 2] = ["debits", "credits"];

fn contents(db: &DB, name: &str) -> Rows {
    model::scan(
        db.snapshot()
            .iterator_cf(db.cf_handle(name).unwrap(), IteratorMode::Start),
    )
}

#[derive(PartialEq)]
enum Entry {
    Directory,
    Link(u64, PathBuf),
    File(u64, u32, SystemTime, Vec<u8>),
}

// Include hidden files, working generations, journal and checkpoints. Do not
// follow the public symlink. Reading files can itself change access times.
fn tree(root: &Path) -> io::Result<BTreeMap<PathBuf, Entry>> {
    let mut result = BTreeMap::new();
    let mut todo = vec![root.to_owned()];
    while let Some(dir) = todo.pop() {
        for item in fs::read_dir(dir)? {
            let path = item?.path();
            let meta = path.symlink_metadata()?;
            let entry = if meta.is_symlink() {
                Entry::Link(meta.ino(), fs::read_link(&path)?)
            } else if meta.is_dir() {
                todo.push(path.clone());
                Entry::Directory
            } else {
                Entry::File(meta.ino(), meta.mode(), meta.modified()?, fs::read(&path)?)
            };
            result.insert(path.strip_prefix(root).unwrap().to_owned(), entry);
        }
    }
    Ok(result)
}

fn refused(
    root: &Path,
    live: Option<&DB>,
    case: &str,
    open: impl FnOnce() -> mako_rocksdb::Result<DB>,
    differences: &mut Vec<String>,
) {
    let before = match live {
        Some(db) => live::baseline(&[db], || tree(root)),
        None => tree(root).unwrap(),
    };
    match open() {
        Ok(_) => panic!("unexpectedly opened {case}"),
        Err(e) => eprintln!("{case}: {e:?}"),
    }
    let after = tree(root).unwrap();
    let changed: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    // Finish the corrected opens even if one refusal changed a file.
    if !changed.is_empty() {
        differences.push(format!("{case} changed {changed:?}"));
    }
}

fn options(create: bool) -> Options {
    let mut opts = Options::default();
    opts.create_if_missing(create);
    opts.set_history_window(HistoryWindow::KeepAll);
    opts
}

// A winner must keep its handle until both opens finish. Its legitimate
// recovery writes are separate from the quiescent file comparisons above.
fn race(path: &Path, rows: &Rows) {
    let start = Barrier::new(2);
    let open = || {
        start.wait();
        DB::open_cf(&options(false), path, TABLES)
    };
    let (left, right) = thread::scope(|scope| {
        let other = scope.spawn(open);
        (open(), other.join().unwrap())
    });
    let (winner, error) = match (left, right) {
        (Ok(db), Err(error)) | (Err(error), Ok(db)) => (db, error),
        (Ok(_), Ok(_)) => panic!("both openers acquired the same database"),
        (Err(a), Err(b)) => panic!("neither opener succeeded: {a}, {b}"),
    };
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(&contents(&winner, "debits"), rows, "simultaneous open");
}

fn starts(root: &Path, rng: &mut Rng, differences: &mut Vec<String>) {
    let original = root.join("original");
    fs::create_dir(&original).unwrap();
    let path = original.join("data");
    refused(
        root,
        None,
        "missing without create",
        || DB::open_cf(&options(false), &path, TABLES),
        differences,
    );
    let db = DB::open_cf(&options(true), &path, TABLES).unwrap();
    let mut rows = Rows::new();
    let mut batch = WriteBatch::default();
    for i in 0..6u8 {
        let value = rng.next().to_be_bytes();
        batch.put_cf(db.cf_handle("debits").unwrap(), [i], value);
        rows.insert(vec![i], value.to_vec());
    }
    batch.put_cf(db.cf_handle("credits").unwrap(), b"x", b"credit");
    db.write(batch).unwrap();
    let group = db.replica_status().unwrap().group_id.unwrap();
    refused(
        root,
        Some(&db),
        "second live handle",
        || DB::open_cf(&options(false), &path, TABLES),
        differences,
    );
    assert_eq!(
        contents(&db, "debits"),
        rows,
        "live database after duplicate open"
    );
    drop(db);
    race(&path, &rows);

    let verify = |path: &Path| {
        let mut opts = options(false);
        opts.set_max_transactions(6);
        opts.set_max_snapshot_age_seconds(42);
        let db = DB::open_cf(&opts, path, ["credits", "debits"]).unwrap();
        assert_eq!(db.replica_status().unwrap().group_id, Some(group));
        assert_eq!(db.history_status().unwrap().max_snapshot_age_seconds, 42);
        assert_eq!(contents(&db, "debits"), rows);
        assert_eq!(
            contents(&db, "credits"),
            Rows::from([(b"x".to_vec(), b"credit".to_vec())])
        );
        assert!(contents(&db, "default").is_empty());
    };
    verify(&path);

    // Move the entire stopped database, including the relative link and journal.
    let moved = root.join("restored");
    fs::rename(original, &moved).unwrap();
    let path = moved.join("data");
    verify(&path);
    let mut exists = options(true);
    exists.set_error_if_exists(true);
    let mut other = options(false);
    other
        .set_replication(ReplicationOptions {
            group_id: group,
            replica_id: 2,
            initial_voters: vec![2],
            peers: vec![ReplicaPeer {
                id: 2,
                raft_address: mako_test_ports::address(),
                transaction_address: mako_test_ports::address(),
            }],
        })
        .unwrap();
    for (case, opts, names) in [
        ("error_if_exists", exists, TABLES.to_vec()),
        ("missing family", options(true), vec!["debits"]),
        (
            "extra family",
            options(false),
            vec!["debits", "credits", "more"],
        ),
        ("other server", other, TABLES.to_vec()),
    ] {
        refused(
            root,
            None,
            case,
            || DB::open_cf(&opts, &path, names),
            differences,
        );
        verify(&path);
    }

    let journal = moved.join("data.mako/node/log");
    let saved = root.join("saved-log");
    fs::rename(&journal, &saved).unwrap();
    refused(
        root,
        None,
        "missing journal",
        || DB::open_cf(&options(true), &path, TABLES),
        differences,
    );
    fs::rename(&saved, &journal).unwrap();
    verify(&path);

    // Same identity, wrong position. Save the closed journal, then advance
    // the database with a confirmed overwrite of the same user value.
    let stale = root.join("stale");
    fs::create_dir(&stale).unwrap();
    for (relative, entry) in tree(&journal).unwrap() {
        let path = stale.join(relative);
        match entry {
            Entry::Directory => fs::create_dir(path).unwrap(),
            Entry::File(_, _, _, bytes) => fs::write(path, bytes).unwrap(),
            Entry::Link(_, target) => std::os::unix::fs::symlink(target, path).unwrap(),
        }
    }
    let db = DB::open_cf(&options(false), &path, TABLES).unwrap();
    let before = db.replica_status().unwrap().applied_index;
    db.put_cf(db.cf_handle("credits").unwrap(), b"x", b"credit")
        .unwrap();
    assert!(db.replica_status().unwrap().applied_index > before);
    drop(db);
    fs::rename(&journal, &saved).unwrap();
    fs::rename(&stale, &journal).unwrap();
    refused(
        root,
        None,
        "stale journal",
        || DB::open_cf(&options(false), &path, TABLES),
        differences,
    );
    fs::rename(&journal, &stale).unwrap();
    fs::rename(&saved, &journal).unwrap();
    verify(&path);

    let second = root.join("second");
    let db = DB::open_cf(&options(true), &second, TABLES).unwrap();
    db.put(b"other", b"unrelated").unwrap();
    drop(db);
    let foreign = root.join("second.mako/node/log");
    fs::rename(&journal, &saved).unwrap();
    fs::rename(&foreign, &journal).unwrap();
    refused(
        root,
        None,
        "substituted journal",
        || DB::open_cf(&options(false), &path, TABLES),
        differences,
    );
    fs::rename(&journal, &foreign).unwrap();
    fs::rename(&saved, &journal).unwrap();
    verify(&path);
    let db = DB::open_cf(&options(false), &second, TABLES).unwrap();
    assert_eq!(
        db.get(b"other").unwrap().as_deref(),
        Some(b"unrelated".as_slice())
    );
}

fn writer(root: &Path) {
    let mut opts = options(true);
    opts.set_checkpoint_bytes(2048).unwrap();
    let deadline = Instant::now() + model::budget(1);
    fs::write(root.join("ack-0"), []).unwrap();
    let db = DB::open(&opts, root.join("db")).unwrap();
    // A fast writer can exhaust a fixed batch count before the parent
    // wakes up to kill it. Keep writing through the entire kill window.
    for i in 1u64.. {
        assert!(Instant::now() < deadline, "writer was never stopped");
        let mut batch = WriteBatch::default();
        batch.put(i.to_be_bytes(), i.to_le_bytes());
        batch.put(b"head", i.to_be_bytes());
        db.write(batch).unwrap();
        fs::write(root.join(format!("ack-{i}")), []).unwrap();
    }
}

fn crash(root: &Path, after: usize, rng: &mut Rng, stop: Instant) {
    assert!(Instant::now() < stop, "out of time to start a writer");
    fs::create_dir(root).unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .arg("--nocapture")
        .env("MAKO_CRASH_WRITER", root)
        .spawn()
        .unwrap();
    while !root.join(format!("ack-{after}")).exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "writer failed before ack {after}"
        );
        if Instant::now() >= stop {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("writer stalled before ack {after}");
        }
        thread::sleep(Duration::from_millis(1));
    }
    let delay = rng.pick(if after == 0 { 250_000 } else { 30_000 });
    thread::sleep(Duration::from_micros(delay as u64));
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));

    let n = (1u64..)
        .take_while(|i| root.join(format!("ack-{i}")).exists())
        .count() as u64;
    eprintln!("killed after ack {after} + {delay} us, confirmed {n}");
    let db = DB::open(&options(after == 0), root.join("db")).unwrap();
    let actual = contents(&db, "default");
    // There was at most one batch between submission and publication of its
    // receipt. Its two effects must either both be present or both be absent.
    let mut expected = Rows::new();
    for i in 1..=n + 1 {
        if i > n && !actual.contains_key(i.to_be_bytes().as_slice()) {
            break;
        }
        expected.insert(i.to_be_bytes().to_vec(), i.to_le_bytes().to_vec());
        expected.insert(b"head".to_vec(), i.to_be_bytes().to_vec());
    }
    assert_eq!(actual, expected, "recovered after {n} acknowledgements");
}

#[test]
fn start_and_recover() {
    if let Some(root) = env::var_os("MAKO_CRASH_WRITER") {
        return writer(Path::new(&root));
    }
    model::run("starting", |root, rng, scale| {
        // Allow time to kill and reap our writer even on a stalled open.
        let stop = Instant::now() + model::budget(scale) - Duration::from_secs(1);
        let mut differences = vec![];
        starts(root, rng, &mut differences);
        for i in 0..scale {
            crash(&root.join(format!("creating-{i}")), 0, rng, stop);
            crash(
                &root.join(format!("writing-{i}")),
                3 + rng.pick(6),
                rng,
                stop,
            );
        }
        assert!(
            differences.is_empty(),
            "refused opens modified files: {differences:#?}"
        );
    });
}
