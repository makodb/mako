//! Real application images and one durable journal per group.
#![cfg(feature = "rocksdb-engine")]

#[path = "support/client_loss.rs"]
mod client_loss;
#[path = "group/history.rs"]
mod history;
#[cfg(feature = "native-fixtures")]
#[allow(dead_code)]
#[path = "native/layout.rs"]
mod layout;
#[path = "support/history.rs"]
mod retention;
use client_loss::crash_handle;
use mako_rocksdb::{
    ApplicationOptions, DatabaseGroup, ErrorKind, GroupOptions, MembershipChange, Outcome,
    PromotionLimits, ReadOptions, ReplicaPeer, ReplicationOptions, TransactionId, WriteBatch, DB,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("mako-group-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn options(root: &Path, create: bool) -> GroupOptions {
    let mut opts = GroupOptions::new(root);
    opts.create = create;
    opts
}

fn catalog() -> Vec<ApplicationOptions> {
    [11, 22, 33]
        .into_iter()
        .map(|id| {
            let mut app = ApplicationOptions::new(id);
            app.column_families.push("other".into());
            app.masstree = cfg!(feature = "masstree-engine") && id == 22;
            app.max_transactions = 1;
            app
        })
        .collect()
}

fn write(db: &DB, value: &[u8]) -> TransactionId {
    let tx = db.transaction();
    tx.put(b"key", value).unwrap();
    tx.put_cf(db.cf_handle("other").unwrap(), b"key", value)
        .unwrap();
    let id = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    id
}

fn verify(db: &DB, value: Option<&[u8]>, other: &[u8]) {
    assert_eq!(db.get(b"key").unwrap().as_deref(), value);
    let cf = db.cf_handle("other").unwrap();
    assert_eq!(db.get_cf(cf, b"key").unwrap().as_deref(), Some(other));
}

#[test]
fn single_server_orders_the_open_setting_then_persists_live_changes() {
    let dir = Directory::new();
    let root = dir.0.join("single");
    let mut opts = mako_rocksdb::Options::default();
    opts.create_if_missing(true);
    assert!(opts.set_checkpoint_bytes(0).is_err());
    opts.set_checkpoint_bytes(512).unwrap();
    let db = DB::open(&opts, &root).unwrap();
    assert_eq!(db.replica_status().unwrap().checkpoint_bytes, 512);
    assert!(db.set_checkpoint_bytes(0).is_err());
    db.put(b"key", [9; 2048]).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let s = db.replica_status().unwrap();
        assert!(s.healthy && s.checkpoint_error.is_none(), "{s:?}");
        if s.checkpoint_index > 0 && !s.checkpointing {
            break;
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    db.set_checkpoint_bytes(8192).unwrap();
    drop(db);
    let db = DB::open_default(&root).unwrap();
    let saved = db.replica_status().unwrap();
    assert_eq!(saved.checkpoint_bytes, 8192);
    assert_eq!(saved.hard_log_limit_bytes, (1 << 20) + 8192);
    assert_eq!(db.get(b"key").unwrap().unwrap(), [9; 2048]);
}

#[test]
fn automatic_group_cuts_retain_active_and_idle_members() {
    let dir = Directory::new();
    let mut opts = options(&dir.0, true);
    opts.checkpoint_bytes = Some(4096);
    let group = DatabaseGroup::open(opts, catalog()).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    assert_eq!(a.replica_status().unwrap().checkpoint_bytes, 4096);
    assert!(group.set_checkpoint_bytes(0).is_err());
    let keep = write(&b, b"unchanged");
    let mut latest = write(&a, b"start");
    let first = a.replica_status().unwrap().applied_index;
    for n in 1..=12 {
        latest = write(&a, &[n; 512]);
    }
    let deadline = Instant::now() + TIMEOUT;
    let wait = |through, drain: bool| loop {
        let s = a.replica_status().unwrap();
        assert!(s.healthy && s.checkpoint_error.is_none(), "{s:?}");
        // A history tick can append another record while the cut is being
        // sealed. At the one-byte limit that record needs its own cut too.
        if s.checkpoint_index >= through
            && !s.checkpointing
            && (!drain || s.checkpoint_index == s.applied_index)
        {
            break s;
        }
        assert!(Instant::now() < deadline, "automatic group checkpoint stalled at {s:?}");
        std::thread::sleep(Duration::from_millis(10));
    };
    wait(first + 1, false);
    group.set_checkpoint_bytes(1).unwrap();
    let position = b.replica_status().unwrap().applied_index;
    let status = wait(position, true);
    assert_eq!(status.retained_log_bytes, 0);
    assert_eq!(a.resolve(latest).unwrap(), Outcome::Commit);
    assert_eq!(b.resolve(keep).unwrap(), Outcome::Commit);
    group.set_checkpoint_bytes(32768).unwrap();
    drop((group, a, b));
    let group = DatabaseGroup::open(options(&dir.0, false), catalog()).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    let c = group.database(33).unwrap();
    assert_eq!(b.replica_status().unwrap().checkpoint_bytes, 32768);
    assert!(b.replica_status().unwrap().checkpoint_index >= position);
    verify(&a, Some(&[12; 512]), &[12; 512]);
    verify(&b, Some(b"unchanged"), b"unchanged");
    assert_eq!(c.get(b"key").unwrap(), None);
    let next = write(&c, b"new");
    assert!(next.incarnation > sto_core::protocol::sessions::issued_id(position).unwrap());
    assert_eq!(c.resolve(next).unwrap(), Outcome::Commit);
}

#[test]
fn the_group_timer_expires_idle_sessions_in_the_right_database() {
    let dir = Directory::new();
    let group = DatabaseGroup::open(options(&dir.0, true), catalog()).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    // A history tick on either writer would also advance this shared log
    // and could be mistaken for the unsolicited expiry below.
    for db in [&a, &b] {
        db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
    }
    let keep = write(&a, b"keep");
    let expire = write(&b, b"expire");
    let mut limits = b.session_limits().unwrap();
    limits.idle_ms = 1;
    let at = b.replica_status().unwrap().applied_index;
    b.set_session_limits(limits).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    // One command for the change and another, unsolicited, for expiry.
    while b.replica_status().unwrap().applied_index < at + 2 {
        assert!(Instant::now() < deadline, "group expiry stalled");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        b.resolve(expire).unwrap_err().kind(),
        ErrorKind::SessionExpired
    );
    assert_eq!(a.resolve(keep).unwrap(), Outcome::Commit);
    group.checkpoint().unwrap();
    drop((group, a, b));
    let group = DatabaseGroup::open(options(&dir.0, false), catalog()).unwrap();
    let b = group.database(22).unwrap();
    assert_eq!(
        b.resolve(expire).unwrap_err().kind(),
        ErrorKind::SessionExpired
    );
    assert_eq!(b.get(b"key").unwrap().unwrap(), b"expire");
}

#[test]
fn concurrent_streams_replay_before_the_first_checkpoint() {
    let dir = Directory::new();
    {
        let group = DatabaseGroup::open(options(&dir.0, true), catalog()).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for id in [11, 22] {
                let db = group.database(id).unwrap();
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    for key in 0..12u8 {
                        db.put([key], [id as u8, key]).unwrap();
                    }
                });
            }
        });
    }
    let group = DatabaseGroup::open(options(&dir.0, false), catalog()).unwrap();
    for id in [11, 22] {
        let db = group.database(id).unwrap();
        for key in 0..12u8 {
            assert_eq!(db.get([key]).unwrap(), Some(vec![id as u8, key]));
        }
    }
    assert_eq!(group.database(33).unwrap().get([0]).unwrap(), None);
}

