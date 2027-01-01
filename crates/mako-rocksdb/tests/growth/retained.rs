//! One log from first publication through two admissions, loss of the
//! founder, replacement by snapshot and a complete stop of all three voters.
use super::*;
use mako_rocksdb::{HistoryOptions, HistoryWindow, MakoTimestamp};
use mako_runtime::{
    gateway_client::{GatewayClient, SessionKey},
    rpc::Network,
    wire::{self, ErrorCode},
};
use std::{process::Command, sync::Arc};

#[test]
fn stop_first_publication() {
    let Some(path) = std::env::var_os("M5_FIRST_PATH") else {
        return;
    };
    let address = std::env::var("M5_FIRST_ADDRESS").unwrap();
    let raft = std::env::var("M5_FIRST_RAFT").unwrap();
    let _founder = open_founder_engine(Path::new(&path), &address, Some(&raft), true, false);
    panic!("missed the journal pin");
}

fn first(root: &Directory, resume: bool, masstree: bool) -> (DB, String) {
    let founder = peer(1);
    let address = founder.transaction_address;
    let raft = founder.raft_address;
    let ctl = root.0.join("db-1.mako");
    let pinned = if resume {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "retained::stop_first_publication", "--nocapture"])
            .env("M5_FIRST_PATH", root.path(1))
            .env("M5_FIRST_ADDRESS", &address)
            .env("M5_FIRST_RAFT", &raft)
            .env("STO_ROCKS_ADOPTION_CRASH", "journal-pinned")
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(86), "{child:?}");
        assert!(!ctl.join("CREATED").exists());
        let raw = layout::reopen(&root.path(1), true);
        let meta = raw.cf_handle("__mako_internal_v2").unwrap();
        for key in [&[0, 16][..], &[0, 17], &[0, b'F'], &[0, 10, 7]] {
            assert_eq!(raw.get_cf(meta, key).unwrap(), None);
        }
        assert!(!raw
            .iterator_cf(meta, rocksdb::IteratorMode::Start)
            .any(|kv| { matches!(&kv.unwrap().0[..], [0, 10, 4 | 5, ..]) }));
        Some(fs::read(ctl.join("ADOPTING")).unwrap())
    } else {
        None
    };
    let db = open_founder_engine(&root.path(1), &address, Some(&raft), !resume, masstree);
    assert!(!ctl.join("ADOPTING").exists());
    let created = fs::read(ctl.join("CREATED")).unwrap();
    if let Some(record) = pinned {
        assert_eq!(record, created);
    }
    let status = db.replica_status().unwrap();
    assert_eq!(status.peers[0].raft_address, raft);
    assert_eq!(status.peers[0].transaction_address, address);
    assert_eq!((status.applied_index, status.committed_index), (1, 1));
    assert_eq!(status.checkpoint_index, 0);
    (db, address)
}

