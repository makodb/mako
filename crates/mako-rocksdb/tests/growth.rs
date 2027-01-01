//! Exercise in-place growth through the embedded API, with real RocksDB
//! metadata and independent Raft/application listeners on every replica.
#![cfg(feature = "native-fixtures")]

#[path = "support/client_loss.rs"]
mod client_loss;
use client_loss::crash_handle;
use mako_rocksdb::{ErrorKind, MembershipChange, Options, Outcome, ReplicaPeer, ReplicaStatus, DB};
use std::{
    collections::BTreeMap,
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use sto_core::clock::distributed::CommitTime;

#[path = "native/layout.rs"]
mod layout;
#[path = "growth/retained.rs"]
mod retained;

const WAIT: Duration = Duration::from_secs(45);

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "mako-grow-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn path(&self, id: u16) -> PathBuf {
        self.0.join(format!("db-{id}"))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if thread::panicking() {
            eprintln!("preserving growth fixture at {}", self.0.display());
        } else {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn peer(id: u16) -> ReplicaPeer {
    ReplicaPeer {
        id,
        raft_address: mako_test_ports::address(),
        transaction_address: mako_test_ports::address(),
    }
}

// A direct writer normally gets a kernel-assigned Raft port at first add.
// If the founder will restart, have the test process reserve both addresses
// before any child can publish them. Plain reopens use the saved pair.
fn founder_options(founder: &ReplicaPeer) -> Options {
    let mut options = Options::default();
    options.create_if_missing(true);
    options
        .set_replication(mako_rocksdb::ReplicationOptions {
            group_id: 77,
            replica_id: 1,
            initial_voters: vec![1],
            peers: vec![founder.clone()],
        })
        .unwrap();
    options
}

fn join(status: &ReplicaStatus, path: &Path, id: u16) -> DB {
    join_engine(status, path, id, false)
}

fn join_engine(status: &ReplicaStatus, path: &Path, id: u16, masstree: bool) -> DB {
    let mut options = Options::default();
    options.set_masstree(masstree);
    options.create_if_missing(true);
    options.set_replication(status.learner_options(id).unwrap()).unwrap();
    DB::open(&options, path).unwrap()
}

struct ImageTransfer {
    cut: mpsc::Receiver<u64>,
    resume: mpsc::SyncSender<()>,
}

impl ImageTransfer {
    fn pause(group: u64, id: u16) -> Self {
        let (paused, cut) = mpsc::channel();
        let (resume, wait) = mpsc::sync_channel(0);
        mako_runtime::log::after_snapshot_file(group, id, move |index| {
            if paused.send(index).is_ok() {
                let _ = wait.recv_timeout(WAIT);
            }
        });
        Self { cut, resume }
    }

    fn through_write(self, first: &DB, membership: u64, mut write: impl FnMut()) -> (u64, u64) {
        let start = Instant::now();
        // Continue the original stream while the learner opens. After the
        // first file has arrived, commit a whole new write before releasing it.
        let cut = loop {
            match self.cut.try_recv() {
                Ok(cut) => break cut,
                Err(mpsc::TryRecvError::Empty) if start.elapsed() < WAIT => write(),
                Err(e) => panic!("snapshot file was not acknowledged: {e:?}"),
            }
        };
        assert!(cut >= membership);
        let before = first.replica_status().unwrap().committed_index;
        write();
        let committed = first.check_authority(WAIT).unwrap().committed_index;
        assert!(committed > before && before >= cut);
        self.resume
            .send(())
            .expect("snapshot resumed before the write committed");
        (cut, committed)
    }
}

fn caught_up(first: &DB, added: &DB, member_index: u64) {
    let start = Instant::now();
    let target = first.replica_status().unwrap().committed_index;
    loop {
        let s = added.replica_status().unwrap();
        if s.checkpoint_index >= member_index && s.applied_index >= target {
            assert!(!s.serving, "{s:?}");
            assert_eq!(s.peers, first.replica_status().unwrap().peers);
            // A slow install can publish the image with expired leader contact.
            if s.healthy {
                return;
            }
        }
        assert!(start.elapsed() < WAIT, "learner {s:?}, source {:?}", first.replica_status());
        thread::sleep(Duration::from_millis(20));
    }
}

fn promote(db: &DB, id: u16) -> ReplicaStatus {
    let start = Instant::now();
    loop {
        let s = db.replica_status().unwrap();
        if s.voters.contains(&id) {
            return s;
        }
        let result = db.change_membership(s.term, s.membership_index, MembershipChange::Promote(id), WAIT);
        if let Err(e) = &result {
            assert!(matches!(e.kind(), ErrorKind::Busy | ErrorKind::TryAgain | ErrorKind::Incomplete),
                "unexpected promotion failure: {e}, {s:?}");
        }
        assert!(start.elapsed() < WAIT, "promotion of {id} timed out: {result:?}, {s:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn add(db: &DB, id: u16) -> ReplicaStatus {
    add_peer(db, peer(id))
}

fn add_peer(db: &DB, learner: ReplicaPeer) -> ReplicaStatus {
    let id = learner.id;
    let s = db.replica_status().unwrap();
    let next = db.change_membership(s.term, s.membership_index, MembershipChange::AddPeer(learner), WAIT)
        .unwrap_or_else(|e| panic!("add {id}: {e}, {:?}", db.replica_status()));
    assert!(next.learners.contains(&id), "{next:?}");
    assert_eq!(next.group_id, s.group_id);
    assert!(next.membership_index > s.committed_index);
    next
}

fn survivor<'a>(second: &'a DB, third: &'a DB) -> &'a DB {
    let start = Instant::now();
    loop {
        if let Some(db) = [second, third]
            .into_iter()
            .find(|db| db.ready() && db.check_authority(Duration::from_millis(500)).is_ok())
        {
            return db;
        }
        assert!(
            start.elapsed() < WAIT,
            "no failover: {:?}, {:?}",
            second.replica_status(),
            third.replica_status()
        );
        thread::sleep(Duration::from_millis(30));
    }
}

fn seed(path: &Path, rows: &[(&[u8], &[u8])]) {
    let raw = layout::create(path, &["default"]);
    for (key, value) in rows {
        layout::seed(&raw, "default", key, value);
    }
}

// A full timestamp range includes versions and tagged deletes hidden by
// ordinary reads. Only the native sequence/type trailer is replica-local.
type RowKey = (String, Vec<u8>, [u8; 16]);
#[derive(Debug, PartialEq, Eq)]
struct History {
    rows: BTreeMap<RowKey, Vec<u8>>,
    outcomes: BTreeMap<Vec<u8>, Vec<u8>>,
    database: [u8; 32],
    origin: Option<Vec<u8>>,
}

fn history(path: &Path) -> History {
    let db = layout::reopen(path, true);
    let meta = db.cf_handle("__mako_internal_v2").unwrap();
    let cutoff = db.get_cf(meta, [0, 16]).unwrap().map_or([0; 16], |mark| {
        assert_eq!(mark.len(), 24);
        assert_ne!(u64::from_be_bytes(mark[16..].try_into().unwrap()), 0);
        mark[..16].try_into().unwrap()
    });
    let mut rows = BTreeMap::new();
    for family in rocksdb::DB::list_cf(&rocksdb::Options::default(), path).unwrap() {
        if family == "__mako_internal_v2" {
            continue;
        }
        let mut options = layout::latest();
        options.set_iter_start_ts([0; 16]);
        let cf = db.cf_handle(&family).unwrap();
        let low = db.get_full_history_ts_low(cf).unwrap();
        if !low.is_empty() {
            let low = u128::from_be_bytes(low.as_slice().try_into().unwrap());
            assert_ne!(cutoff, [0; 16]);
            assert!(low <= u128::from_be_bytes(cutoff).checked_add(1).unwrap());
        }
        for entry in db.iterator_cf_opt(cf, options, rocksdb::IteratorMode::Start) {
            let (internal, bytes) = entry.unwrap();
            let (key, trailer) = internal.split_at(internal.len().checked_sub(24).unwrap());
            assert!(bytes.len() >= 29);
            let time = CommitTime::from_be_bytes(bytes[..20].try_into().unwrap()).unwrap();
            assert!(time.is_zero() || time.is_valid());
            let stamp = time.timestamp().to_be_bytes();
            // Compaction can zero only a covered anchor's native suffix.
            // Compare the full original commit time from the row header.
            if trailer[..16] == [0; 16] && !time.is_zero() {
                assert!(stamp <= cutoff && stamp.as_slice() < low.as_slice());
            } else {
                assert_eq!(&trailer[..16], &stamp);
            }
            assert_ne!(&bytes[20..28], &[0; 8]);
            assert!(bytes[28] == 1 || (bytes[28] == 0 && bytes.len() == 29));
            let version = (family.clone(), key.to_vec(), stamp);
            assert!(rows.insert(version, bytes.to_vec()).is_none());
        }
    }
    let outcomes = db
        .iterator_cf(meta, rocksdb::IteratorMode::Start)
        .map(Result::unwrap)
        .filter(|(k, _)| k.starts_with(&[0, 10, 2]))
        .map(|(k, v)| (k.to_vec(), v.to_vec()))
        .collect();
    History {
        rows,
        outcomes,
        database: db
            .get_cf(meta, [0, b'J'])
            .unwrap()
            .unwrap()
            .try_into()
            .unwrap(),
        origin: db.get_cf(meta, [0, 14]).unwrap(),
    }
}

// Enroll the stopped learner from the adopted two-family group. Its journal
// started empty, then learned the original hash from the founder's image.
fn check_rebuild(root: &Directory, added: &ReplicaStatus, expected: &History) {
    let data = root.path(3);
    let directory = mako_runtime::node::native_data_control_path(&data).join("node");
    let me = added.peers.iter().find(|peer| peer.id == 3).unwrap();
    let cfg = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":data},
        "replication":{"directory":directory, "group":added.group_id.unwrap(), "id":3,
            "listen":me.raft_address, "peers":[], "create":false},
        "owner":0,"nodes":1,"listen":me.transaction_address,
        "tables":[
            {"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0},
            {"id":2,"name":"other","kind":"governed","warehouse":false,"initial_owner":0}
        ]
    }))
    .unwrap();
    let token = mako_runtime::log::recovery_identity(&cfg).unwrap();
    let fields = serde_json::to_value(&token).unwrap();
    assert_eq!(fields["group"], added.group_id.unwrap());
    assert_eq!(fields["replica"], 3);
    assert_eq!(fields["database"], serde_json::json!(expected.database));
    assert_eq!(
        fields["seed"],
        serde_json::json!(expected.origin.as_ref().unwrap())
    );
    let destination = root.0.join("rebuilt");
    let cut = mako_runtime::log::rebuild(&cfg, &token, &destination).unwrap();
    assert_eq!(fields["floor"]["index"], cut.index);
    assert_eq!(&history(&destination), expected);
}

enum InitialRows {
    Empty,
    Adopt,
    AdoptTwoFamilies,
}

fn grow(initial: InitialRows) {
    let adopt = !matches!(initial, InitialRows::Empty);
    let multiple_families = matches!(initial, InitialRows::AdoptTwoFamilies);
    let root = Directory::new();
    if multiple_families {
        let raw = layout::create(&root.path(1), &["default", "other"]);
        for key in [b"preserved".as_slice(), b"key", b"deleted"] {
            layout::seed(&raw, "default", key, b"before adoption");
        }
        layout::seed(&raw, "other", b"key", b"second seed");
    } else if adopt {
        seed(
            &root.path(1),
            &[
                (b"preserved", b"before adoption"),
                (b"key", b"before adoption"),
                (b"deleted", b"before adoption"),
            ],
        );
    }
    let open = |server, added: Option<&ReplicaStatus>| {
        if server == 1 && !multiple_families {
            return DB::open_default(root.path(1)).unwrap();
        }
        let mut options = Options::default();
        options.create_if_missing(true);
        if let Some(s) = added {
            options
                .set_replication(s.learner_options(server).unwrap())
                .unwrap();
        }
        if multiple_families {
            options.set_masstree(cfg!(feature = "masstree-engine") && server == 2);
            DB::open_cf(&options, root.path(server), ["other"]).unwrap()
        } else {
            DB::open(&options, root.path(server)).unwrap()
        }
    };
    let founder = peer(1);
    let (id, group) = {
        let db = DB::open_cf(
            &founder_options(&founder),
            root.path(1),
            multiple_families.then_some("other"),
        )
        .unwrap();
        let status = db.replica_status().unwrap();
        assert_eq!(status.voters, [1]);
        assert_eq!(status.replica_id, Some(1));
        let group = status.group_id.unwrap();
        assert_ne!(group, 0);
        if !adopt {
            db.put(b"deleted", b"before delete").unwrap();
        }
        let tx = db.transaction();
        tx.put(b"key", b"retained").unwrap();
        tx.delete(b"deleted").unwrap();
        if multiple_families {
            let cf = db.cf_handle("other").unwrap();
            tx.put_cf(cf, b"key", b"overwritten").unwrap();
            tx.put_cf(cf, b"\0\xff", b"").unwrap();
        }
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        crash_handle(db);
        let db = open(1, None);
        db.put(b"key", b"newer").unwrap();
        crash_handle(db);
        (id, group)
    };
    let before = history(&root.path(1));
    assert!(
        before
            .rows
            .keys()
            .filter(|(cf, k, t)| cf == "default" && k == b"key" && *t != [0; 16])
            .count()
            >= 2
    );
    assert!(before
        .rows
        .iter()
        .any(|((_, k, _), v)| k == b"deleted" && v[28] == 0));
    for expected in [b"retained".as_slice(), b"newer"] {
        assert!(before.rows.iter().any(|((cf, key, _), value)| {
            cf == "default" && key == b"key" && &value[29..] == expected
        }));
    }
    assert!(before.outcomes.len() >= 2);
    assert_eq!(before.origin.as_ref().map(Vec::len), adopt.then_some(32));
    let first = open(1, None);
    let original = first.replica_status().unwrap();
    assert_eq!(original.group_id, Some(group));
    assert_eq!(original.peers, std::slice::from_ref(&founder));
    assert_eq!(original.checkpoint_index, 0);
    let view = first.snapshot();
    first.put(b"key", b"latest").unwrap();
    let stop = AtomicBool::new(false);
    let count = AtomicU64::new(0);
    let (second, third, two, three, last) = thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut n = 0u64;
            while !stop.load(Ordering::Acquire) {
                n += 1;
                if multiple_families {
                    let tx = first.transaction();
                    tx.put(b"stream", n.to_be_bytes()).unwrap();
                    let cf = first.cf_handle("other").unwrap();
                    if n.is_multiple_of(2) {
                        tx.put_cf(cf, b"key", n.to_be_bytes()).unwrap();
                    } else {
                        tx.delete_cf(cf, b"key").unwrap();
                    }
                    tx.commit().unwrap();
                } else {
                    first.put(b"stream", n.to_be_bytes()).unwrap();
                }
                count.store(n, Ordering::Release);
                // Leave time for the history and snapshot checks between writes.
                thread::sleep(Duration::from_millis(15));
            }
            n
        });
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) { self.0.store(true, Ordering::Release); }
        }
        let guard = Stop(&stop);
        let advance = |target| {
            let start = Instant::now();
            while count.load(Ordering::Acquire) < target {
                assert!(start.elapsed() < WAIT && !writer.is_finished(), "writer stalled: {:?}", first.replica_status());
                thread::sleep(Duration::from_millis(5));
            }
        };
        advance(1);
        let join_during_write = |id, membership: &ReplicaStatus| {
            let transfer = ImageTransfer::pause(group, id);
            let learner = open(id, Some(membership));
            let (cut, committed) =
                transfer.through_write(&first, membership.membership_index, || {
                    // One write may already have committed without updating count.
                    advance(count.load(Ordering::Acquire) + 2);
                    let waiting = learner.replica_status().unwrap();
                    assert!(
                        waiting.awaiting_snapshot && waiting.applied_index == 0,
                        "{waiting:?}"
                    );
                });
            caught_up(&first, &learner, cut);
            assert!(learner.replica_status().unwrap().applied_index >= committed);
            learner
        };
        let start = Instant::now();
        let two = add(&first, 2);
        eprintln!("in-place first add took {:?}, adopted={adopt}", start.elapsed());
        assert_eq!(two.term, original.term + 1);
        assert_eq!(two.checkpoint_index, 0);
        assert!(two.peers.iter().all(|p| !p.raft_address.is_empty() && !p.transaction_address.is_empty()));
        let second = join_during_write(2, &two);
        let promoted = promote(&first, 2);
        assert_eq!(promoted.voters, [1, 2]);
        assert!(promoted.checkpoint_index >= two.membership_index);
        advance(count.load(Ordering::Acquire) + 1);
        let three = add(&first, 3);
        assert!(three.checkpoint_index < three.membership_index);
        let third = join_during_write(3, &three);
        assert_eq!(promote(&first, 3).voters, [1, 2, 3]);
        advance(count.load(Ordering::Acquire) + 1);
        drop(guard);
        (second, third, two, three, writer.join().unwrap())
    });
    assert_eq!(
        first.history_status().unwrap().oldest_snapshot,
        Some(view.timestamp().unwrap())
    );
    assert_eq!(view.get(b"key").unwrap().unwrap(), b"newer");
    drop(view);
    drop(first);
    let elected = survivor(&second, &third);
    assert_eq!(elected.replica_status().unwrap().group_id, Some(group));
    assert_eq!(elected.get(b"stream").unwrap().unwrap(), last.to_be_bytes());
    assert_eq!(elected.get(b"key").unwrap().unwrap(), b"latest");
    assert_eq!(elected.get(b"deleted").unwrap(), None);
    assert_eq!(elected.get(b"preserved").unwrap(), adopt.then(|| b"before adoption".to_vec()));
    assert_eq!(elected.resolve(id).unwrap(), Outcome::Commit);
    if multiple_families {
        let cf = elected.cf_handle("other").unwrap();
        assert_eq!(
            elected.get_cf(cf, b"key").unwrap(),
            (last.is_multiple_of(2)).then(|| last.to_be_bytes().to_vec())
        );
        assert_eq!(elected.get_cf(cf, b"\0\xff").unwrap(), Some(vec![]));
    }
    elected.put(b"after", b"failover").unwrap();
    let committed = elected.check_authority(WAIT).unwrap().committed_index;
    drop((second, third));
    let learner_ids = [2, 3].map(|server| {
        let after = history(&root.path(server));
        assert_ne!(after.database, before.database);
        assert_eq!(after.origin, before.origin);
        for (version, value) in &before.rows {
            assert_eq!(
                after.rows.get(version),
                Some(value),
                "server {server}, row {version:?}"
            );
        }
        for (key, value) in &before.outcomes {
            assert_eq!(
                after.outcomes.get(key),
                Some(value),
                "server {server}, metadata key {key:?}"
            );
        }
        after.database
    });
    assert_ne!(learner_ids[0], learner_ids[1]);
    // Reopening the founding database by its original, local API must not
    // restore single-voter authority after the other voters go away.
    let isolated = open(1, None);
    let status = isolated.replica_status().unwrap();
    assert_eq!(status.group_id, Some(group));
    assert_eq!(status.peers[0], founder);
    assert_eq!(status.voters, [1, 2, 3]);
    assert!(!status.serving);
    assert!(isolated.check_authority(Duration::from_millis(250)).is_err());
    assert!(isolated.put(b"after", b"isolated").is_err());
    let reopened = [isolated, open(2, Some(&two)), open(3, Some(&three))];
    let start = Instant::now();
    for db in &reopened {
        loop {
            let s = db.replica_status().unwrap();
            assert_eq!(s.group_id, Some(group));
            if s.applied_index >= committed {
                assert_eq!(s.voters, [1, 2, 3]);
                break;
            }
            assert!(start.elapsed() < WAIT, "reopened replica behind: {s:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }
    drop(reopened);
    let complete = history(&root.path(1));
    assert_eq!(complete.database, before.database);
    assert_eq!(complete.origin, before.origin);
    // Verify every acknowledged write against the writer's sequence as well
    // as checking agreement between replicas. Both sides of a transaction
    // must carry the same complete CommitTime, including the authority term.
    let stream = complete
        .rows
        .iter()
        .filter(|((family, key, _), _)| family == "default" && key == b"stream");
    let mut seen = 0u64;
    for ((_, _, stamp), row) in stream {
        seen += 1;
        assert_ne!(*stamp, [0; 16]);
        assert_eq!(row[28], 1);
        assert_eq!(row[29..], seen.to_be_bytes());
        if multiple_families {
            let paired = &complete.rows[&("other".into(), b"key".to_vec(), *stamp)];
            assert_eq!(paired[..20], row[..20]);
            if seen.is_multiple_of(2) {
                assert_eq!(paired[28..], row[28..]);
            } else {
                assert_eq!(paired[28..], [0]);
            }
        }
    }
    assert_eq!(seen, last);
    assert!(complete
        .rows
        .iter()
        .any(|((_, k, _), v)| k == b"after" && &v[29..] == b"failover"));
    for (server, expected_id) in [2, 3].into_iter().zip(learner_ids) {
        let after = history(&root.path(server));
        assert_eq!(after.database, expected_id);
        assert_eq!(after.origin, complete.origin);
        assert_eq!(
            after.rows, complete.rows,
            "server {server}, all versions with full commit times"
        );
        assert_eq!(
            after.outcomes, complete.outcomes,
            "server {server}, all transaction results"
        );
        if multiple_families && server == 3 {
            check_rebuild(&root, &three, &after);
        }
    }
}

#[test]
fn singleton_grows_during_writes_and_survives_founder_loss() {
    grow(InitialRows::Empty);
}

#[test]
fn plain_open_keeps_live_limits_and_waits_for_each_promotion_during_growth_to_five() {
    use mako_rocksdb::PromotionLimits;

    let root = Directory::new();
    let mut options = Options::default();
    options.create_if_missing(true);
    let exact = PromotionLimits {
        max_entries: 0,
        ..Default::default()
    };
    options.set_promotion_limits(exact);
    // Seed only the addresses. Both opens testing promotion limits stay plain.
    let founder = peer(1);
    drop(DB::open(&founder_options(&founder), root.path(1)).unwrap());
    let first = DB::open(&options, root.path(1)).unwrap();
    let initial = first.replica_status().unwrap();
    assert_eq!(initial.peers, std::slice::from_ref(&founder));
    let group = initial.group_id.unwrap();
    assert_eq!(initial.promotion, Some(exact));
    assert_eq!(initial.membership_confirmed, 1);
    assert_eq!(
        initial.membership_confirmation_index,
        initial.membership_index
    );
    let live = PromotionLimits {
        max_entries: 4_000,
        max_bytes: 1 << 20,
    };
    first.set_promotion_limits(live).unwrap();
    let mut copies = Vec::new();
    let mut writes = 0_u64;
    let mut write = || {
        writes += 1;
        first.put(b"stream", writes.to_be_bytes()).unwrap();
    };
    for id in 2..=5 {
        thread::scope(|scope| {
            let adding = scope.spawn(|| add(&first, id));
            write();
            while !adding.is_finished() {
                write();
            }
            let added = adding.join().unwrap();
            assert_eq!(added.group_id, Some(group));
            assert_eq!(added.promotion, Some(live));
            assert_eq!(added.learners, [id]);
            assert!(added.learner_status[0].offline);
            // One call spans the missing peer, its mandatory first image and
            // the confirmation by a majority of the new voter set.
            let db = &first;
            let waiting = scope.spawn(move || {
                db.change_membership(
                    added.term,
                    added.membership_index,
                    MembershipChange::Promote(id),
                    WAIT,
                )
            });
            write();
            assert!(!waiting.is_finished());
            let path = root.path(id);
            let transfer = ImageTransfer::pause(group, id);
            let index = added.membership_index;
            let opening = scope.spawn(move || join(&added, &path, id));
            transfer.through_write(&first, index, || {
                write();
                assert!(!waiting.is_finished());
            });
            while !waiting.is_finished() {
                write();
            }
            let promoted = waiting.join().unwrap().unwrap();
            assert_eq!(promoted.voters, (1..=id).collect::<Vec<_>>());
            assert!(promoted.learners.is_empty() && promoted.learner_status.is_empty());
            assert!(promoted.membership_confirmed > promoted.voters.len() / 2);
            assert!(promoted.membership_confirmation_index >= promoted.membership_index);
            copies.push(opening.join().unwrap());
            write();
        });
    }
    let cut = first.check_authority(WAIT).unwrap().committed_index;
    let deadline = Instant::now() + WAIT;
    for copy in &copies {
        loop {
            let status = copy.replica_status().unwrap();
            assert_eq!(status.group_id, Some(group));
            if status.applied_index >= cut {
                assert_eq!(status.voters, [1, 2, 3, 4, 5]);
                break;
            }
            assert!(Instant::now() < deadline, "{status:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }
    assert_eq!(first.get(b"stream").unwrap().unwrap(), writes.to_be_bytes());
    drop(first);
    let reopened = DB::open(&options, root.path(1)).unwrap();
    let status = reopened.replica_status().unwrap();
    assert_eq!(status.group_id, Some(group));
    assert_eq!(status.voters, [1, 2, 3, 4, 5]);
    assert_eq!(status.peers[0], founder);
    assert_eq!(status.promotion, Some(exact));
}

#[test]
fn adopted_rows_grow_during_writes_and_survive_founder_loss() {
    grow(InitialRows::Adopt);
}

#[test]
fn every_version_and_commit_time_matches_after_growth_failover_and_reopen() {
    grow(InitialRows::AdoptTwoFamilies);
}

fn wait_for_automatic_cut(leader: &DB, others: &[&DB]) -> u64 {
    let through = leader.replica_status().unwrap().applied_index;
    let deadline = Instant::now() + WAIT;
    for db in std::iter::once(leader).chain(others.iter().copied()) {
        loop {
            let s = db.replica_status().unwrap();
            // A server whose entries were cut first installs an image. That is
            // the only reason to be unhealthy here, and it has to end in time.
            assert!(s.healthy || s.awaiting_snapshot, "{s:?}");
            assert!(s.checkpoint_error.is_none(), "{s:?}");
            if s.healthy && s.checkpoint_index >= through && !s.checkpointing {
                assert_eq!(s.checkpoint_bytes, 1);
                break;
            }
            assert!(Instant::now() < deadline, "automatic cut stalled at {s:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }
    through
}

fn truncate_through_head(leader: &DB, others: &[&DB]) -> u64 {
    leader.set_checkpoint_bytes(1).unwrap();
    let through = wait_for_automatic_cut(leader, others);
    leader.set_checkpoint_bytes(1 << 20).unwrap();
    through
}

fn session_founder(root: &Directory) -> (DB, String) {
    let address = peer(1).transaction_address;
    (open_session_founder(&root.path(1), &address, true), address)
}

fn open_session_founder(path: &Path, address: &str, create: bool) -> DB {
    open_founder_engine(path, address, None, create, false)
}

fn open_founder_engine(
    path: &Path,
    address: &str,
    raft: Option<&str>,
    create: bool,
    masstree: bool,
) -> DB {
    let mut config = serde_json::json!({
        "engine":{"kind":"rocksdb","directory":path,"masstree":masstree},
        "owner":0,"nodes":1,"listen":address,
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    });
    let directory = path.with_extension("mako").join("node");
    if let Some(raft) = raft {
        config["replication"] = serde_json::json!({
            "directory":directory,"create":create,"group":0,"id":1,"listen":raft,
            "peers":[{"id":1,"address":raft,"endpoint":address}]
        });
    } else {
        config["persistence"] = serde_json::json!({"directory":directory,"create":create});
    }
    let first = DB::open_config(serde_json::from_value(config).unwrap()).unwrap();
    first.wait_ready(WAIT).unwrap();
    first
}

fn gateway_target() -> mako_runtime::wire::Target {
    use mako_runtime::wire::{Access, TableKey, Target};
    Target {
        owner: 0,
        log_id: 1,
        access: Access {
            table: TableKey { table: 1, warehouse: 0 },
            route: None,
        },
    }
}

#[test]
fn gateway_with_one_old_seed_finds_a_leader_added_after_that_seed() {
    use mako_runtime::{gateway_client::GatewayClient, wire::ReplicaSet};
    let root = Directory::new();
    let first = DB::open_default(root.path(1)).unwrap();
    let two = add(&first, 2);
    let second = join(&two, &root.path(2), 2);
    caught_up(&first, &second, two.membership_index);
    promote(&first, 2);
    let three = add(&first, 3);
    let third = join(&three, &root.path(3), 3);
    caught_up(&first, &third, three.membership_index);
    promote(&first, 3);
    // The original voter is the only address this client has ever seen.
    // Removing it while online leaves it able to report the new directory.
    let status = first.check_authority(WAIT).unwrap();
    let seed = status
        .peers
        .iter()
        .find(|p| p.id == 1)
        .unwrap()
        .transaction_address
        .clone();
    let mut client = GatewayClient::connect(seed.clone(), Duration::from_secs(3)).unwrap();
    client
        .set_replicas(
            0,
            ReplicaSet {
                group: status.group_id.unwrap(),
                endpoints: vec![seed],
            },
        )
        .unwrap();
    let result = first.change_membership(
        status.term,
        status.membership_index,
        MembershipChange::Remove(1),
        WAIT,
    );
    if let Err(e) = result {
        assert_eq!(e.kind(), ErrorKind::Incomplete, "{e}");
    }
    let leader = survivor(&second, &third);
    assert_eq!(leader.replica_status().unwrap().voters, [2, 3]);
    client.put(gateway_target(), b"follow", b"voters").unwrap();
    assert_eq!(leader.get(b"follow").unwrap().unwrap(), b"voters");
}

#[test]
fn learner_and_isolated_leader_stop_reporting_healthy_after_contact_expires() {
    let root = Directory::new();
    let first = DB::open_default(root.path(1)).unwrap();
    let two = add(&first, 2);
    let second = join(&two, &root.path(2), 2);
    caught_up(&first, &second, two.membership_index);
    promote(&first, 2);
    let three = add(&first, 3);
    let third = join(&three, &root.path(3), 3);
    caught_up(&first, &third, three.membership_index);
    first.check_authority(WAIT).unwrap();
    let mut watch = first.watch_replica().unwrap();
    assert!(watch.current().serving);
    drop(second);
    let end = Instant::now() + Duration::from_secs(15);
    while watch.current().healthy && Instant::now() < end {
        watch.wait_for_change(Duration::from_millis(250)).unwrap();
    }
    let leader = first.replica_status().unwrap();
    assert!(
        !leader.healthy && !leader.serving && !first.ready(),
        "{leader:?}"
    );
    assert!(
        leader
            .stalled
            .as_deref()
            .is_some_and(|s| s.contains("majority")),
        "{leader:?}"
    );
    assert!(
        leader.contact_age_ms.is_some_and(|ms| ms >= 9_000),
        "{leader:?}"
    );
    assert!(third.replica_status().unwrap().healthy);
    // A learner's own traffic cannot count towards a voter majority.
    drop(first);
    let end = Instant::now() + Duration::from_secs(15);
    let mut watch = third.watch_replica().unwrap();
    while watch.current().healthy && Instant::now() < end {
        watch.wait_for_change(Duration::from_millis(250)).unwrap();
    }
    let learner = third.replica_status().unwrap();
    assert!(
        !learner.healthy && !learner.serving && !third.ready(),
        "{learner:?}"
    );
    assert!(
        learner
            .stalled
            .as_deref()
            .is_some_and(|s| s.contains("leader")),
        "{learner:?}"
    );
    assert!(
        learner.contact_age_ms.is_some_and(|ms| ms >= 9_000),
        "{learner:?}"
    );
}

#[test]
fn invalid_membership_is_final_on_the_first_and_subsequent_adds() {
    let root = Directory::new();
    let db = DB::open_default(root.path(1)).unwrap();
    let reject = |change, reason: &str| {
        let s = db.check_authority(WAIT).unwrap();
        let error = db
            .change_membership(s.term, s.membership_index, change, WAIT)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidArgument, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(
            db.replica_status().unwrap().membership_index,
            s.membership_index
        );
    };
    reject(MembershipChange::AddPeer(peer(1)), "ID");
    let two = add(&db, 2);
    reject(MembershipChange::AddPeer(peer(2)), "ID");
    reject(MembershipChange::Promote(3), "learner");
    reject(MembershipChange::Remove(1), "voter");
    let mut duplicate = peer(3);
    duplicate.raft_address = two.peers[1].transaction_address.clone();
    reject(MembershipChange::AddPeer(duplicate.clone()), "address");
    duplicate.raft_address = duplicate.raft_address.replace(':', ":00000");
    reject(
        MembershipChange::AddPeer(duplicate),
        &two.peers[1].transaction_address,
    );
    db.change_membership(
        two.term,
        two.membership_index,
        MembershipChange::Remove(2),
        WAIT,
    )
    .unwrap();
    reject(MembershipChange::AddPeer(peer(2)), "removed");
    let mut reused = two.peers[1].clone();
    reused.id = 3;
    let s = db.check_authority(WAIT).unwrap();
    let added = db
        .change_membership(
            s.term,
            s.membership_index,
            MembershipChange::AddPeer(reused),
            WAIT,
        )
        .unwrap();
    assert_eq!(added.learners, [3]);
    assert_eq!(added.removed, [2]);
}

#[test]
fn open_sessions_follow_the_direct_log_to_an_empty_server() {
    use mako_runtime::{gateway_client::GatewayClient, rpc::Network, wire::ErrorCode};
    let root = Directory::new();
    let (first, address) = session_founder(&root);
    let group = first.replica_status().unwrap().group_id;
    let target = gateway_target;
    let mut api = GatewayClient::connect(address.clone(), WAIT).unwrap();
    let key = api.session_id().unwrap();
    api.put(target(), b"first", b"one").unwrap();
    assert!(api.insert(target(), b"saved", b"two").unwrap());
    let tx = first.transaction();
    tx.put(b"embedded", b"before switch").unwrap();
    let recorded = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    let mut other = GatewayClient::connect(address, WAIT).unwrap();
    let retired = other.session_id().unwrap();
    assert!(retired.id > recorded.incarnation && recorded.incarnation > key.id);
    other.close().unwrap();
    // There is no retained entry for any of these sessions at handoff.
    let direct_cut = truncate_through_head(&first, &[]);
    assert!(sto_core::protocol::sessions::issued_id(direct_cut).unwrap() > retired.id);
    let two = add(&first, 2);
    let second = join(&two, &root.path(2), 2);
    caught_up(&first, &second, two.membership_index);
    assert_eq!(promote(&first, 2).voters, [1, 2]);
    // The embedded number was issued on the direct path. Continue that
    // session in the new term before the founder loses its last reply.
    let tx = first.transaction();
    tx.put(b"embedded", b"after switch").unwrap();
    let pending = tx.transaction_id().unwrap();
    assert_eq!(pending.incarnation, recorded.incarnation);
    assert_eq!(pending.token, recorded.token);
    assert_eq!(pending.attempt, recorded.attempt + 1);
    tx.commit().unwrap();
    let raft_cut = truncate_through_head(&first, &[&second]);
    assert!(raft_cut > direct_cut);
    let three = add(&first, 3);
    let third = join(&three, &root.path(3), 3);
    caught_up(&first, &third, three.membership_index);
    assert_eq!(promote(&first, 3).voters, [1, 2, 3]);
    drop((api, other));
    crash_handle(first);
    let start = Instant::now();
    let elected = loop {
        if let Some(db) = [&second, &third]
            .into_iter()
            .find(|db| db.ready() && db.check_authority(Duration::from_millis(500)).is_ok())
        {
            break db;
        }
        assert!(start.elapsed() < WAIT, "no new leader");
        thread::sleep(Duration::from_millis(20));
    };
    let status = elected.replica_status().unwrap();
    assert_eq!(status.group_id, group);
    assert!(status.checkpoint_index >= two.membership_index);
    assert!(status.checkpoint_index >= raft_cut);
    assert_eq!(status.checkpoint_bytes, 1 << 20);
    // Start with only the surviving follower. It knows the new leader and
    // the current addresses even though it cannot serve the request itself.
    let follower = status
        .peers
        .iter()
        .find(|p| p.id != 1 && Some(p.id) != status.replica_id)
        .unwrap()
        .transaction_address
        .clone();
    let wire = Network::default()
        .call(&follower, mako_runtime::wire::Message::ReplicaStatus, WAIT)
        .unwrap();
    let mako_runtime::wire::Reply::ReplicaStatus(observed) = wire else {
        panic!("{wire:?}")
    };
    assert_eq!(observed.leader_id, status.replica_id);
    assert_eq!(
        observed.endpoints,
        status
            .peers
            .iter()
            .map(|p| p.transaction_address.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        observed.leader_endpoint,
        status
            .peers
            .iter()
            .find(|p| Some(p.id) == status.replica_id)
            .map(|p| p.transaction_address.clone())
    );
    let mut old = GatewayClient::connect(follower.clone(), WAIT).unwrap();
    old.set_replicas(
        0,
        mako_runtime::wire::ReplicaSet {
            group: group.unwrap(),
            endpoints: vec![follower],
        },
    )
    .unwrap();
    assert_eq!(
        old.get(target(), b"saved").unwrap().as_deref(),
        Some(b"two".as_slice())
    );
    assert_eq!(
        elected.resolve(recorded).unwrap_err().kind(),
        ErrorKind::OldNumber
    );
    assert_eq!(elected.resolve(pending).unwrap(), Outcome::Commit);
    assert_eq!(elected.get(b"embedded").unwrap().unwrap(), b"after switch");
    let endpoint = status
        .peers
        .iter()
        .find(|p| Some(p.id) == status.replica_id)
        .unwrap()
        .transaction_address
        .clone();
    let resume = |key, n| {
        GatewayClient::with_identity(
            std::sync::Arc::new(Network::default()),
            endpoint.clone(),
            key,
            n,
            WAIT,
        )
        .unwrap()
    };
    let mut wrong = key;
    wrong.token[0] ^= 1;
    assert_eq!(
        resume(wrong, 2).session_id().unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert_eq!(
        resume(retired, 1).session_id().unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert_eq!(
        resume(key, 1).session_id().unwrap_err().code,
        ErrorCode::OldNumber
    );
    let mut resumed = resume(key, 2);
    // Executing the insert a second time would return false.
    assert!(resumed.insert(target(), b"saved", b"two").unwrap());
    assert!(resumed.insert(target(), b"new", b"three").unwrap());
    assert!(resume(key, 3).insert(target(), b"new", b"three").unwrap());
    assert_eq!(
        resume(key, 2).session_id().unwrap_err().code,
        ErrorCode::OldNumber
    );
    let mut fresh = GatewayClient::connect(endpoint, WAIT).unwrap();
    assert!(fresh.session_id().unwrap().id > retired.id);
    assert_eq!(fresh.get(target(), b"first").unwrap().unwrap(), b"one");
}

#[test]
fn a_numbered_insert_survives_continuous_cuts_and_both_promotions() {
    use mako_runtime::{gateway_client::GatewayClient, rpc::Network};

    let root = Directory::new();
    let (first, address) = session_founder(&root);
    let group = first.replica_status().unwrap().group_id.unwrap();
    first.set_checkpoint_bytes(1).unwrap();
    let mut client = GatewayClient::connect(address.clone(), WAIT).unwrap();
    let mut writer = GatewayClient::connect(address, WAIT).unwrap();
    let (key, number) = client.request_id().unwrap();
    let writer_key = writer.session_id().unwrap();
    assert_ne!(key.id, writer_key.id);
    assert!(client
        .insert(gateway_target(), b"once", b"original")
        .unwrap());
    // Do not acknowledge the insert. The other client overwrites its row.
    writer
        .put(gateway_target(), b"once", b"replacement")
        .unwrap();

    let write = |value| {
        let tx = first.transaction();
        tx.put(b"embedded", [value]).unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        id
    };
    let initial = write(1);
    let mut last = initial;
    let mut through = wait_for_automatic_cut(&first, &[]);
    let mut copies = Vec::new();
    for node in 2..=3 {
        let added = add(&first, node);
        assert_eq!(added.group_id, Some(group));
        assert_eq!(added.checkpoint_bytes, 1);
        thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                first.change_membership(
                    added.term,
                    added.membership_index,
                    MembershipChange::Promote(node),
                    WAIT,
                )
            });
            // Keep both numbered sessions writing while the learner is absent,
            // then while it installs its snapshot and copies the moving tail.
            write(node as u8);
            writer
                .put(gateway_target(), b"stream", &node.to_be_bytes())
                .unwrap();
            assert!(!waiting.is_finished());
            let transfer = ImageTransfer::pause(group, node);
            let opening = scope.spawn(|| join(&added, &root.path(node), node));
            transfer.through_write(&first, added.membership_index, || {
                write(node as u8);
                assert!(!waiting.is_finished());
                thread::sleep(Duration::from_millis(15));
            });
            while !waiting.is_finished() {
                write(node as u8);
                thread::sleep(Duration::from_millis(15));
            }
            let promoted = waiting.join().unwrap().unwrap();
            assert_eq!(promoted.voters, (1..=node).collect::<Vec<_>>());
            assert!(promoted.membership_confirmed > promoted.voters.len() / 2);
            copies.push(opening.join().unwrap());
        });
        assert_eq!(writer.session_id().unwrap(), writer_key);
        last = write(node as u8);
        assert_eq!(last.incarnation, initial.incarnation);
        assert_eq!(last.token, initial.token);
        assert!(last.attempt > initial.attempt);
        let cut = wait_for_automatic_cut(&first, &copies.iter().collect::<Vec<_>>());
        assert!(cut > through && cut > added.membership_index);
        through = cut;
    }

    crash_handle(first);
    let elected = survivor(&copies[0], &copies[1]);
    let status = elected.check_authority(WAIT).unwrap();
    assert_eq!(status.group_id, Some(group));
    assert_eq!(status.checkpoint_bytes, 1);
    assert!(status.checkpoint_index >= through);
    assert_eq!(elected.resolve(last).unwrap(), Outcome::Commit);
    assert_eq!(elected.get(b"embedded").unwrap(), Some(vec![3]));
    let endpoint = &status
        .peers
        .iter()
        .find(|p| Some(p.id) == status.replica_id)
        .unwrap()
        .transaction_address;
    let mut retry = GatewayClient::with_identity(
        std::sync::Arc::new(Network::default()),
        endpoint.clone(),
        key,
        number,
        WAIT,
    )
    .unwrap();
    // A re-execution would return false. The saved response is true, and
    // the newer row and the other session's last write must both survive.
    assert!(retry
        .insert(gateway_target(), b"once", b"original")
        .unwrap());
    assert_eq!(retry.request_id().unwrap(), (key, number + 1));
    assert_eq!(elected.get(b"once").unwrap().unwrap(), b"replacement");
    assert_eq!(elected.get(b"stream").unwrap().unwrap(), 3u16.to_be_bytes());
    assert!(retry
        .insert(gateway_target(), b"after", b"new leader")
        .unwrap());
    assert!(wait_for_automatic_cut(elected, &[]) > through);
}

#[test]
fn handoff_waits_for_existing_transactions_and_respects_deadlines() {
    let root = Directory::new();
    let db = DB::open_default(root.path(1)).unwrap();
    let s = db.replica_status().unwrap();
    let tx = db.transaction();
    tx.put(b"held", b"committed before switch").unwrap();
    let p = peer(2);
    let result = db.change_membership(s.term, s.membership_index,
        MembershipChange::AddPeer(p.clone()), Duration::from_millis(25));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(db.replica_status().unwrap().membership_index, 0);
    let status = thread::scope(|scope| {
        let (send, recv) = std::sync::mpsc::channel();
        let db = &db;
        let task = scope.spawn(move || {
            send.send(()).unwrap();
            db.change_membership(s.term, 0, MembershipChange::AddPeer(p), WAIT)
        });
        recv.recv().unwrap();
        thread::sleep(Duration::from_millis(40));
        assert!(!task.is_finished(), "first add overtook a live transaction");
        // Work that arrives during the change waits for it and then succeeds.
        let arrival = scope.spawn(move || db.put(b"arrived", b"during switch"));
        thread::sleep(Duration::from_millis(40));
        assert!(!arrival.is_finished(), "a new transaction entered during the drain");
        assert_eq!(db.check_authority(WAIT).unwrap_err().kind(), ErrorKind::Busy);
        tx.commit().unwrap();
        arrival.join().unwrap().unwrap();
        task.join().unwrap().unwrap()
    });
    assert_eq!(status.learners, [2]);
    assert_eq!(db.get(b"held").unwrap().unwrap(), b"committed before switch");
    assert_eq!(db.get(b"arrived").unwrap().unwrap(), b"during switch");
    assert!(db.change_membership(s.term, 0, MembershipChange::AddPeer(peer(3)), WAIT).is_err());
    assert_eq!(db.replica_status().unwrap().learners, [2]);
}

#[test]
fn a_waiter_during_the_first_add_counts_toward_the_transaction_limit() {
    let root = Directory::new();
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_max_transactions(2);
    let db = DB::open(&options, root.path(1)).unwrap();
    let s = db.replica_status().unwrap();
    let held = db.transaction();
    held.put(b"held", b"open").unwrap();
    thread::scope(|scope| {
        let db = &db;
        let add = scope.spawn(move || {
            db.change_membership(
                s.term,
                s.membership_index,
                MembershipChange::AddPeer(peer(2)),
                WAIT,
            )
        });
        let start = Instant::now();
        loop {
            if let Err(error) = db.check_authority(WAIT) {
                assert_eq!(error.kind(), ErrorKind::Busy);
                break;
            }
            assert!(start.elapsed() < WAIT, "first add did not start draining");
            thread::sleep(Duration::from_millis(1));
        }
        // The held transaction leaves exactly one slot for new arrivals.
        // One waits for the switch. The other must return before the drain.
        let (send, receive) = std::sync::mpsc::channel();
        let arrivals = [b"one", b"two"].map(|key| {
            let send = send.clone();
            scope.spawn(move || send.send(db.put(key, b"waiting")).unwrap())
        });
        drop(send);
        let early = receive.recv_timeout(Duration::from_secs(2));
        let still_waiting = receive.try_recv();
        held.commit().unwrap();
        for arrival in arrivals {
            arrival.join().unwrap();
        }
        assert_eq!(
            early
                .expect("both arrivals waited past the limit")
                .unwrap_err()
                .kind(),
            ErrorKind::Busy
        );
        assert!(matches!(
            still_waiting,
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        receive.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(add.join().unwrap().unwrap().learners, [2]);
    });
}

#[test]
fn wrong_group_and_nonempty_learner_cannot_acquire_the_log() {
    let root = Directory::new();
    let db = DB::open_default(root.path(1)).unwrap();
    db.put(b"authoritative", b"first").unwrap();
    let s = add(&db, 2);
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_replication(s.learner_options(2).unwrap()).unwrap();
    {
        let seeded = rocksdb::DB::open_default(root.path(2)).unwrap();
        seeded.put(b"foreign", b"rows").unwrap();
    }
    assert!(DB::open(&options, root.path(2)).is_err());
    assert!(!root.path(2).with_extension("mako").exists());
    assert_eq!(rocksdb::DB::open_default(root.path(2)).unwrap().get(b"foreign").unwrap().unwrap(), b"rows");
    // The refusal must also apply to a valid Mako seed, independently of the
    // comparator check that rejects a plain database.
    seed(&root.path(5), &[(b"foreign", b"rows")]);
    let refusal = DB::open(&options, root.path(5)).err().unwrap();
    assert!(
        refusal
            .to_string()
            .contains("new learner must start in an empty directory"),
        "{refusal}"
    );
    assert!(!root.path(5).with_extension("mako").exists());
    // A configured node can bypass the embedded API's seed check. It must
    // leave the valid native source and its parent untouched too.
    let voter = s.peers.iter().find(|p| p.id == 1).unwrap();
    let me = s.peers.iter().find(|p| p.id == 2).unwrap();
    let config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.path(5)},
        "replication":{"directory":root.path(6),"group":s.group_id.unwrap(),"id":2,
            "listen":me.raft_address,"create":true,
            "peers":[{"id":1,"address":voter.raft_address,"endpoint":voter.transaction_address}]},
        "owner":0,"nodes":1,"listen":me.transaction_address,
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    let error = mako_runtime::node::RunningNode::start(config)
        .err()
        .unwrap();
    assert!(error.message.contains("new learner"), "{error}");
    assert!(!root.path(5).with_extension("mako").exists());
    assert!(!root.path(6).exists());
    assert_eq!(
        layout::get(&layout::reopen(&root.path(5), true), "default", b"foreign").unwrap(),
        b"rows"
    );
    let mut other = s.learner_options(2).unwrap();
    other.group_id = if other.group_id == 1 { 2 } else { 1 };
    let mut wrong = Options::default();
    wrong.create_if_missing(true);
    wrong.set_replication(other).unwrap();
    let foreign = DB::open(&wrong, root.path(3)).unwrap();
    let start = Instant::now();
    loop {
        let source = db.replica_status().unwrap();
        let rejected = foreign.replica_status().unwrap();
        assert!(!rejected.healthy && rejected.awaiting_snapshot && !rejected.serving);
        assert_eq!((rejected.applied_index, rejected.committed_index, rejected.term), (0, 0, 0));
        if rejected.stalled.as_deref().is_some_and(|e| e.contains("wrong Raft group"))
            && source.peer_errors.get(&2).is_some_and(|e| e.contains("wrong Raft group"))
        {
            break;
        }
        assert!(start.elapsed() < WAIT, "source {source:?}, receiver {rejected:?}");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(foreign.put(b"key", b"unauthorized").is_err());
    drop(foreign);
    assert!(DB::open(&options, root.path(3)).is_err());
    let fresh = DB::open(&options, root.path(4)).unwrap();
    caught_up(&db, &fresh, s.membership_index);
    assert_eq!(fresh.replica_status().unwrap().group_id, s.group_id);
}

fn singleton_checkpoint(root: &Directory, path: &Path) -> u64 {
    let config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":path},
        "persistence":{"directory":root.0.join("db-1.mako/node")},
        "owner":0,"nodes":1,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    let node = mako_runtime::node::RunningNode::start(config).unwrap();
    node.store.log.checkpoint().unwrap().0
}

#[test]
fn checkpoint_defaults_follow_the_driver_and_explicit_choices_follow_the_database() {
    const LOCAL: u64 = 2 << 30;
    const RAFT: u64 = 256 << 20;
    for chosen in [None, Some(LOCAL), Some(RAFT)] {
        let root = Directory::new();
        let path = root.path(1);
        {
            let db = DB::open_default(&path).unwrap();
            assert_eq!(db.replica_status().unwrap().checkpoint_bytes, LOCAL);
            db.put(b"before", b"cut").unwrap();
        }
        let first_cut = singleton_checkpoint(&root, &path);
        let mut options = Options::default();
        if chosen == Some(LOCAL) {
            // An explicit open-time choice equal to today's default must
            // still be replicated after the setting itself is trimmed.
            options.set_checkpoint_bytes(LOCAL).unwrap();
        }
        {
            let db = DB::open(&options, &path).unwrap();
            let s = db.replica_status().unwrap();
            assert_eq!(s.checkpoint_index, first_cut);
            assert_eq!(s.checkpoint_bytes, LOCAL);
            if chosen == Some(RAFT) {
                db.set_checkpoint_bytes(RAFT).unwrap();
            }
            db.put(b"after", b"cut").unwrap();
        }
        let cut = singleton_checkpoint(&root, &path);
        assert!(cut > first_cut);
        let first = DB::open_default(&path).unwrap();
        let status = first.replica_status().unwrap();
        assert_eq!(status.checkpoint_bytes, chosen.unwrap_or(LOCAL));
        assert_eq!(status.hard_log_limit_bytes, 2 * chosen.unwrap_or(LOCAL));
        assert_eq!(status.checkpoint_index, cut);
        let added = add(&first, 2);
        assert_eq!(added.checkpoint_bytes, chosen.unwrap_or(RAFT));
        assert_eq!(added.hard_log_limit_bytes, 2 * chosen.unwrap_or(RAFT));
        let second = join(&added, &root.path(2), 2);
        caught_up(&first, &second, added.membership_index);
        assert_eq!(second.replica_status().unwrap().checkpoint_bytes, chosen.unwrap_or(RAFT));
        assert_eq!(first.get(b"before").unwrap().unwrap(), b"cut");
        assert_eq!(first.get(b"after").unwrap().unwrap(), b"cut");
    }
}

#[test]
fn first_learner_waits_for_a_historical_read_already_in_progress() {
    use std::sync::{mpsc, Arc, Mutex};
    let root = Directory::new();
    let db = DB::open_default(root.path(1)).unwrap();
    db.put(b"key", b"before").unwrap();
    let before = db.replica_status().unwrap();
    let (entered, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let reader = db.with_transaction_admission(Arc::new(move |term| {
        entered.send(term).unwrap();
        wait.lock().unwrap().recv_timeout(WAIT).unwrap();
        Ok(())
    }));
    let view = reader.snapshot();
    let at = view.timestamp().unwrap();
    db.put(b"key", b"after").unwrap();
    thread::scope(|scope| {
        let body = scope.spawn(|| view.get(b"key"));
        // The worker has captured its immutable permit. Releasing cleanup
        // admission must not allow the handoff to change that authority.
        assert_eq!(ready.recv_timeout(WAIT).unwrap(), Some(before.term));
        let change = db.change_membership(
            before.term,
            before.membership_index,
            MembershipChange::AddPeer(peer(2)),
            Duration::from_millis(250),
        );
        release.send(()).unwrap();
        let result = body.join().unwrap();
        assert_eq!(change.unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(result.unwrap().unwrap(), b"before");
    });
    assert_eq!(
        db.replica_status().unwrap().membership_index,
        before.membership_index
    );
    add(&db, 2);
    assert_eq!(view.timestamp().unwrap(), at);
}

#[test]
fn first_learner_preserves_snapshots_at_exact_checkpoint_tip() {
    first_learner_at_tip(false);
}

#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_handoff_preserves_snapshots_at_exact_checkpoint_tip() {
    first_learner_at_tip(true);
}

fn first_learner_at_tip(masstree: bool) {
    use mako_rocksdb::{HistoryWindow, ReadOptions};
    let root = Directory::new();
    let path = root.path(1);
    {
        let db = DB::open_default(&path).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        db.put(b"key", b"before").unwrap();
    }
    let cut = singleton_checkpoint(&root, &path);
    let mut reopen = Options::default();
    reopen.set_masstree(masstree);
    let db = DB::open(&reopen, &path).unwrap();
    let before = db.replica_status().unwrap();
    assert_eq!(before.applied_index, cut);
    assert_eq!(before.checkpoint_index, cut);
    let view = db.snapshot();
    let time = view.timestamp().unwrap();
    let mut options = ReadOptions::default();
    options.set_snapshot(&view);
    assert_eq!(db.history_status().unwrap().oldest_snapshot, Some(time));
    let added = add(&db, 2);
    assert_eq!(added.membership_index, cut + 1);
    assert_eq!(view.timestamp().unwrap(), time);
    assert_eq!(db.history_status().unwrap().oldest_snapshot, Some(time));
    drop(view);
    db.put(b"key", b"after").unwrap();
    assert_eq!(db.get_opt(b"key", &options).unwrap().unwrap(), b"before");
    db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let status = db.history_status().unwrap();
        assert_eq!(status.oldest_snapshot, Some(time));
        assert!(status.cutoff <= time);
        if status.cutoff == time {
            break;
        }
        assert!(Instant::now() < deadline, "{status:?}");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(db.get_opt(b"key", &options).unwrap().unwrap(), b"before");
    drop(options);
    while db.history_status().unwrap().cutoff <= time {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"after");
}

#[test]
fn a_trimmed_singleton_can_grow_and_cannot_revert_to_direct_after_removal() {
    let root = Directory::new();
    let path = root.path(1);
    let (id, expired, floor) = {
        let db = DB::open(&founder_options(&peer(1)), &path).unwrap();
        db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        db.put(b"key", b"old").unwrap();
        db.put(b"removed", b"old").unwrap();
        let expired = db.snapshot().timestamp().unwrap();
        let tx = db.transaction();
        tx.put(b"key", b"pre-trim").unwrap();
        tx.delete(b"removed").unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        db.set_history_window(mako_rocksdb::HistoryWindow::Seconds(0))
            .unwrap();
        let deadline = Instant::now() + WAIT;
        while db.history_status().unwrap().cutoff <= expired {
            assert!(Instant::now() < deadline, "history did not advance");
            thread::sleep(Duration::from_millis(20));
        }
        db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        let cutoff = db.history_status().unwrap().cutoff;
        crash_handle(db);
        (id, expired, cutoff)
    };
    let verify = |db: &DB| {
        let status = db.history_status().unwrap();
        assert_eq!(status.cutoff, floor);
        assert_eq!(status.window, mako_rocksdb::HistoryWindow::KeepAll);
        assert!(matches!(db.snapshot_at(expired), Err(e) if e.kind() == ErrorKind::SnapshotTooOld));
    };
    // Use the normal checkpoint API on the stopped singleton.
    let cut = singleton_checkpoint(&root, &path);
    assert!(cut > 0);
    let first = DB::open_default(&path).unwrap();
    assert_eq!(first.replica_status().unwrap().checkpoint_index, cut);
    verify(&first);
    assert_eq!(
        first
            .snapshot_at(floor)
            .unwrap()
            .get(b"key")
            .unwrap()
            .unwrap(),
        b"pre-trim"
    );
    assert_eq!(
        first.snapshot_at(floor).unwrap().get(b"removed").unwrap(),
        None
    );
    first.put(b"suffix", b"post-trim").unwrap();
    let s = add(&first, 2);
    assert!(s.membership_index > cut);
    assert_eq!(s.checkpoint_index, cut);
    let second = join(&s, &root.path(2), 2);
    caught_up(&first, &second, s.membership_index);
    verify(&second);
    drop(second);
    let second = join(&s, &root.path(2), 2);
    caught_up(&first, &second, s.membership_index);
    verify(&second);
    let removed = first.change_membership(s.term, s.membership_index, MembershipChange::Remove(2), WAIT).unwrap();
    assert_eq!(removed.voters, [1]);
    assert_eq!(removed.removed, [2]);
    drop((first, second));
    let reopened = DB::open_default(&path).unwrap();
    reopened.wait_ready(WAIT).unwrap();
    let after = reopened.replica_status().unwrap();
    assert_eq!(after.group_id, removed.group_id);
    assert_eq!(after.peers, removed.peers);
    assert!(after.term > removed.term, "a real election is required after removal");
    assert_eq!(after.membership_index, removed.membership_index);
    assert_eq!(after.removed, [2]);
    verify(&reopened);
    assert_eq!(reopened.get(b"key").unwrap().unwrap(), b"pre-trim");
    assert_eq!(reopened.get(b"suffix").unwrap().unwrap(), b"post-trim");
    assert_eq!(reopened.resolve(id).unwrap(), Outcome::Commit);
    assert!(reopened.change_membership(after.term, after.membership_index,
        MembershipChange::AddPeer(peer(2)), WAIT).is_err());
    assert_eq!(reopened.replica_status().unwrap().membership_index, after.membership_index);
    // The direct driver is gone but there is still just one voter. Expire
    // the abandoned session without another transaction or resolution call.
    let mut limits = reopened.session_limits().unwrap();
    limits.idle_ms = 1;
    let at = reopened.replica_status().unwrap().applied_index;
    reopened.set_session_limits(limits).unwrap();
    let deadline = Instant::now() + WAIT;
    while reopened.replica_status().unwrap().applied_index < at + 2 {
        assert!(Instant::now() < deadline, "one-voter Raft expiry stalled");
        thread::sleep(Duration::from_millis(20));
    }
    while reopened.resolve(id).is_ok() {
        assert!(Instant::now() < deadline, "old result still visible");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        reopened.resolve(id).unwrap_err().kind(),
        ErrorKind::SessionExpired
    );
}

#[test]
fn a_shared_journal_learner_needs_an_image_of_the_same_catalog() {
    use mako_runtime::{
        node::group::{Member, RunningGroup, StoragePlacement},
        replication::ReplicaChange,
    };
    let root = Directory::new();
    let owner = peer(1);
    let learner = peer(2);
    let start = |path: PathBuf, me: &ReplicaPeer, create: bool, other: u64, group: u64| {
        let members = [7, other].into_iter().map(|id| Member {
            id,
            config: serde_json::from_value(serde_json::json!({
                "engine":{"kind":"rocksdb","directory":path.join("databases").join(id.to_string())},
                "replication":{"directory":path,"group":group,"id":me.id,"create":create,
                    "listen":me.raft_address,
                    "peers":[{"id":owner.id,"address":owner.raft_address,"endpoint":owner.transaction_address}]},
                "owner":0,"nodes":1,"listen":me.transaction_address,
                "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
            })).unwrap(),
            placement: StoragePlacement::Local,
        }).collect();
        RunningGroup::start(members, StoragePlacement::Local).unwrap()
    };
    let first = start(root.path(1), &owner, true, 9, 9871);
    let h = first.handle(7).unwrap();
    let now = Instant::now();
    while !first.ready() {
        assert!(now.elapsed() < WAIT, "{:?}", h.raft_status());
        thread::sleep(Duration::from_millis(20));
    }
    let group = h.raft_status().unwrap().group;
    assert_ne!(group, 9871);
    let empty = start(root.path(2), &learner, true, 9, group);
    assert!(empty.handle(9).unwrap().raft_status().unwrap().awaiting_snapshot);
    // The status that remote tools read gives the reason too.
    let remote = empty.handle(9).unwrap().store.log.replica_status(0);
    assert!(!remote.healthy && remote.stalled.is_some_and(|e| e.contains("full snapshot")));
    drop(empty);
    let s = h.raft_status().unwrap();
    h.change_embedded_membership(s.term, s.membership.index, ReplicaChange::AddLearner {
        id: learner.id, raft: learner.raft_address.clone(), endpoint: learner.transaction_address.clone(),
    }, WAIT).unwrap();
    let index = h.raft_status().unwrap().membership.index;
    assert!(index > 0);

    let wrong = start(root.path(3), &learner, true, 10, group);
    let now = Instant::now();
    loop {
        let s = wrong.handle(7).unwrap().raft_status().unwrap();
        assert!(s.awaiting_snapshot && s.applied.index == 0 && s.committed.index == 0, "{s:?}");
        if s.failure.as_deref().is_some_and(|e| e.contains("catalog")) {
            break;
        }
        assert!(now.elapsed() < WAIT, "{s:?}");
        thread::sleep(Duration::from_millis(20));
    }
    drop(wrong);
    for _ in 0..2 {
        let second = start(root.path(2), &learner, false, 9, group);
        let now = Instant::now();
        loop {
            let s = second.handle(9).unwrap().raft_status().unwrap();
            assert!(s.failure.is_none(), "{s:?}");
            if !s.awaiting_snapshot && s.applied.index >= index {
                assert!(s.checkpoint.index >= index);
                assert_eq!(s.membership, h.raft_status().unwrap().membership);
                break;
            }
            assert!(now.elapsed() < WAIT, "{s:?}, source {:?}", h.raft_status());
            thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_database_created_without_addresses_can_name_them_before_its_first_learner() {
    let root = Directory::new();
    let path = root.path(1);
    let (id, group) = {
        let db = DB::open_default(&path).unwrap();
        let tx = db.transaction();
        tx.put(b"key", b"before addresses").unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        let group = db.replica_status().unwrap().group_id;
        crash_handle(db);
        (id, group)
    };
    let me = peer(1);
    let open = |label| {
        let mut options = Options::default();
        options.set_replication(mako_rocksdb::ReplicationOptions {
            group_id: label, replica_id: 1, initial_voters: vec![1], peers: vec![me.clone()],
        }).unwrap();
        DB::open(&options, &path).unwrap()
    };
    let first = open(123);
    let before = first.replica_status().unwrap();
    assert_eq!((before.group_id, &before.peers), (group, &vec![me.clone()]));
    assert!(before.serving && before.term == 2 && before.membership_index > 0, "{before:?}");
    let added = add(&first, 2);
    assert_eq!(added.group_id, group);
    assert_eq!(added.peers[0], me);
    let second = join(&added, &root.path(2), 2);
    caught_up(&first, &second, added.membership_index);
    drop((first, second));
    // The committed directory now supplies both addresses to either way of opening.
    for explicit in [false, true] {
        let reopened = if explicit { open(456) } else { DB::open_default(&path).unwrap() };
        reopened.wait_ready(WAIT).unwrap();
        let s = reopened.replica_status().unwrap();
        assert_eq!((s.group_id, &s.peers), (group, &added.peers));
        assert_eq!(reopened.get(b"key").unwrap().unwrap(), b"before addresses");
        assert_eq!(reopened.resolve(id).unwrap(), Outcome::Commit);
    }
}

fn try_open_as(path: &Path, group_id: u64, id: u16, voter: u16, peers: &[ReplicaPeer]) -> mako_rocksdb::Result<DB> {
    let mut options = Options::default();
    options.set_replication(mako_rocksdb::ReplicationOptions {
        group_id, replica_id: id, initial_voters: vec![voter], peers: peers.to_vec(),
    }).unwrap();
    DB::open(&options, path)
}

/// Leave one server of the group of two that server 1 founded.
fn shrink_to(root: &Directory, keep: u16) -> ReplicaStatus {
    let first = DB::open_default(root.path(1)).unwrap();
    let s = add(&first, 2);
    let second = join(&s, &root.path(2), 2);
    caught_up(&first, &second, s.membership_index);
    promote(&first, 2);
    let start = Instant::now();
    loop {
        for db in [&first, &second] {
            let s = db.replica_status().unwrap();
            if s.voters == [keep] && s.serving && s.replica_id == Some(keep) {
                // Let the removed server learn of its removal too.
                let other = if keep == 1 { &second } else { &first };
                if other.replica_status().unwrap().removed == [3 - keep] {
                    return s;
                }
            } else if s.serving && s.voters.len() == 2 {
                let _ = db.change_membership(s.term, s.membership_index, MembershipChange::Remove(3 - keep), WAIT);
            }
        }
        assert!(start.elapsed() < WAIT, "{:?} {:?}", first.replica_status(), second.replica_status());
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_server_that_is_alone_reopens_at_a_new_address_across_a_crash() {
    // A founder, a founder whose only peer left, and a survivor that joined.
    for (case, id) in [("founder", 1), ("shrunk", 1), ("survivor", 2)] {
        let root = Directory::new();
        let path = root.path(id);
        let founder = peer(1);
        let transaction = {
            let db = DB::open(&founder_options(&founder), root.path(1)).unwrap();
            let tx = db.transaction();
            tx.put(b"key", b"at the old address").unwrap();
            let transaction = tx.transaction_id().unwrap();
            tx.commit().unwrap();
            crash_handle(db);
            transaction
        };
        let old = if case == "founder" {
            DB::open_default(&path).unwrap().replica_status().unwrap()
        } else {
            shrink_to(&root, id)
        };
        let group = old.group_id.unwrap();
        let [new, rejected] = [id, id].map(peer);
        let given = |me: &ReplicaPeer| if id == 1 { vec![me.clone()] } else { vec![founder.clone(), me.clone()] };
        let saved = |me: &ReplicaPeer| {
            let db = if id == 1 {
                DB::open_default(&path).unwrap()
            } else {
                try_open_as(&path, group, id, 1, &given(me)).unwrap()
            };
            db.wait_ready(WAIT).unwrap();
            let s = db.replica_status().unwrap();
            assert_eq!((s.group_id, &s.voters, &s.removed, &s.peers), (old.group_id, &old.voters, &old.removed, &vec![me.clone()]), "{case}");
            assert_eq!(db.get(b"key").unwrap().unwrap(), b"at the old address");
            s
        };
        assert_ne!(old.peers[0], new);
        stop(&root, group, "readdress.before-save", Stop::Open(id, &given(&new)));
        let before = saved(&old.peers[0]);
        assert_eq!(before.membership_index, old.membership_index, "{case}: nothing was saved");
        stop(&root, group, "readdress.saved", Stop::Open(id, &given(&new)));
        // The next open keeps the new pair and needs no second record.
        let after = saved(&new);
        assert!(after.membership_index > before.membership_index && after.term > before.term, "{case}: {after:?}");
        let db = try_open_as(&path, group, id, 1, &given(&new)).unwrap();
        db.wait_ready(WAIT).unwrap();
        let s = db.replica_status().unwrap();
        assert_eq!(s.membership_index, after.membership_index);
        std::net::TcpStream::connect(&new.transaction_address).unwrap();
        for address in [&old.peers[0].raft_address, &old.peers[0].transaction_address] {
            TcpListener::bind(address).expect("the old address is free");
        }
        assert_eq!(db.resolve(transaction).unwrap(), Outcome::Commit);
        db.put(b"key", b"at the new address").unwrap();
        // The new pair is what the next server is told, and it is reachable.
        let grown = add(&db, 3);
        assert_eq!(grown.peers[0], new);
        let third = join(&grown, &root.path(3), 3);
        caught_up(&db, &third, grown.membership_index);
        drop((db, third));
        // Another member holds the address now, so it can no longer change.
        let error = try_open_as(&path, group, id, 1, &given(&rejected)).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidArgument, "{case}: {error}");
        assert!(error.to_string().contains(&new.raft_address)
            && error.to_string().contains("add a replacement server"), "{case}: {error}");
        let db = try_open_as(&path, group, id, 1, &given(&new)).unwrap();
        db.wait_ready(WAIT).unwrap();
        assert_eq!(db.replica_status().unwrap().peers, grown.peers);
        assert_eq!(db.get(b"key").unwrap().unwrap(), b"at the new address");
    }
}

#[test]
fn a_database_group_of_one_can_move_but_not_grow() {
    use mako_rocksdb::{ApplicationOptions, DatabaseGroup, GroupOptions};
    let root = Directory::new();
    let open = |me: &ReplicaPeer, create| {
        let mut host = GroupOptions::new(root.path(1));
        host.create = create;
        host.replication = Some(mako_rocksdb::ReplicationOptions {
            group_id: 5150, replica_id: 1, initial_voters: vec![1], peers: vec![me.clone()],
        });
        let group = DatabaseGroup::open(host, vec![ApplicationOptions::new(7), ApplicationOptions::new(9)]).unwrap();
        group.database(7).unwrap().wait_ready(WAIT).unwrap();
        group
    };
    let (old, new) = (peer(1), peer(1));
    let group = open(&old, true);
    group.database(9).unwrap().put(b"key", b"kept").unwrap();
    let s = group.database(9).unwrap().replica_status().unwrap();
    let assigned = s.group_id.unwrap();
    assert_ne!(assigned, 5150);
    assert_eq!((s.membership_index, s.peers), (0, vec![old]));
    drop(group);
    for _ in 0..2 {
        let group = open(&new, false);
        let db = group.database(9).unwrap();
        let s = db.replica_status().unwrap();
        assert_eq!((s.group_id, &s.peers), (Some(assigned), &vec![new.clone()]));
        assert_eq!(db.get(b"key").unwrap().unwrap(), b"kept");
        db.put(b"later", b"write").unwrap();
        let refused = db.change_membership(s.term, s.membership_index, MembershipChange::AddPeer(peer(2)), WAIT);
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::NotSupported);
        group.checkpoint().unwrap();
    }
}

#[test]
fn a_learner_removed_while_offline_can_reopen_but_cannot_serve() {
    for installed in [false, true] {
        let root = Directory::new();
        let first = DB::open(&founder_options(&peer(1)), root.path(1)).unwrap();
        first.put(b"key", b"before").unwrap();
        let added = add(&first, 2);
        let first = if installed {
            let second = join(&added, &root.path(2), 2);
            caught_up(&first, &second, added.membership_index);
            drop(second);
            first
        } else {
            // Open once without a sender, so even the initial snapshot is missing.
            drop(first);
            let second = join(&added, &root.path(2), 2);
            assert!(second.replica_status().unwrap().awaiting_snapshot);
            drop(second);
            let first = DB::open_default(root.path(1)).unwrap();
            first.wait_ready(WAIT).unwrap();
            first
        };
        let s = first.check_authority(WAIT).unwrap();
        assert_eq!(s.peers, added.peers);
        let removed = first
            .change_membership(
                s.term,
                s.membership_index,
                MembershipChange::Remove(2),
                WAIT,
            )
            .unwrap();
        assert_eq!(removed.removed, [2]);
        assert!(removed.learners.is_empty());
        first.put(b"key", b"after").unwrap();

        // An offline server missed the best-effort retirement notice. Its
        // observations describe the old directory, not current membership.
        let stale = join(&added, &root.path(2), 2);
        let local = stale.replica_status().unwrap();
        assert_eq!(local.group_id, removed.group_id);
        assert_eq!(local.replica_id, Some(2));
        assert_eq!(local.awaiting_snapshot, !installed);
        assert_eq!(local.healthy, installed);
        assert!(local.removed.is_empty() && !local.serving, "{local:?}");
        assert!(local.membership_index < removed.membership_index);
        if installed {
            assert_eq!(local.learners, [2]);
        }
        assert!(stale.check_authority(WAIT).is_err());
        assert!(stale.put(b"key", b"stale").is_err());
        assert!(first
            .change_membership(
                removed.term,
                removed.membership_index,
                MembershipChange::AddPeer(peer(2)),
                WAIT
            )
            .is_err());
        assert_eq!(first.get(b"key").unwrap().unwrap(), b"after");
        let replacement = add(&first, 3);
        let third = join(&replacement, &root.path(3), 3);
        caught_up(&first, &third, replacement.membership_index);
        assert_eq!(third.replica_status().unwrap().removed, [2]);
        assert!(!stale.replica_status().unwrap().serving);
    }
}

#[test]
fn a_removed_server_is_told_that_it_needs_an_empty_directory() {
    for keep in [1, 2] {
        let root = Directory::new();
        drop(DB::open(&founder_options(&peer(1)), root.path(1)).unwrap());
        let s = shrink_to(&root, keep);
        let gone = 3 - keep;
        let [removed, founder] = [gone, 1].map(peer);
        let mut results = vec![try_open_as(
            &root.path(gone),
            s.group_id.unwrap(),
            gone,
            keep,
            &[s.peers[0].clone(), removed],
        )];
        if gone == 1 {
            results.push(DB::open_default(root.path(gone)));
        }
        for result in results {
            let error = result.err().expect("a removed server must not open");
            assert_eq!(error.kind(), ErrorKind::InvalidArgument, "{error}");
            let text = error.to_string();
            assert!(text.contains("was removed from this group") && text.contains("empty directory"), "{text}");
        }
        // Following that advice works.
        let db = if keep == 1 { DB::open_default(root.path(1)).unwrap() } else {
            try_open_as(&root.path(2), s.group_id.unwrap(), 2, 1, &[founder, s.peers[0].clone()]).unwrap()
        };
        db.wait_ready(WAIT).unwrap();
        let added = add(&db, 3);
        let third = join(&added, &root.path(3), 3);
        caught_up(&db, &third, added.membership_index);
    }
}

fn configured(root: &Directory, me: &ReplicaPeer, create: bool, label: u64) -> DB {
    let id = me.id;
    DB::open_config(serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.path(id).join("data")},
        "replication":{"directory":root.path(id),"group":label,"id":id,"create":create,
            "listen":me.raft_address,
            "peers":[{"id":id,"address":me.raft_address,"endpoint":me.transaction_address}]},
        "replica_groups":{"0":{"group":label,"endpoints":[me.transaction_address]}},
        "owner":0,"nodes":1,"listen":me.transaction_address,
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    })).unwrap()).unwrap()
}

#[test]
fn a_founder_removed_while_offline_does_not_resume_single_voter_authority() {
    let root = Directory::new();
    let me = peer(1);
    let first = configured(&root, &me, true, 123);
    first.wait_ready(WAIT).unwrap();
    first.put(b"key", b"before").unwrap();
    let two = add(&first, 2);
    assert_ne!(two.group_id, Some(123));
    let second = join(&two, &root.path(2), 2);
    caught_up(&first, &second, two.membership_index);
    promote(&first, 2);
    let three = add(&first, 3);
    let third = join(&three, &root.path(3), 3);
    caught_up(&first, &third, three.membership_index);
    let all = promote(&first, 3);
    let start = Instant::now();
    for db in [&second, &third] {
        while db.replica_status().unwrap().applied_index < all.membership_index {
            assert!(
                start.elapsed() < WAIT,
                "promotion not applied: {:?}",
                db.replica_status()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
    drop(first);
    let current = survivor(&second, &third);
    let s = current.check_authority(WAIT).unwrap();
    let removed = current
        .change_membership(
            s.term,
            s.membership_index,
            MembershipChange::Remove(1),
            WAIT,
        )
        .unwrap();
    assert_eq!(removed.removed, [1]);
    assert_eq!(removed.voters, [2, 3]);
    current.put(b"key", b"after").unwrap();

    // Even the original one-voter settings cannot roll back the log.
    let stale = configured(&root, &me, false, 123);
    let local = stale.replica_status().unwrap();
    assert_eq!(local.group_id, all.group_id);
    assert_eq!(local.voters, [1, 2, 3]);
    assert!(
        local.removed.is_empty() && local.healthy && !local.serving,
        "{local:?}"
    );
    assert_eq!(local.membership_index, all.membership_index);
    assert!(stale.check_authority(Duration::from_secs(1)).is_err());
    assert!(stale.put(b"key", b"stale").is_err());
    assert_eq!(current.get(b"key").unwrap().unwrap(), b"after");
    current.put(b"key", b"still serving").unwrap();
    assert_eq!(current.check_authority(WAIT).unwrap().removed, [1]);
    assert!(!stale.replica_status().unwrap().serving);
}

#[test]
fn configured_singletons_resolve_their_own_group_on_creation_and_reopen() {
    let root = Directory::new();
    let create = |id| {
        let me = peer(id);
        let open = |create, label| configured(&root, &me, create, label);
        let db = open(true, 123);
        db.wait_ready(WAIT).unwrap();
        let assigned = db.check_authority(WAIT).unwrap().group_id.unwrap();
        assert_ne!(assigned, 0);
        assert_ne!(assigned, 123);
        db.put(b"saved", id.to_be_bytes()).unwrap();
        drop(db);
        for label in [123, assigned] {
            let db = open(false, label);
            db.wait_ready(WAIT).unwrap();
            assert_eq!(db.check_authority(WAIT).unwrap().group_id, Some(assigned));
            assert_eq!(db.get(b"saved").unwrap().unwrap(), id.to_be_bytes());
        }
        assigned
    };
    assert_ne!(create(5), create(6));
}

#[test]
fn duplicate_founder_addresses_are_refused_before_the_first_add() {
    let root = Directory::new();
    let [raft, transactions, other_raft, other_transactions] =
        [(); 4].map(|_| mako_test_ports::listener());
    let founder = ReplicaPeer {
        id: 1,
        raft_address: raft.local_addr().unwrap().to_string(),
        transaction_address: transactions.local_addr().unwrap().to_string(),
    };
    let learner = ReplicaPeer {
        id: 2,
        raft_address: other_raft.local_addr().unwrap().to_string(),
        transaction_address: other_transactions.local_addr().unwrap().to_string(),
    };
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_history_window(mako_rocksdb::HistoryWindow::KeepAll);
    options
        .set_replication(mako_rocksdb::ReplicationOptions {
            group_id: 123,
            replica_id: 1,
            initial_voters: vec![1],
            peers: vec![founder.clone()],
        })
        .unwrap();
    drop(transactions);
    let db = DB::open(&options, root.path(1)).unwrap();
    db.put(b"key", b"before").unwrap();
    let before = db.check_authority(WAIT).unwrap();
    let add = |peer| {
        db.change_membership(
            before.term,
            before.membership_index,
            MembershipChange::AddPeer(peer),
            WAIT,
        )
    };
    let refuse = |address: &str| {
        for conflict in [
            ReplicaPeer { raft_address: address.to_owned(), ..learner.clone() },
            ReplicaPeer { transaction_address: address.to_owned(), ..learner.clone() },
        ] {
            let error = add(conflict).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidArgument, "{error}");
            let message = error.to_string();
            assert!(message.contains("founder") && message.contains(address), "{error}");
            let after = db.check_authority(WAIT).unwrap();
            assert!(after.healthy && after.serving);
            assert_eq!(after.peers, before.peers);
            assert_eq!(after.membership_index, before.membership_index);
            assert_eq!(after.committed_index, before.committed_index);
            assert_eq!(after.applied_index, before.applied_index);
        }
    };
    // A configuration conflict must be reported even if a bind would fail.
    refuse(&founder.raft_address);
    drop(raft);
    refuse(&founder.raft_address);
    refuse(&founder.transaction_address);
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"before");
    db.put(b"key", b"after refusal").unwrap();
    drop((other_raft, other_transactions));
    // Reuse the term, index and learner ID with just the conflict corrected.
    let added = add(learner.clone()).unwrap();
    assert_eq!(added.peers, [founder, learner]);
    assert_eq!(added.learners, [2]);
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"after refusal");
}

#[test]
fn identical_singleton_bootstrap_labels_allocate_different_groups() {
    let root = Directory::new();
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_replication(mako_rocksdb::ReplicationOptions {
        group_id: 123, replica_id: 1, initial_voters: vec![1], peers: vec![peer(1)],
    }).unwrap();
    let id = |n| DB::open(&options, root.path(n)).unwrap().replica_status().unwrap().group_id.unwrap();
    let a = id(1);
    let b = id(2);
    assert_ne!(a, b);
    assert_eq!(a, id(1));
    assert_eq!(b, id(2));
    let first = DB::open(&options, root.path(1)).unwrap();
    let before = first.replica_status().unwrap();
    assert!(before.serving);
    assert_eq!(before.term, 1);
    // Supplying a pair of sockets up front does not need a live Raft server.
    let reserved = TcpListener::bind(&before.peers[0].raft_address).unwrap();
    let learner = peer(2);
    let request = || {
        first.change_membership(before.term, 0, MembershipChange::AddPeer(learner.clone()), WAIT)
    };
    let error = request().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IOError, "{error}");
    assert!(error.to_string().contains(&before.peers[0].raft_address), "{error}");
    assert_eq!(first.replica_status().unwrap().membership_index, 0);
    let after = first.check_authority(WAIT).unwrap();
    assert!(after.healthy && after.serving);
    assert_eq!(after.peers, before.peers);
    assert_eq!(after.term, before.term);
    assert_eq!(after.committed_index, before.committed_index);
    first.put(b"key", b"after failed bind").unwrap();
    assert_eq!(first.get(b"key").unwrap().unwrap(), b"after failed bind");
    drop(reserved);
    let tip = first.replica_status().unwrap();
    let added = request().unwrap();
    assert_eq!(added.learners, [2]);
    assert_eq!(added.group_id, tip.group_id);
    assert!(added.membership_index > tip.committed_index);
    assert_eq!(added.peers[1], learner);
    assert_eq!(added.group_id, Some(a));
    assert_eq!(added.term, 2);
    assert_eq!(added.peers[0], before.peers[0]);
    let second = join(&added, &root.path(3), 2);
    caught_up(&first, &second, added.membership_index);
    assert_eq!(first.get(b"key").unwrap().unwrap(), b"after failed bind");
}

#[test]
fn refused_first_add_can_retry_the_same_peer_after_reopening_on_another_socket() {
    let root = Directory::new();
    let path = root.path(1);
    let [shared, endpoint, next] = [(); 3].map(|_| mako_test_ports::listener());
    let learner = ReplicaPeer {
        id: 2,
        raft_address: shared.local_addr().unwrap().to_string(),
        transaction_address: endpoint.local_addr().unwrap().to_string(),
    };
    let moved = next.local_addr().unwrap().to_string();
    drop(shared);
    // The direct writer has a live transaction socket and no published pair.
    let db = open_session_founder(&path, &learner.raft_address, true);
    let before = db.check_authority(WAIT).unwrap();
    let add = |db: &DB| {
        db.change_membership(
            before.term,
            before.membership_index,
            MembershipChange::AddPeer(learner.clone()),
            WAIT,
        )
    };
    let error = add(&db).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidArgument, "{error}");
    assert!(error.to_string().contains(&learner.raft_address), "{error}");
    assert_eq!(db.check_authority(WAIT).unwrap().peers, before.peers);
    db.put(b"key", b"after conflict").unwrap();
    drop(db);

    // Only the caller changes the transaction listener. The original add
    // must still be valid with exactly the same term, index and peer.
    drop(next);
    let db = open_session_founder(&path, &moved, false);
    drop(endpoint);
    let added = add(&db).unwrap();
    assert_eq!(added.group_id, before.group_id);
    assert_eq!(added.learners, [2]);
    assert_eq!(added.peers[0].transaction_address, moved);
    assert_eq!(added.peers[1], learner);
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"after conflict");
}

// Only this subprocess sees the requested abort point. The parent requires
// both SIGABRT and the exact marker so a panic or a bind failure cannot pass.
#[test]
fn stopped_child() {
    let Some(path) = std::env::var_os("GROWTH_STOP_PATH") else { return };
    if let Ok(saved) = std::env::var("GROWTH_STOP_PEERS") {
        type Peers = Vec<(u16, String, String)>;
        let (replica_id, peers): (u16, Peers) = serde_json::from_str(&saved).unwrap();
        let mut options = Options::default();
        options.create_if_missing(true);
        options.set_replication(mako_rocksdb::ReplicationOptions {
            group_id: std::env::var("RAFT_HOST_CRASH_GROUP").unwrap().parse().unwrap(),
            replica_id,
            initial_voters: vec![1],
            peers: peers.into_iter().map(|(id, raft_address, transaction_address)| ReplicaPeer {
                id, raft_address, transaction_address,
            }).collect(),
        }).unwrap();
        let _opened = DB::open(&options, path).unwrap();
        thread::sleep(WAIT);
    } else {
        let db = DB::open_default(path).unwrap();
        let learner = ReplicaPeer {
            id: 2,
            raft_address: std::env::var("GROWTH_STOP_RAFT").unwrap(),
            transaction_address: std::env::var("GROWTH_STOP_TRANSACTION").unwrap(),
        };
        add_peer(&db, learner);
    }
    panic!("did not reach requested stop");
}

enum Stop<'a> {
    Open(u16, &'a [ReplicaPeer]),
    Add(&'a ReplicaPeer),
}

fn stop(root: &Directory, group: u64, point: &str, action: Stop<'_>) {
    use std::{os::unix::process::ExitStatusExt, process::{Command, Stdio}};
    let log = root.0.join("child.log");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "stopped_child", "--nocapture"])
        .env("RAFT_HOST_CRASH_POINT", point)
        .env("RAFT_HOST_CRASH_GROUP", group.to_string())
        .stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap());
    match action {
        Stop::Open(replica, peers) => {
            let pairs: Vec<_> = peers.iter()
                .map(|p| (p.id, &p.raft_address, &p.transaction_address)).collect();
            command.env("GROWTH_STOP_PATH", root.path(replica))
                .env("GROWTH_STOP_PEERS", serde_json::to_string(&(replica, pairs)).unwrap());
        }
        Stop::Add(learner) => {
            command.env("GROWTH_STOP_PATH", root.path(1))
                .env("GROWTH_STOP_RAFT", &learner.raft_address)
                .env("GROWTH_STOP_TRANSACTION", &learner.transaction_address);
        }
    }
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    let exit = loop {
        if let Some(result) = child.try_wait().unwrap() { break result; }
        if start.elapsed() >= WAIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stop {point} timed out: {}", fs::read_to_string(&log).unwrap());
        }
        thread::sleep(Duration::from_millis(20));
    };
    let stderr = fs::read_to_string(&log).unwrap();
    assert_eq!(exit.signal(), Some(libc::SIGABRT), "{point}: {stderr}");
    assert!(stderr.contains(&format!("crash point {point}")), "{point}: {stderr}");
}

#[test]
fn stops_across_direct_add_and_election_preserve_the_same_log() {
    for point in ["handoff.before-bind", "handoff.before-add", "handoff.committed",
        "handoff.replayed", "handoff.voted", "handoff.elected", "handoff.applied"]
    {
        let root = Directory::new();
        let [founder, learner] = [1, 2].map(peer);
        let db = DB::open(&founder_options(&founder), root.path(1)).unwrap();
        let tx = db.transaction();
        tx.put(b"before", point).unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        let original = db.replica_status().unwrap();
        assert_eq!((original.term, original.membership_index), (1, 0));
        assert_eq!(original.peers, std::slice::from_ref(&founder));
        crash_handle(db);
        stop(&root, original.group_id.unwrap(), point, Stop::Add(&learner));
        let recovered = DB::open_default(root.path(1)).unwrap();
        recovered.wait_ready(WAIT).unwrap();
        let s = recovered.replica_status().unwrap();
        assert_eq!(s.group_id, original.group_id);
        assert_eq!(s.voters, [1]);
        assert_eq!(s.peers[0], founder);
        if point.starts_with("handoff.before") {
            assert!(s.learners.is_empty());
            assert_eq!((s.term, s.committed_index), (original.term, original.committed_index));
            assert_eq!(add_peer(&recovered, learner.clone()).peers[1], learner);
        } else {
            assert_eq!(s.learners, [2]);
            assert_eq!(s.peers[1], learner);
            assert_eq!(s.membership_index, original.committed_index + 1);
            assert!(s.committed_index > s.membership_index && s.term > original.term);
        }
        assert_eq!(recovered.get(b"before").unwrap().unwrap(), point.as_bytes());
        assert_eq!(recovered.resolve(id).unwrap(), Outcome::Commit);
        recovered.put(b"after", point).unwrap();
    }
}

#[test]
fn adopted_learner_restarts_during_each_stage_of_snapshot_installation() {
    for point in [
        "bootstrap.empty",
        "snapshot.receiving",
        "snapshot.partial",
        "snapshot.staged",
        "snapshot.authority",
        "snapshot.published",
    ] {
        let root = Directory::new();
        seed(&root.path(1), &[(b"original", point.as_bytes())]);
        let first = DB::open_default(root.path(1)).unwrap();
        first.put(b"before", point).unwrap();
        let s = add(&first, 2);
        stop(&root, s.group_id.unwrap(), point, Stop::Open(2, &s.peers));
        let data = root.path(2).with_extension("mako");
        let log = data.join("node/log");
        let creating = point == "bootstrap.empty";
        assert_eq!(
            data.join("ADOPTING").try_exists().unwrap(),
            creating,
            "{point}"
        );
        assert_eq!(
            data.join("CREATED").try_exists().unwrap(),
            !creating,
            "{point}"
        );
        if creating {
            assert!(!log.join("checkpoints").try_exists().unwrap());
            assert!(fs::read_dir(log.join("images")).unwrap().next().is_none());
        }
        first.put(b"suffix", point).unwrap();
        let second = join(&s, &root.path(2), 2);
        caught_up(&first, &second, s.membership_index);
        let cut = second.replica_status().unwrap().checkpoint_index;
        drop(second);
        let second = join(&s, &root.path(2), 2);
        caught_up(&first, &second, cut);
        assert_eq!(second.replica_status().unwrap().group_id, s.group_id);
        drop(second);
        let rows = layout::reopen(&root.path(2), true);
        for key in ["original", "before", "suffix"] {
            assert_eq!(
                layout::get(&rows, "default", key.as_bytes()).unwrap(),
                point.as_bytes()
            );
        }
    }
}

#[test]
fn long_direct_log_checkpoints_before_adding_the_first_learner() {
    let root = Directory::new();
    let path = root.path(1);
    let before = {
        let db = DB::open(&founder_options(&peer(1)), &path).unwrap();
        // The first add must be the next entry after the sampled head.
        db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        db.set_checkpoint_bytes(900 << 20).unwrap();
        // Cross the independent bound on dense handoff materialization.
        for n in 0..17u8 {
            db.put([n], vec![n; 1 << 20]).unwrap();
        }
        let s = db.replica_status().unwrap();
        assert!(s.retained_log_bytes > 16 << 20);
        assert_eq!(s.checkpoint_index, 0);
        s.applied_index
    };
    let first = DB::open_default(&path).unwrap();
    let start = first.replica_status().unwrap();
    assert!(start.applied_index >= before);
    assert_eq!(start.checkpoint_index, 0);
    let added = add(&first, 2);
    assert!(added.checkpoint_index >= start.applied_index, "{added:?}");
    assert_eq!(added.membership_index, start.applied_index + 1);
    assert_eq!(added.checkpoint_bytes, 900 << 20);
    let second = join(&added, &root.path(2), 2);
    caught_up(&first, &second, added.membership_index);
    assert_eq!(second.replica_status().unwrap().checkpoint_bytes, 900 << 20);
    promote(&first, 2);
    for n in 0..17u8 {
        assert_eq!(first.get([n]).unwrap().unwrap(), vec![n; 1 << 20]);
    }
}