#[test]
fn handles_share_their_own_database_only() {
    let dir = Directory::new();
    let mut opts = options(&dir.0, true);
    let limits = PromotionLimits {
        max_entries: 0,
        max_bytes: 123,
    };
    opts.promotion = limits;
    let group = DatabaseGroup::open(opts, catalog()).unwrap();
    assert!(group.database(99).is_err());
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    let alias = group.database(11).unwrap();
    assert_eq!(a.replica_status().unwrap().promotion, Some(limits));
    group
        .set_promotion_limits(PromotionLimits::default())
        .unwrap();
    assert_eq!(
        b.replica_status().unwrap().promotion,
        Some(PromotionLimits::default())
    );
    let a_id = write(&a, b"first");
    // Each DB has a single stream. Another handle to 11 must wait, while 22
    // can commit to the exact same key and table while 11 is still active.
    let pending = a.transaction();
    pending.put(b"key", b"uncommitted").unwrap();
    assert_eq!(alias.get(b"key").unwrap_err().kind(), ErrorKind::Busy);
    let b_id = write(&b, b"second");
    drop(pending);
    assert!(b.resolve(a_id).is_err());
    assert_eq!(b.resolve(b_id).unwrap(), Outcome::Commit);
    assert_eq!(alias.resolve(a_id).unwrap(), Outcome::Commit);

    let cf = a.cf_handle("other").unwrap();
    assert_eq!(alias.get_cf(cf, b"key").unwrap().unwrap(), b"first");
    let mut batch = WriteBatch::default();
    batch.put(b"key", b"partial");
    batch.put_cf(cf, b"key", b"foreign");
    assert!(b.write(batch).is_err());
    let snapshot = a.snapshot();
    let mut read = ReadOptions::default();
    read.set_snapshot(&snapshot);
    assert!(b.get_opt(b"key", &read).is_err());
    verify(&b, Some(b"second"), b"second");
    drop(group);
    assert!(DatabaseGroup::open(options(&dir.0, false), catalog()).is_err());
    alias.put(b"key", b"changed").unwrap();
    assert_eq!(snapshot.get(b"key").unwrap().unwrap(), b"first");
    verify(&a, Some(b"changed"), b"first");
}