fn cleaned(db: &DB, older: MakoTimestamp) -> MakoTimestamp {
    let until = Instant::now() + WAIT;
    loop {
        let status = db.history_status().unwrap();
        assert_eq!(status.window, HistoryWindow::Seconds(0));
        if status.cutoff > older {
            assert_eq!(
                db.snapshot_at(older).err().unwrap().kind(),
                ErrorKind::SnapshotTooOld
            );
            return status.cutoff;
        }
        assert!(Instant::now() < until, "cleanup stalled: {status:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

// Only resend the original intent while the SDK still has the same
// unacknowledged request. In particular a terminal abort spends its number.
fn numbered<T: std::fmt::Debug>(
    db: &DB,
    client: &mut GatewayClient,
    step: &str,
    send: impl Fn(&mut GatewayClient) -> wire::Result<T>,
) -> ((SessionKey, u64), T) {
    let until = Instant::now() + WAIT;
    let request = client
        .request_id()
        .unwrap_or_else(|e| panic!("{step} request ID: {e}"));
    loop {
        let reply = send(client);
        assert!(
            Instant::now() < until,
            "{step} #{} deadline: {reply:?}",
            request.1
        );
        let error = match reply {
            Ok(value) => return (request, value),
            Err(error) => error,
        };
        eprintln!("{step} #{}: {error}", request.1);
        eprintln!("replica: {:?}", db.replica_status());
        assert!(
            matches!(
                error.code,
                ErrorCode::Unknown | ErrorCode::Busy | ErrorCode::RouteChanged
            ),
            "{step}: {error}"
        );
        assert_eq!(client.request_id().unwrap(), request, "{step}: {error}");
        thread::sleep(Duration::from_millis(20));
    }
}

// With two voters a stalled journal can cost the founder its term. Only
// retry the read, and use the voter that admitted it for the following work.
fn capture<'a>(first: &'a DB, second: &'a DB) -> (&'a DB, &'a DB, MakoTimestamp) {
    let until = Instant::now() + WAIT;
    loop {
        for (current, other) in [(first, second), (second, first)] {
            if !current.ready() {
                continue;
            }
            match current.snapshot().timestamp() {
                Ok(time) => return (current, other, time),
                Err(e) => {
                    eprintln!("timestamp after learner stop: {e}");
                    eprintln!(
                        "replicas: {:?}, {:?}",
                        current.replica_status(),
                        other.replica_status()
                    );
                    assert!(
                        matches!(e.kind(), ErrorKind::TryAgain | ErrorKind::Busy),
                        "{e}"
                    );
                }
            }
        }
        assert!(
            Instant::now() < until,
            "timestamp deadline: {:?}, {:?}",
            first.replica_status(),
            second.replica_status()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn retry(db: &DB, (key, number): (SessionKey, u64)) {
    let status = db.check_authority(WAIT).unwrap();
    let endpoint = &status
        .peers
        .iter()
        .find(|p| Some(p.id) == status.replica_id)
        .unwrap()
        .transaction_address;
    let resume = |n| {
        GatewayClient::with_identity(Arc::new(Network::default()), endpoint.clone(), key, n, WAIT)
            .unwrap()
    };
    assert_eq!(
        resume(number - 1).session_id().unwrap_err().code,
        ErrorCode::OldNumber
    );
    let mut saved = resume(number);
    // A fresh insert would be false. Re-execution must not undo the overwrite.
    assert!(saved
        .insert(gateway_target(), b"once", b"original")
        .unwrap());
    assert_eq!(saved.request_id().unwrap(), (key, number + 1));
    assert_eq!(db.get(b"once").unwrap().unwrap(), b"replacement");
}

// Independent comparison using upstream RocksDB. The physical compaction
// schedule can differ even though every readable version is identical.
fn retained(
    path: &Path,
    through: u64,
    cutoff: MakoTimestamp,
) -> (History, BTreeMap<Vec<u8>, Vec<u8>>) {
    let mut copy = history(path);
    let mut anchors = BTreeMap::new();
    for (family, key, time) in copy.rows.keys() {
        if time <= &cutoff.to_be_bytes() {
            anchors.insert((family.clone(), key.clone()), *time);
        }
    }
    copy.rows.retain(|(family, key, time), bytes| {
        time > &cutoff.to_be_bytes()
            || (anchors.get(&(family.clone(), key.clone())) == Some(time) && bytes[28] == 1)
    });
    let db = layout::reopen(path, true);
    let meta = db.cf_handle("__mako_internal_v2").unwrap();
    let records: BTreeMap<_, _> = db
        .iterator_cf(meta, rocksdb::IteratorMode::Start)
        .map(Result::unwrap)
        .filter(|(k, _)| matches!(&k[..], [0, 1 | 8 | 10 | 13 | 14 | 16 | 17 | b'F', ..]))
        .map(|(k, v)| (k.to_vec(), v.to_vec()))
        .collect();
    let get = |key: &[u8]| &records[key];
    assert_eq!(get(&[0, b'F']), &through.to_be_bytes());
    assert_eq!(get(&[0, 10, 6]), get(&[0, b'F']));
    let mark = get(&[0, 16]);
    assert_eq!(mark[..16], cutoff.to_be_bytes());
    let setting = u64::from_be_bytes(mark[16..].try_into().unwrap());
    assert!(setting > 1 && setting < through);
    assert_eq!(get(&[0, 17]).len(), 40);
    assert!(!get(&[0, 10, 7]).is_empty());
    for prefix in [&[0, 8][..], &[0, 10, 1]] {
        let keys = records
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(keys, [[prefix, &through.to_be_bytes()].concat()]);
    }
    let head = get(&[&[0, 8][..], &through.to_be_bytes()].concat());
    let (term, digest): (u64, [u8; 32]) =
        mako_runtime::wire::decode(get(&[&[0, 10, 1][..], &through.to_be_bytes()].concat()))
            .unwrap();
    assert_eq!(head[..8], term.to_be_bytes());
    assert_eq!(head[8..], digest);
    assert!(records.keys().any(|key| key.starts_with(&[0, 10, 4])));
    assert!(records.keys().any(|key| key.starts_with(&[0, 10, 3])));
    assert!(!copy.outcomes.is_empty());
    (copy, records)
}

fn exercise(resume: bool, masstree: bool) {
    let root = Directory::new();
    let (first, address) = first(&root, resume, masstree);
    let join = |status: &ReplicaStatus, path: &Path, id| join_engine(status, path, id, masstree);
    let group = first.replica_status().unwrap().group_id;
    first.set_checkpoint_bytes(1).unwrap();
    first
        .set_history(HistoryOptions {
            window: Some(HistoryWindow::Seconds(0)),
            max_snapshot_age_seconds: Some(7200),
        })
        .unwrap();

    let mut client = GatewayClient::connect(address, WAIT).unwrap();
    let (initial, ()) = numbered(&first, &mut client, "put obsolete", |client| {
        client.put(gateway_target(), b"obsolete", b"old")
    });
    assert_eq!(initial.1, 1);
    let (saved, inserted) = numbered(&first, &mut client, "insert once", |client| {
        client.insert(gateway_target(), b"once", b"original")
    });
    assert_eq!(saved, (initial.0, 2));
    assert!(inserted, "insert once #2 returned false");
    assert_eq!(client.request_id().unwrap(), (saved.0, 3));
    drop(client);
    let pin = first.snapshot();
    let time = pin.timestamp().unwrap();
    let tx = first.transaction();
    tx.put(b"once", b"replacement").unwrap();
    tx.delete(b"obsolete").unwrap();
    let id = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    let original_cut = wait_for_automatic_cut(&first, &[]);
    let two = add(&first, 2);
    assert!(two.membership_index > original_cut);
    assert_eq!(first.history_status().unwrap().oldest_snapshot, Some(time));
    assert_eq!(pin.get(b"once").unwrap().unwrap(), b"original");
    assert_eq!(pin.get(b"obsolete").unwrap().unwrap(), b"old");
    assert!(first.history_status().unwrap().cutoff <= time);

    // Give the learner authority for its image but stop before publication.
    // With no live follower read, the next cutoff can now pass the pin.
    stop(&root, two.group_id.unwrap(), "snapshot.authority", Stop::Open(2, &two.peers));
    drop(pin);
    let after = cleaned(&first, time);
    let second = join(&two, &root.path(2), 2);
    caught_up(&first, &second, two.membership_index);
    assert_eq!(promote(&first, 2).voters, [1, 2]);
    let three = add(&first, 3);
    let third = join(&three, &root.path(3), 3);
    caught_up(&first, &third, three.membership_index);
    drop(third);
    // A stopped learner cannot serve the old row or vote. Writes and
    // cleanup on the two current voters continue while it is away.
    let (current, other, another) = capture(&first, &second);
    let status = current.replica_status().unwrap();
    assert_eq!(status.voters, [1, 2]);
    assert_eq!(status.learners, [3]);
    let voter = status.replica_id.unwrap();
    eprintln!(
        "timestamp after learner stop: voter {voter}, term {}",
        status.term
    );
    let mut extra = GatewayClient::connect(
        three
            .peers
            .iter()
            .find(|p| p.id == voter)
            .unwrap()
            .transaction_address
            .clone(),
        WAIT,
    )
    .unwrap();
    numbered(current, &mut extra, "put gap", |client| {
        client.put(gateway_target(), b"gap", b"after learner stop")
    });
    drop(extra);
    assert!(cleaned(current, another) > after);
    let third = join(&three, &root.path(3), 3);
    caught_up(current, &third, three.membership_index);
    assert_eq!(promote(current, 3).voters, [1, 2, 3]);
    let cut = wait_for_automatic_cut(current, &[other, &third]);
    assert!(cut > three.membership_index);
    // Always lose the founder. Voter 2 may already have won a later term
    // while the learner was installing its first image.
    crash_handle(first);

    let next = survivor(&second, &third);
    assert!(next.check_authority(WAIT).unwrap().term > two.term);
    assert_eq!(next.resolve(id).unwrap(), Outcome::Commit);
    retry(next, saved);
    assert_eq!(next.get(b"obsolete").unwrap(), None);
    assert_eq!(next.get(b"gap").unwrap().unwrap(), b"after learner stop");
    next.put(b"post-election", b"cleaned").unwrap();
    // An idle leader stops advancing once the cutoff covers every write.
    // Overwrite a row the snapshot needs so cleanup has work after release.
    let pin = next.snapshot();
    let start = pin.timestamp().unwrap();
    next.put(b"gap", b"after election").unwrap();
    assert_eq!(pin.get(b"gap").unwrap().unwrap(), b"after learner stop");
    assert!(next.history_status().unwrap().cutoff <= start);
    drop(pin);
    cleaned(next, start);
    let changed = next
        .set_history(HistoryOptions {
            window: Some(HistoryWindow::KeepAll),
            max_snapshot_age_seconds: Some(3600),
        })
        .unwrap();
    // Put several entries between the last setting and a new sealed prefix.
    next.put(b"post-election", b"kept").unwrap();
    let through = wait_for_automatic_cut(next, &[&second, &third]);
    assert!(through > cut);
    crash_handle((second, third));

    // No voters have remained up. The old leader is behind the new cut.
    let mut reopen = Options::default();
    reopen.create_if_missing(true);
    reopen.set_masstree(masstree);
    let voters = [
        DB::open(&reopen, root.path(1)).unwrap(),
        join(&two, &root.path(2), 2),
        join(&three, &root.path(3), 3),
    ];
    assert_eq!(voters[0].replica_status().unwrap().peers[0], two.peers[0]);
    let until = Instant::now() + WAIT;
    let leader = loop {
        if let Some(db) = voters
            .iter()
            .find(|db| db.ready() && db.check_authority(Duration::from_millis(500)).is_ok())
        {
            break db;
        }
        assert!(Instant::now() < until, "no leader after restart");
        thread::sleep(Duration::from_millis(20));
    };
    retry(leader, saved);
    assert_eq!(leader.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(leader.get(b"gap").unwrap().unwrap(), b"after election");
    assert_eq!(leader.get(b"post-election").unwrap().unwrap(), b"kept");
    let applied = leader.history_status().unwrap();
    assert_eq!(applied.cutoff, changed.cutoff);
    assert_eq!(applied.window, HistoryWindow::KeepAll);
    assert_eq!(applied.max_snapshot_age_seconds, 3600);
    assert_eq!(
        leader.snapshot_at(time).err().unwrap().kind(),
        ErrorKind::SnapshotTooOld
    );
    assert_eq!(
        leader
            .snapshot_at(applied.cutoff)
            .unwrap()
            .get(b"post-election")
            .unwrap()
            .unwrap(),
        b"cleaned"
    );
    let head = wait_for_automatic_cut(leader, &voters.iter().collect::<Vec<_>>());
    assert!(head > through);
    for voter in &voters {
        let status = voter.replica_status().unwrap();
        assert_eq!(status.group_id, group);
        assert_eq!(status.voters, [1, 2, 3]);
        assert_eq!(status.applied_index, head);
        assert_eq!(status.committed_index, head);
        assert_eq!(status.checkpoint_index, head);
    }
    crash_handle(voters);

    let (expected, records) = retained(&root.path(1), head, applied.cutoff);
    // Cleanup may have removed the original version. Its successor's row
    // generation still counts both the insert and the single overwrite.
    let mut once = expected
        .rows
        .iter()
        .filter(|((_, key, _), _)| key == b"once");
    let (_, row) = once.next().expect("missing once after restart");
    assert_eq!(&row[20..28], &2_u64.to_be_bytes());
    assert_eq!(&row[28..], b"\x01replacement");
    assert!(once.next().is_none(), "extra version of once after cleanup");
    assert_eq!(
        expected
            .rows
            .keys()
            .filter(|(_, k, _)| k == b"post-election")
            .count(),
        2
    );
    assert!(!expected.rows.keys().any(|(_, k, _)| k == b"obsolete"));
    let mut ids = std::collections::BTreeSet::from([expected.database]);
    for server in [2, 3] {
        let (copy, other) = retained(&root.path(server), head, applied.cutoff);
        assert!(ids.insert(copy.database));
        assert_eq!(copy.origin, expected.origin);
        assert_eq!(copy.rows, expected.rows);
        assert_eq!(copy.outcomes, expected.outcomes);
        assert_eq!(other, records);
    }
}

#[test]
fn numbered_retries_survive_cleanup_truncation_and_restart() {
    exercise(false, false);
}

#[test]
fn resumed_founder_preserves_numbered_retries_through_cleanup_and_restart() {
    exercise(true, false);
}

#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_replicas_agree_after_cleanup_truncation_and_restart() {
    exercise(false, true);
}
