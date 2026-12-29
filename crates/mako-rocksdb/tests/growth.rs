//! Exercise in-place growth through the embedded API, with real RocksDB
//! metadata and independent Raft/application listeners on every replica.
#![cfg(feature = "native-fixtures")]

use mako_rocksdb::{ErrorKind, MembershipChange, Options, Outcome, ReplicaPeer, ReplicaStatus, DB};
use std::{
    collections::BTreeMap,
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};
use sto_core::clock::distributed::CommitTime;

#[path = "native/layout.rs"]
mod layout;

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
    let sockets = [0; 2].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    ReplicaPeer {
        id,
        raft_address: sockets[0].local_addr().unwrap().to_string(),
        transaction_address: sockets[1].local_addr().unwrap().to_string(),
    }
}

fn join(status: &ReplicaStatus, path: &Path, id: u16) -> DB {
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_replication(status.learner_options(id).unwrap()).unwrap();
    DB::open(&options, path).unwrap()
}

fn caught_up(first: &DB, added: &DB, member_index: u64) {
    let start = Instant::now();
    let target = first.replica_status().unwrap().committed_index;
    loop {
        let s = added.replica_status().unwrap();
        if s.checkpoint_index >= member_index && s.applied_index >= target {
            assert!(s.healthy && !s.serving, "{s:?}");
            assert_eq!(s.peers, first.replica_status().unwrap().peers);
            return;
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
    let s = db.replica_status().unwrap();
    let next = db.change_membership(s.term, s.membership_index, MembershipChange::AddPeer(peer(id)), WAIT)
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
    let (id, group) = {
        let db = open(1, None);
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
        db.put(b"key", b"newer").unwrap();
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
                // Exercise the unchanged exact-match promotion policy.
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
        let start = Instant::now();
        let two = add(&first, 2);
        eprintln!("in-place first add took {:?}, adopted={adopt}", start.elapsed());
        assert_eq!(two.term, original.term + 1);
        assert_eq!(two.checkpoint_index, 0);
        assert!(two.peers.iter().all(|p| !p.raft_address.is_empty() && !p.transaction_address.is_empty()));
        let second = open(2, Some(&two));
        caught_up(&first, &second, two.membership_index);
        let promoted = promote(&first, 2);
        assert_eq!(promoted.voters, [1, 2]);
        assert!(promoted.checkpoint_index >= two.membership_index);
        advance(count.load(Ordering::Acquire) + 1);
        let three = add(&first, 3);
        assert!(three.checkpoint_index < three.membership_index);
        let third = open(3, Some(&three));
        caught_up(&first, &third, three.membership_index);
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
fn adopted_rows_grow_during_writes_and_survive_founder_loss() {
    grow(InitialRows::Adopt);
}

#[test]
fn every_version_and_commit_time_matches_after_growth_failover_and_reopen() {
    grow(InitialRows::AdoptTwoFamilies);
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
        "owner":0,"nodes":1,"listen":"127.0.0.1:0",
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    let node = mako_runtime::node::RunningNode::start(config).unwrap();
    node.store.log.checkpoint().unwrap().0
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
    use mako_rocksdb::{HistoryWindow, ReadOptions};
    let root = Directory::new();
    let path = root.path(1);
    {
        let db = DB::open_default(&path).unwrap();
        db.set_history_window(HistoryWindow::KeepAll).unwrap();
        db.put(b"key", b"before").unwrap();
    }
    let cut = singleton_checkpoint(&root, &path);
    let db = DB::open_default(&path).unwrap();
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
        let db = DB::open_default(&path).unwrap();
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
        (id, expired, db.history_status().unwrap().cutoff)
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
        (id, db.replica_status().unwrap().group_id)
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
        let transaction = {
            let mut options = Options::default();
            options.create_if_missing(true);
            options.set_replication(mako_rocksdb::ReplicationOptions {
                group_id: 77, replica_id: 1, initial_voters: vec![1], peers: vec![peer(1)],
            }).unwrap();
            let db = DB::open(&options, root.path(1)).unwrap();
            let tx = db.transaction();
            tx.put(b"key", b"at the old address").unwrap();
            let transaction = tx.transaction_id().unwrap();
            tx.commit().unwrap();
            transaction
        };
        let old = if case == "founder" {
            DB::open_default(&path).unwrap().replica_status().unwrap()
        } else {
            shrink_to(&root, id)
        };
        let group = old.group_id.unwrap();
        // A joined server names the founder that it was started with.
        let given = |me: &ReplicaPeer| if id == 1 { vec![me.clone()] } else { vec![peer(1), me.clone()] };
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
        let new = peer(id);
        assert_ne!(old.peers[0], new);
        stop_opening(&root, &path, group, "readdress.before-save", Some((id, 1, &given(&new))));
        let before = saved(&old.peers[0]);
        assert_eq!(before.membership_index, old.membership_index, "{case}: nothing was saved");
        stop_opening(&root, &path, group, "readdress.saved", Some((id, 1, &given(&new))));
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
        let error = try_open_as(&path, group, id, 1, &given(&peer(id))).err().unwrap();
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
        let first = DB::open_default(root.path(1)).unwrap();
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
        drop(DB::open_default(root.path(1)).unwrap());
        let s = shrink_to(&root, keep);
        let gone = 3 - keep;
        let mut results = vec![try_open_as(&root.path(gone), s.group_id.unwrap(), gone, keep, &[s.peers[0].clone(), peer(gone)])];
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
            try_open_as(&root.path(2), s.group_id.unwrap(), 2, 1, &[peer(1), s.peers[0].clone()]).unwrap()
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
    assert!(first.change_membership(before.term, 0, MembershipChange::AddPeer(peer(2)), WAIT).is_err());
    assert_eq!(first.replica_status().unwrap().membership_index, 0);
    first.put(b"key", b"after failed bind").unwrap();
    drop(reserved);
    let added = add(&first, 2);
    assert_eq!(added.group_id, Some(a));
    assert_eq!(added.term, 2);
    assert_eq!(added.peers[0], before.peers[0]);
    let second = join(&added, &root.path(3), 2);
    caught_up(&first, &second, added.membership_index);
    assert_eq!(first.get(b"key").unwrap().unwrap(), b"after failed bind");
}

// Only this subprocess sees the requested abort point. The parent requires
// both SIGABRT and the exact marker so a panic or a bind failure cannot pass.
#[test]
fn stopped_child() {
    let Some(path) = std::env::var_os("GROWTH_STOP_PATH") else { return };
    if let Ok(saved) = std::env::var("GROWTH_STOP_PEERS") {
        type Peers = Vec<(u16, String, String)>;
        let (replica_id, voter, peers): (u16, u16, Peers) = serde_json::from_str(&saved).unwrap();
        let mut options = Options::default();
        options.create_if_missing(true);
        options.set_replication(mako_rocksdb::ReplicationOptions {
            group_id: std::env::var("RAFT_HOST_CRASH_GROUP").unwrap().parse().unwrap(),
            replica_id,
            initial_voters: vec![voter],
            peers: peers.into_iter().map(|(id, raft_address, transaction_address)| ReplicaPeer {
                id, raft_address, transaction_address,
            }).collect(),
        }).unwrap();
        let _opened = DB::open(&options, path).unwrap();
        thread::sleep(WAIT);
    } else {
        let db = DB::open_default(path).unwrap();
        add(&db, 2);
    }
    panic!("did not reach requested stop");
}

fn stop(root: &Directory, status: &ReplicaStatus, point: &str, joining: bool) {
    let path = root.path(if joining {2} else {1});
    stop_opening(root, &path, status.group_id.unwrap(), point, joining.then_some((2, 1, &status.peers[..])));
}

fn stop_opening(root: &Directory, path: &Path, group: u64, point: &str, given: Option<(u16, u16, &[ReplicaPeer])>) {
    use std::{os::unix::process::ExitStatusExt, process::{Command, Stdio}};
    let log = root.0.join("child.log");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "stopped_child", "--nocapture"])
        .env("GROWTH_STOP_PATH", path)
        .env("RAFT_HOST_CRASH_POINT", point)
        .env("RAFT_HOST_CRASH_GROUP", group.to_string())
        .stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap());
    if let Some((replica, voter, peers)) = given {
        let pairs: Vec<_> = peers.iter()
            .map(|p| (p.id, &p.raft_address, &p.transaction_address)).collect();
        command.env("GROWTH_STOP_PEERS", serde_json::to_string(&(replica, voter, pairs)).unwrap());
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
        let db = DB::open_default(root.path(1)).unwrap();
        let tx = db.transaction();
        tx.put(b"before", point).unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        let original = db.replica_status().unwrap();
        drop(db);
        stop(&root, &original, point, false);
        let recovered = DB::open_default(root.path(1)).unwrap();
        recovered.wait_ready(WAIT).unwrap();
        let s = recovered.replica_status().unwrap();
        assert_eq!(s.group_id, original.group_id);
        assert_eq!(s.voters, [1]);
        if point.starts_with("handoff.before") {
            assert!(s.learners.is_empty());
            assert_eq!((s.term, s.committed_index), (original.term, original.committed_index));
            add(&recovered, 2);
        } else {
            assert_eq!(s.learners, [2]);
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
        stop(&root, &s, point, true);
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