fn kill_writer(
    test: &str,
    config: impl FnOnce(&Path) -> (GroupOptions, Vec<ApplicationOptions>),
    run: impl FnOnce(&DatabaseGroup) -> (u64, Vec<TransactionId>),
) -> (Directory, u64, Vec<TransactionId>) {
    use std::os::unix::process::ExitStatusExt;
    const CHILD: &str = "MAKO_GROUP_CRASH_ROOT";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let (node, apps) = config(&root);
        let group = DatabaseGroup::open(node, apps).unwrap();
        let ack = root.join("ack.tmp");
        fs::write(&ack, serde_json::to_vec(&run(&group)).unwrap()).unwrap();
        fs::rename(ack, root.join("ack")).unwrap();
        // Keep the journal and working images open until the parent sends SIGKILL.
        std::thread::sleep(TIMEOUT * 2);
        panic!("parent failed to kill group writer");
    }
    let dir = Directory::new();
    let ack = dir.0.join("ack");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(CHILD, &dir.0)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !ack.exists() && Instant::now() < deadline {
        assert!(
            child.try_wait().unwrap().is_none(),
            "group writer exited early"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    let (cut, ids) =
        serde_json::from_slice(&fs::read(&ack).expect("writer acknowledgement")).unwrap();
    fs::remove_file(ack).unwrap();
    (dir, cut, ids)
}

#[test]
fn one_checkpoint_recovers_active_and_idle_databases_after_process_exit() {
    let (dir, index, ids) = kill_writer(
        "one_checkpoint_recovers_active_and_idle_databases_after_process_exit",
        |path| (options(path, true), catalog()),
        |group| {
            let a = group.database(11).unwrap();
            let b = group.database(22).unwrap();
            let ids = vec![write(&a, b"first"), write(&b, b"second")];
            let (index, _) = group.checkpoint().unwrap();
            assert_eq!(a.resolve(ids[0]).unwrap(), Outcome::Commit);
            assert_eq!(b.resolve(ids[1]).unwrap(), Outcome::Commit);
            a.put(b"key", b"suffix").unwrap();
            b.delete(b"key").unwrap();
            (index, ids)
        },
    );
    assert!(index > 0);
    let mut apps = catalog();
    apps.reverse();
    let group = DatabaseGroup::open(options(&dir.0, false), apps).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    verify(&a, Some(b"suffix"), b"first");
    verify(&b, None, b"second");
    // The replayed suffix acknowledges the two checkpointed transactions.
    assert_eq!(a.resolve(ids[0]).unwrap_err().kind(), ErrorKind::OldNumber);
    assert_eq!(b.resolve(ids[1]).unwrap_err().kind(), ErrorKind::OldNumber);
    let idle = group.database(33).unwrap();
    assert_eq!(idle.get(b"key").unwrap(), None);
    idle.put(b"key", b"awake").unwrap();
    assert!(group.checkpoint().unwrap().0 > index);
}

fn control(root: &Path, id: u64) -> PathBuf {
    root.join(format!("databases/{id}.mako"))
}

#[test]
fn catalog_mismatch_or_missing_database_cannot_reset_the_group() {
    let dir = Directory::new();
    let open = |create, apps| DatabaseGroup::open(options(&dir.0, create), apps);
    assert!(open(false, catalog()).is_err());
    assert!(open(true, vec![]).is_err());
    assert!(open(true, vec![ApplicationOptions::new(0)]).is_err());
    assert!(open(
        true,
        vec![ApplicationOptions::new(1), ApplicationOptions::new(1)]
    )
    .is_err());
    let group = open(true, catalog()).unwrap();
    write(&group.database(22).unwrap(), b"preserved");
    assert!(open(true, catalog()).is_err());
    drop(group);

    let mut missing = catalog();
    missing.pop();
    let mut extra = catalog();
    extra.push(ApplicationOptions::new(44));
    let mut changed = catalog();
    changed[0].column_families[0] = "renamed".into();
    for apps in [missing, extra, changed] {
        assert!(open(false, apps).is_err());
    }
    assert!(open(true, catalog()).is_err());
    let manifest = dir.0.join("GROUP");
    let identity = fs::read(&manifest).unwrap();
    fs::remove_file(&manifest).unwrap();
    assert!(open(false, catalog()).is_err());
    fs::write(manifest, identity).unwrap();
    assert!(dir.0.join("log/FORMAT").is_file());
    for id in [11, 22, 33] {
        assert!(control(&dir.0, id).join("CURRENT").is_file());
        assert!(!control(&dir.0, id).join("node/log").exists());
    }
    assert!(!control(&dir.0, 44).exists());
    let db = control(&dir.0, 22);
    let detached = dir.0.join("detached");
    fs::rename(&db, &detached).unwrap();
    assert!(open(false, catalog()).is_err());
    assert!(open(true, catalog()).is_err());
    assert!(!db.exists());
    fs::rename(&detached, &db).unwrap();
    let group = open(false, catalog()).unwrap();
    verify(
        &group.database(22).unwrap(),
        Some(b"preserved"),
        b"preserved",
    );
    drop(group);

    // Both images have the same column families. The persisted database ID
    // must distinguish them even when the catalog and log are untouched.
    let first = control(&dir.0, 11);
    fs::rename(&first, &detached).unwrap();
    fs::rename(&db, &first).unwrap();
    fs::rename(&detached, &db).unwrap();
    assert!(open(false, catalog()).is_err());
}

#[cfg(feature = "s3-sim")]
fn simulator(root: &Path) -> mako_rocksdb::StoragePlacement {
    let port = std::env::var("MAKO_S3_SIM_PORT").expect("use scripts/run_s3_sim.py");
    let prefix = root.file_name().unwrap().to_str().unwrap();
    let spec = format!("{port}/mako-sim/{prefix}");
    mako_rocksdb::StoragePlacement::Simulation(spec.parse().unwrap())
}

fn generation(root: &Path, id: u64) -> String {
    fs::read_to_string(control(root, id).join("CURRENT")).unwrap()
}

#[cfg(feature = "s3-sim")]
fn check_cloud(root: &Path, id: u64, replica: &str) {
    let name = generation(root, id);
    assert!(name.starts_with("s3-"));
    let path = control(root, id).join(&name).with_extension("location");
    let location = fs::read_to_string(path).unwrap();
    assert!(
        location.contains(&format!("/shard-0/{replica}/database-{id}/{name}")),
        "{location}"
    );
}

#[cfg(feature = "s3-sim")]
fn cloud_apps(root: &Path) -> Vec<ApplicationOptions> {
    let mut apps = catalog();
    // Use the same bucket and operator prefix. Each image needs its own scope.
    apps[1].placement = simulator(root);
    apps[2].placement = simulator(root);
    apps
}

#[cfg(feature = "s3-sim")]
#[test]
fn interrupted_group_creation_resumes_tiered_log_or_refuses_dirty_writer() {
    use std::os::unix::process::ExitStatusExt;
    const CHILD: &str = "MAKO_GROUP_BOOTSTRAP_ROOT";
    let open = |root: &Path, cloud: bool| {
        let mut opts = options(root, true);
        if cloud {
            DatabaseGroup::open(opts, cloud_apps(root))
        } else {
            opts.journal = simulator(root);
            DatabaseGroup::open(opts, catalog())
        }
    };
    if let Some(path) = std::env::var_os(CHILD) {
        open(
            Path::new(&path),
            std::env::var_os("MAKO_CLOUD_WRITER").is_some(),
        )
        .unwrap();
        panic!("bootstrap cut missed");
    }
    for cloud in [false, true] {
        let dir = Directory::new();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "interrupted_group_creation_resumes_tiered_log_or_refuses_dirty_writer",
                "--nocapture",
            ])
            .env(CHILD, &dir.0);
        let stop = |child: &mut Command, point: &str| {
            let result = child.env("MAKO_RAFT_CRASH", point).output().unwrap();
            assert_eq!(
                result.status.signal(),
                Some(libc::SIGKILL),
                "{point}: {result:?}"
            );
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(
                stderr.contains(&format!("crash {}", point.split(':').next().unwrap())),
                "{stderr}"
            );
        };
        if cloud {
            child.env("MAKO_CLOUD_WRITER", "1");
        } else {
            // Both the namespace binding and FORMAT use a synced rename.
            // A stop anywhere here must leave the whole journal private.
            for nth in 1..=2 {
                for step in ["created", "written", "file", "renamed", "directory"] {
                    stop(&mut child, &format!("bootstrap.placement-{step}:{nth}"));
                    assert!(dir.0.join("GROUP.creating").is_file());
                    assert!(!dir.0.join("log").exists());
                }
            }
        }
        stop(&mut child, "bootstrap.opened");
        let intent = dir.0.join("GROUP.creating");
        let before = fs::read(&intent).unwrap();
        let journal = dir.0.join("log/base/IDENTITY");
        let identity = fs::read(&journal).unwrap();
        if cloud {
            let old = [22, 33].map(|id| control(&dir.0, id).join(generation(&dir.0, id)));
            for path in &old {
                assert!(path.with_extension("dirty").exists());
            }
            assert!(open(&dir.0, false).is_err());
            assert_eq!(fs::read(&intent).unwrap(), before);
            assert!(!dir.0.join("GROUP").exists());
            #[cfg(feature = "native-fixtures")]
            {
                child.env_remove("MAKO_RAFT_CRASH");
                for point in ["sealed", "removed:2", "removed"] {
                    let output = child
                        .env("STO_ROCKS_ADOPTION_CRASH", point)
                        .output()
                        .unwrap();
                    assert_eq!(output.status.code(), Some(86), "{point}: {output:?}");
                    assert!(intent.is_file() && !dir.0.join("GROUP").exists());
                    assert_eq!(fs::read(&journal).unwrap(), identity);
                }
                for id in [11, 22, 33] {
                    assert!(control(&dir.0, id).join("CREATED").is_file());
                }
            }
            let group = open(&dir.0, true).unwrap();
            assert!(!intent.exists() && dir.0.join("GROUP").exists());
            for (id, path) in [22, 33].into_iter().zip(old) {
                assert_ne!(control(&dir.0, id).join(generation(&dir.0, id)), path);
                assert!(path.with_extension("dirty").exists());
            }
            write(&group.database(22).unwrap(), b"resumed");
            drop(group);
            let reopen = || DatabaseGroup::open(options(&dir.0, false), cloud_apps(&dir.0));
            let group = reopen().unwrap();
            verify(&group.database(22).unwrap(), Some(b"resumed"), b"resumed");
            drop(group);
            let dirty = control(&dir.0, 33)
                .join(generation(&dir.0, 33))
                .with_extension("dirty");
            fs::write(&dirty, b"unclean").unwrap();
            let error = reopen().err().unwrap();
            assert!(
                error.to_string().contains("cloud writer not clean"),
                "{error}"
            );
            assert_eq!(fs::read(dirty).unwrap(), b"unclean");
        } else {
            let group = open(&dir.0, false).unwrap();
            assert!(!intent.exists() && dir.0.join("GROUP").exists());
            write(&group.database(22).unwrap(), b"survived");
            drop(group);
            let mut opts = options(&dir.0, false);
            opts.journal = simulator(&dir.0);
            let group = DatabaseGroup::open(opts, catalog()).unwrap();
            verify(&group.database(22).unwrap(), Some(b"survived"), b"survived");
        }
        assert_eq!(fs::read(journal).unwrap(), identity);
    }
}

#[cfg(feature = "s3-sim")]
#[test]
fn application_placements_are_independent_of_each_other_and_the_journal() {
    let dir = Directory::new();
    let apps = cloud_apps(&dir.0);
    let group = DatabaseGroup::open(options(&dir.0, true), apps.clone()).unwrap();
    for id in [11, 22, 33] {
        write(&group.database(id).unwrap(), &[id as u8]);
    }
    group.checkpoint().unwrap();
    group.database(22).unwrap().delete(b"key").unwrap();
    drop(group);

    assert!(!dir.0.join("log/JOURNAL-S3").exists());
    assert!(!generation(&dir.0, 11).starts_with("s3-"));
    for id in [22, 33] {
        check_cloud(&dir.0, id, "local");
    }
    assert!(DatabaseGroup::open(options(&dir.0, false), catalog()).is_err());
    let group = DatabaseGroup::open(options(&dir.0, false), apps).unwrap();
    verify(&group.database(11).unwrap(), Some(&[11]), &[11]);
    verify(&group.database(22).unwrap(), None, &[22]);
    verify(&group.database(33).unwrap(), Some(&[33]), &[33]);
}

#[cfg(feature = "s3-sim")]
#[test]
fn operator_can_tier_only_the_local_journal() {
    let dir = Directory::new();
    let open = |create| {
        let mut opts = options(&dir.0, create);
        opts.journal = simulator(&dir.0);
        DatabaseGroup::open(opts, catalog()).unwrap()
    };
    let group = open(true);
    write(&group.database(11).unwrap(), b"first");
    write(&group.database(22).unwrap(), b"second");
    group.checkpoint().unwrap();
    drop(group);
    let marker = fs::read_to_string(dir.0.join("log/JOURNAL-S3")).unwrap();
    assert!(marker.contains("/shard-0/local/journal/j-"), "{marker}");
    for id in [11, 22, 33] {
        assert!(!generation(&dir.0, id).starts_with("s3-"));
    }
    assert!(DatabaseGroup::open(options(&dir.0, false), catalog()).is_err());
    let group = open(false);
    verify(&group.database(11).unwrap(), Some(b"first"), b"first");
    verify(&group.database(22).unwrap(), Some(b"second"), b"second");
}

#[cfg(feature = "s3-sim")]
#[test]
fn tiered_journal_repairs_dirty_members_before_the_first_checkpoint() {
    let host = |path: &Path, create| {
        let mut node = options(path, create);
        node.journal = simulator(path);
        node
    };
    let (dir, _, ids) = kill_writer(
        "tiered_journal_repairs_dirty_members_before_the_first_checkpoint",
        |path| (host(path, true), cloud_apps(path)),
        |group| (0, vec![write(&group.database(22).unwrap(), b"survivor")]),
    );
    let node = host(&dir.0, false);
    let apps = cloud_apps(&dir.0);
    assert!(DatabaseGroup::rebuild_dirty(options(&dir.0, false), apps.clone()).is_err());
    // The last member is dirty, so its ID must be checked independently
    // against GROUP before the repair can touch the journal or selectors.
    let manifest = dir.0.join("GROUP");
    use sha2::{Digest, Sha256};
    let marker = fs::read(&manifest).unwrap();
    let before = [11, 22, 33].map(|id| generation(&dir.0, id));
    let log = dir.0.join("log/base");
    let modified = fs::metadata(&log).unwrap().modified().unwrap();
    let reject = |bytes: &[u8], reason: &str| {
        fs::write(&manifest, bytes).unwrap();
        let error = DatabaseGroup::rebuild_dirty(node.clone(), apps.clone()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Corruption, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!([11, 22, 33].map(|id| generation(&dir.0, id)), before);
        assert_eq!(fs::metadata(&log).unwrap().modified().unwrap(), modified);
    };
    let mut damaged = marker.clone();
    *damaged.last_mut().unwrap() ^= 1;
    reject(&damaged, "manifest checksum");
    // IDs are the final field, followed by SHA-256 of the entire body.
    let (body, sum) = damaged.split_last_chunk_mut::<32>().unwrap();
    *body.last_mut().unwrap() ^= 1;
    sum.copy_from_slice(&Sha256::digest(body));
    reject(&damaged, "journal database ID mismatch");
    fs::write(manifest, marker).unwrap();
    let (index, _) = DatabaseGroup::rebuild_dirty(node.clone(), apps.clone()).unwrap();
    assert!(index > 0);
    let group = DatabaseGroup::open(node, apps).unwrap();
    let active = group.database(22).unwrap();
    verify(&active, Some(b"survivor"), b"survivor");
    assert_eq!(active.resolve(ids[0]).unwrap(), Outcome::Commit);
    assert_eq!(group.database(33).unwrap().get(b"key").unwrap(), None);
}

#[cfg(feature = "s3-sim")]
#[test]
fn recover_two_dirty_cloud_databases_from_their_original_group_journal() {
    let (dir, cut, ids) = kill_writer(
        "recover_two_dirty_cloud_databases_from_their_original_group_journal",
        |path| (options(path, true), cloud_apps(path)),
        |group| {
            let ids: Vec<_> = [11, 22, 33]
                .into_iter()
                .map(|id| write(&group.database(id).unwrap(), &[id as u8]))
                .collect();
            let (cut, _) = group.checkpoint().unwrap();
            for (id, tx) in [11, 22, 33].into_iter().zip(&ids) {
                assert_eq!(
                    group.database(id).unwrap().resolve(*tx).unwrap(),
                    Outcome::Commit
                );
            }
            group.database(11).unwrap().put(b"key", b"local").unwrap();
            group.database(22).unwrap().put(b"key", b"cloud").unwrap();
            group.database(33).unwrap().delete(b"key").unwrap();
            (cut, ids)
        },
    );
    let generations = || [11, 22, 33].map(|id| generation(&dir.0, id));
    let old = generations();
    // Repair only inspects the clean sibling. Its interrupted local deletion
    // belongs to the next writer, even when the other two images are replaced.
    let discard = control(&dir.0, 11).join(".mako-reclaim");
    fs::create_dir(&discard).unwrap();
    let leftover = discard.join("CURRENT");
    fs::write(&leftover, b"partial").unwrap();
    let reopen = || DatabaseGroup::open(options(&dir.0, false), cloud_apps(&dir.0));
    let rebuild = || DatabaseGroup::rebuild_dirty(options(&dir.0, false), cloud_apps(&dir.0));
    assert!(reopen().is_err());

    // A valid journal with an identical catalog but a different history
    // must fail before selecting even the first rebuilt generation.
    let other = Directory::new();
    let wrong = DatabaseGroup::open(options(&other.0, true), cloud_apps(&dir.0)).unwrap();
    for id in [11, 22, 33] {
        write(&wrong.database(id).unwrap(), b"foreign");
    }
    wrong.checkpoint().unwrap();
    wrong
        .database(11)
        .unwrap()
        .put(b"key", b"foreign suffix")
        .unwrap();
    wrong
        .database(22)
        .unwrap()
        .put(b"key", b"foreign suffix")
        .unwrap();
    wrong.database(33).unwrap().delete(b"key").unwrap();
    drop(wrong);
    let log = dir.0.join("log");
    let saved = other.0.join("saved");
    fs::rename(&log, &saved).unwrap();
    fs::rename(other.0.join("log"), &log).unwrap();
    assert!(rebuild().is_err());
    assert_eq!(generations(), old);
    assert_eq!(fs::read(&leftover).unwrap(), b"partial");
    fs::rename(&log, other.0.join("log")).unwrap();
    fs::rename(saved, &log).unwrap();

    let (end, _) = rebuild().unwrap();
    assert!(end > cut);
    let new = generations();
    assert_eq!(new[0], old[0]);
    assert_ne!(new[1], old[1]);
    assert_ne!(new[2], old[2]);
    assert_eq!(fs::read(&leftover).unwrap(), b"partial");
    let group = reopen().unwrap();
    assert!(!discard.exists());
    assert!(rebuild().is_err(), "a live group cannot be rebuilt");
    verify(&group.database(11).unwrap(), Some(b"local"), &[11]);
    verify(&group.database(22).unwrap(), Some(b"cloud"), &[22]);
    verify(&group.database(33).unwrap(), None, &[33]);
    for (id, tx) in [11, 22, 33].into_iter().zip(ids) {
        assert_eq!(
            group.database(id).unwrap().resolve(tx).unwrap_err().kind(),
            ErrorKind::OldNumber
        );
    }
    drop(group);
    assert!(rebuild().is_err(), "clean images must not be replaced");
    assert_eq!(generations(), new);
}

fn peers() -> Vec<ReplicaPeer> {
    (1..=3)
        .map(|id| ReplicaPeer {
            id,
            raft_address: mako_test_ports::address(),
            transaction_address: mako_test_ports::address(),
        })
        .collect()
}

const TIMEOUT: Duration = Duration::from_secs(45);

fn leader(groups: &[Option<DatabaseGroup>], after: u64) -> (usize, u64) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        for (i, group) in groups.iter().enumerate() {
            let Some(group) = group else { continue };
            let a = group.database(11).unwrap();
            if a.ready() {
                if let Ok(status) = a.check_authority(Duration::from_millis(500)) {
                    if status.term > after {
                        return (i, status.term);
                    }
                }
            }
        }
        assert!(Instant::now() < deadline, "no quorum after term {after}");
        std::thread::sleep(Duration::from_millis(25));
    }
}


#[test]
fn a_single_voter_database_group_allocates_one_id_for_the_whole_catalog() {
    let dir = Directory::new();
    let peers = peers();
    let start = |node, create, label| {
        let mut opts = options(&dir.0.join(format!("group-{node}")), create);
        opts.replication = Some(ReplicationOptions {
            group_id: label,
            replica_id: node,
            initial_voters: vec![node],
            peers: peers.clone(),
        });
        DatabaseGroup::open(opts, catalog()).unwrap()
    };
    let create = |node| {
        let (id, tx) = {
            let group = start(node, true, 784);
            let a = group.database(11).unwrap();
            a.wait_ready(TIMEOUT).unwrap();
            let id = a.replica_status().unwrap().group_id.unwrap();
            assert_ne!(id, 0);
            assert_ne!(id, 784);
            assert_eq!(
                group
                    .database(22)
                    .unwrap()
                    .replica_status()
                    .unwrap()
                    .group_id,
                Some(id)
            );
            let tx = write(&a, b"before checkpoint");
            group.checkpoint().unwrap();
            crash_handle((a, group));
            (id, tx)
        };
        for label in [784, id] {
            let group = start(node, false, label);
            let db = group.database(11).unwrap();
            db.wait_ready(TIMEOUT).unwrap();
            assert_eq!(db.check_authority(TIMEOUT).unwrap().group_id, Some(id));
            verify(&db, Some(b"before checkpoint"), b"before checkpoint");
            assert_eq!(db.resolve(tx).unwrap(), Outcome::Commit);
        }
        id
    };
    assert_ne!(create(1), create(2));
}

#[test]
fn replica_installs_every_database_and_keeps_its_own_journal_on_failover() {
    let dir = Directory::new();
    let peers = peers();
    let apps = catalog();
    #[cfg(feature = "s3-sim")]
    let apps = {
        let mut apps = apps;
        apps[1].placement = simulator(&dir.0);
        apps
    };
    let start = |id: u16, create| {
        let mut opts = options(&dir.0.join(id.to_string()), create);
        opts.promotion = PromotionLimits {
            max_entries: 64,
            max_bytes: 0,
        };
        opts.replication = Some(ReplicationOptions {
            group_id: 784,
            replica_id: id,
            initial_voters: vec![1, 2, 3],
            peers: peers.clone(),
        });
        #[cfg(feature = "s3-sim")]
        if id == 3 {
            opts.journal = simulator(&dir.0);
        }
        DatabaseGroup::open(opts, apps.clone()).unwrap()
    };
    let follower = dir.0.join("3");
    drop(start(3, true));
    let generations = || [11, 22].map(|id| generation(&follower, id));
    let old = generations();

    // Elect one of the two SSD members. The third is offline during the cut.
    let mut groups = [Some(start(1, true)), Some(start(2, true)), None];
    let (first, term) = leader(&groups, 0);
    let group = groups[first].as_ref().unwrap();
    let id = write(&group.database(11).unwrap(), b"first");
    write(&group.database(22).unwrap(), b"second");
    let (cut, cut_term) = group.checkpoint().unwrap();
    assert_eq!(cut_term, term);
    // Raft advertises maintenance during checkpointing. The checkpoint reply
    // can reach the caller just before the next serving status is published.
    group.database(22).unwrap().wait_ready(TIMEOUT).unwrap();
    group.database(22).unwrap().put(b"key", b"suffix").unwrap();
    let end = group
        .database(11)
        .unwrap()
        .check_authority(TIMEOUT)
        .unwrap()
        .committed_index;
    assert!(end > cut);
    groups[2] = Some(start(3, false));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = groups[2]
            .as_ref()
            .unwrap()
            .database(22)
            .unwrap()
            .replica_status()
            .unwrap();
        if status.healthy && status.applied_index >= end {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "replica did not catch up to {end}: {status:?}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    for (before, after) in old.iter().zip(generations()) {
        assert_ne!(before, &after, "missing snapshot installation");
    }
    crash_handle(groups[first].take());
    let (second, _) = leader(&groups, term);
    let group = groups[second].as_ref().unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    verify(&a, Some(b"first"), b"first");
    verify(&b, Some(b"suffix"), b"second");
    assert_eq!(a.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(group.database(33).unwrap().get(b"key").unwrap(), None);
    let status = a.replica_status().unwrap();
    assert_eq!(
        status.promotion,
        Some(PromotionLimits {
            max_entries: 64,
            max_bytes: 0
        })
    );
    assert_eq!(
        a.set_promotion_limits(PromotionLimits::default())
            .unwrap_err()
            .kind(),
        ErrorKind::NotSupported
    );
    group
        .set_promotion_limits(PromotionLimits::default())
        .unwrap();
    for db in [&a, &b] {
        assert_eq!(
            db.replica_status().unwrap().promotion,
            Some(PromotionLimits::default())
        );
    }
    let denied = a.change_membership(
        status.term,
        status.membership_index,
        MembershipChange::Remove(first as u16 + 1),
        Duration::from_secs(1),
    );
    assert_eq!(denied.unwrap_err().kind(), ErrorKind::NotSupported);
    // Both remaining members must acknowledge this write to form a majority.
    b.put(b"key", b"after failover").unwrap();
    assert!(!dir.0.join("1/log/JOURNAL-S3").exists());
    assert!(!dir.0.join("2/log/JOURNAL-S3").exists());
    #[cfg(feature = "s3-sim")]
    {
        let marker = fs::read_to_string(follower.join("log/JOURNAL-S3")).unwrap();
        assert!(
            marker.contains("/shard-0/raft-784-3/journal/j-"),
            "{marker}"
        );
        assert!(!generation(&follower, 11).starts_with("s3-"));
        check_cloud(&follower, 22, "raft-784-3");
    }
    // The transferred image came from a different replica. All installed
    // members must still be bound to replica 3's original journal on disk.
    drop((a, b, groups));
    let reopened = start(3, false);
    let status = reopened.database(22).unwrap().replica_status().unwrap();
    assert!(status.healthy && status.applied_index >= end, "{status:?}");
}
