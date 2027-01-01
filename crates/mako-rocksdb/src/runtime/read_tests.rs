//! Observe the durable journal and state machine of each real server, including
//! followers and remote owners. Keep creation, elections and writes outside
//! each interval measured for reads.
use super::*;

struct Server {
    db: DB,
    node: Handle,
    native: Arc<Native>,
}

fn start(config: Config, peers: Vec<ReplicaPeer>) -> Server {
    let (owner, node) = NodeOwner::start(config.clone()).unwrap();
    let native = Arc::new(Native::new(
        Owner::Standalone(owner),
        node.clone(),
        config,
        peers,
    ));
    let db = DB::from_backend(native.clone()).unwrap();
    Server { db, node, native }
}

fn cluster(root: &Path, shards: u32, voters: u16) -> Vec<Server> {
    if voters != 0 {
        assert_eq!(shards, 1);
    }
    start_shards(root, &vec![voters; shards as usize])
}

fn start_shards(root: &Path, voters: &[u16]) -> Vec<Server> {
    let shards = voters.len() as u32;
    let peers: Vec<Vec<_>> = voters
        .iter()
        .map(|&count| {
            (1..=count)
                .map(|id| ReplicaPeer {
                    id,
                    raft_address: mako_test_ports::address(),
                    transaction_address: mako_test_ports::address(),
                })
                .collect()
        })
        .collect();
    let mut routes = BTreeMap::new();
    let mut groups = BTreeMap::new();
    for (owner, set) in (0..shards).zip(&peers) {
        if let Some(first) = set.first() {
            routes.insert(owner, first.transaction_address.clone());
            groups.insert(
                owner,
                w::ReplicaSet {
                    group: 87100 + u64::from(owner),
                    endpoints: set.iter().map(|p| p.transaction_address.clone()).collect(),
                },
            );
        } else {
            routes.insert(owner, mako_test_ports::address());
        }
    }
    let mut servers = Vec::new();
    for (owner, (&voters, peers)) in (0..shards).zip(voters.iter().zip(&peers)) {
        for replica_id in 1..=voters.max(1) {
            let dir = root.join(format!("shard-{owner}-{replica_id}"));
            let mut options = Options::default();
            options.set_max_transactions(if voters == 0 { 3 } else { 1 });
            if voters != 0 {
                options
                    .set_replication(ReplicationOptions {
                        group_id: groups[&owner].group,
                        replica_id,
                        initial_voters: (1..=voters).collect(),
                        peers: peers.clone(),
                    })
                    .unwrap();
            }
            let mut config = DB::raw_config(
                &options,
                &dir.join("data"),
                dir.join("node"),
                true,
                ["default", "other"],
            )
            .unwrap();
            config.owner = owner;
            config.nodes = shards;
            config.tables[1].initial_owner = shards - 1;
            config.replica_groups = groups.clone();
            if voters == 0 {
                config.listen = routes[&owner].clone();
            }
            if voters == 0 || shards > 1 {
                config.peers = routes.clone();
                config.peers.insert(owner, config.listen.clone());
            }
            servers.push(start(config, peers.clone()));
        }
    }
    servers
}

fn leader(servers: &[Server]) -> &Server {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(s) = servers
            .iter()
            .find(|s| s.db.ready() && s.db.check_authority(TIMEOUT).is_ok())
        {
            return s;
        }
        assert!(Instant::now() < deadline, "no ready leader");
        thread::sleep(Duration::from_millis(10));
    }
}

#[derive(Debug, PartialEq)]
struct Counts {
    records: u64,
    journal_batches: u64,
    application_batches: u64,
    results: mako_storage_api::Metadata,
}

fn counts(servers: &[Server]) -> Vec<Counts> {
    let deadline = Instant::now() + TIMEOUT;
    // Some followers can still be applying the last write.
    let committed: Vec<_> = servers
        .iter()
        .map(|s| s.node.raft_status().unwrap().committed.index)
        .collect();
    servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let target = servers
                .iter()
                .zip(&committed)
                .filter(|(peer, _)| peer.node.store.owner == s.node.store.owner)
                .map(|(_, &at)| at)
                .max()
                .unwrap();
            loop {
                let status = s.node.raft_status().unwrap();
                assert!(status.healthy());
                if status.applied.index >= target && status.committed == status.applied {
                    // Count journal and application batches even when the
                    // embedded writer defers the disk barrier. Also compare
                    // transaction, gateway receipt and control reply keys/values.
                    let db = s.node.store.database.persistent().unwrap();
                    assert!(db.durable());
                    let at = db.position().unwrap().index;
                    assert_eq!(at, status.applied.index);
                    return Counts {
                        records: status.applied.index,
                        journal_batches: status.durable_sequence,
                        application_batches: at,
                        results: db
                            .metadata()
                            .unwrap()
                            .into_iter()
                            .filter(|(k, _)| matches!(k.first(), Some(2 | 3 | 5)))
                            .collect(),
                    };
                }
                assert!(
                    Instant::now() < deadline,
                    "server {i} did not apply {target}"
                );
                thread::sleep(Duration::from_millis(5));
            }
        })
        .collect()
}

fn quiet(servers: &[Server], label: &str, read: impl FnOnce()) {
    let before = counts(servers);
    eprintln!("start {label}");
    read();
    eprintln!("end {label}");
    let after = counts(servers);
    for (a, b) in before.iter().zip(&after) {
        eprintln!(
            "{label} records={} journal_batches={} application_batches={} saved_results={}->{}",
            b.records - a.records,
            b.journal_batches - a.journal_batches,
            b.application_batches - a.application_batches,
            a.results.len(),
            b.results.len()
        );
    }
    assert_eq!(before, after, "{label}");
}

// The first write makes the default history cutoff due, even on an idle
// database. Let the independent collector log it on every member before
// counting. No entry, including a history entry, is ignored by quiet().
fn wait_for_first_cutoff(servers: &[Server]) {
    let deadline = Instant::now() + TIMEOUT;
    for (i, server) in servers.iter().enumerate() {
        let db = server.node.store.database.persistent().unwrap();
        while db.history_mark().0.is_zero() {
            assert!(
                Instant::now() < deadline,
                "server {i} has no history cutoff"
            );
            thread::sleep(Duration::from_millis(5));
        }
        // Publication precedes the per-family MANIFEST syncs. Complete the
        // same idempotent refresh under the collector's family edit lock.
        db.refresh_history().unwrap();
    }
}

fn exercise(label: &str, shards: u32, voters: u16) {
    let root = std::env::temp_dir().join(format!("embedded-reads-{label}-{}", std::process::id()));
    let servers = cluster(&root, shards, voters);
    let db = if shards > 1 {
        for server in &servers {
            server.db.wait_ready(TIMEOUT).unwrap();
        }
        &servers[0].db
    } else {
        &leader(&servers).db
    };
    let cf = db.cf_handle("other").unwrap();
    quiet(&servers, "cold", || {
        assert_eq!(db.get(b"new").unwrap(), None);
        assert_eq!(db.get_cf(cf, b"new").unwrap(), None);
        assert_eq!(db.multi_get([b"a", b"b"]), [Ok(None), Ok(None)]);
    });
    db.put(b"a", b"old").unwrap();
    let snapshot = db.snapshot();
    assert_eq!(snapshot.get(b"a").unwrap(), Some(b"old".to_vec()));
    db.put(b"a", b"new").unwrap();
    db.put_cf(cf, b"a", b"other").unwrap();
    wait_for_first_cutoff(&servers);
    quiet(&servers, "plain", || {
        thread::scope(|scope| {
            scope
                .spawn(|| {
                    let options = ReadOptions::default();
                    let new = Some(b"new".to_vec());
                    let other = Some(b"other".to_vec());
                    assert_eq!(db.get(b"a").unwrap(), new);
                    assert_eq!(db.get_opt(b"a", &options).unwrap(), new);
                    assert_eq!(db.get_cf(cf, b"a").unwrap(), other);
                    assert_eq!(db.get_cf_opt(cf, b"a", &options).unwrap(), other);
                    assert_eq!(
                        db.multi_get([b"a", b"b", b"a"]),
                        [Ok(new.clone()), Ok(None), Ok(new)]
                    );
                })
                .join()
                .unwrap()
        });
        assert_eq!(snapshot.get(b"a").unwrap(), Some(b"old".to_vec()));
        assert!(db.pending_transactions().is_empty());
    });
    drop(snapshot);
    if shards == 1 && voters == 0 {
        let before = counts(&servers).remove(0);
        eprintln!("start explicit");
        let tx = db.transaction();
        assert_eq!(tx.get(b"a").unwrap(), Some(b"new".to_vec()));
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        eprintln!("end explicit");
        let after = counts(&servers).remove(0);
        assert_eq!(after.records - before.records, 4);
        assert_eq!(after.journal_batches - before.journal_batches, 4);
        assert_eq!(after.application_batches - before.application_batches, 4);
        assert_ne!(after.results, before.results);
        assert_eq!(after.results.len(), 1);
    }
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn embedded_reads_are_quiet_on_one_server() {
    exercise("one", 1, 0);
}

#[test]
fn embedded_reads_are_quiet_on_all_three_replicas() {
    exercise("three", 1, 3);
}

#[test]
fn embedded_reads_are_quiet_on_both_shards() {
    exercise("shards", 2, 0);
}

#[test]
fn a_changed_value_or_absence_rejects_the_entire_read() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = std::env::temp_dir().join(format!("read-validate-{}", std::process::id()));
    let servers = cluster(&root, 1, 0);
    let db = &leader(&servers).db;
    db.put(b"a", b"old").unwrap();
    for changed in [b"a", b"b"] {
        let calls = AtomicUsize::new(0);
        let writer = db.clone();
        let checked = db.with_transaction_admission(Arc::new(move |_| {
            if calls.fetch_add(1, Ordering::Relaxed) == 2 {
                // Both observations are buffered. Invalidate just one.
                writer.put(changed, b"new")?;
            }
            Ok(())
        }));
        let results = checked.multi_get([b"a", b"b"]);
        assert_eq!(results.len(), 2);
        for result in results {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Busy);
            assert_eq!(error.transaction_id(), None);
        }
        assert!(checked.pending_transactions().is_empty());
        assert_eq!(db.get(changed).unwrap(), Some(b"new".to_vec()));
    }
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_read_deadline_covers_waiting_for_stream_recovery() {
    let root = std::env::temp_dir().join(format!("read-handoff-{}", std::process::id()));
    let servers = cluster(&root, 1, 0);
    let server = leader(&servers);
    let native = &server.native;
    thread::scope(|scope| {
        let stalled = native.0.recovered_term.lock().unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        scope.spawn(move || {
            let result = native.begin_read(Instant::now() + Duration::from_millis(50));
            send.send(result.err()).unwrap();
        });
        let error = receive
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        assert_eq!(error.kind(), ErrorKind::TryAgain);
        assert_eq!(error.transaction_id(), None);
        assert_eq!(native.0.lanes.lock().unwrap().waiting, 1);
        drop(stalled);
    });
    let deadline = Instant::now() + TIMEOUT;
    while native.0.lanes.lock().unwrap().waiting != 0 {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    quiet(&servers, "handoff", || {
        assert_eq!(server.db.get(b"a").unwrap(), None)
    });
    // Also expire after enrollment. Only the caller should stop waiting.
    // An acknowledged Abort must leave the stream reusable.
    let end = Instant::now() + Duration::from_secs(1);
    let mut session = native.begin_read(end).unwrap();
    assert_eq!(session.get(1, b"a").unwrap(), None);
    thread::sleep(end.saturating_duration_since(Instant::now()));
    let error = session.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TryAgain);
    assert_eq!(error.transaction_id(), None);
    let limit = Instant::now() + TIMEOUT;
    loop {
        {
            let lanes = native.0.lanes.lock().unwrap();
            assert!(!lanes.slots.iter().any(|s| matches!(s, Lane::ReadFenced)));
            if lanes.slots.iter().all(|s| matches!(s, Lane::Free)) {
                break;
            }
        }
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(1));
    }
    server.db.put(b"a", b"next").unwrap();
    assert!(server.db.pending_transactions().is_empty());

    // An expired caller can leave recovery behind, but the last DB handle
    // must wait for it before returning the directory to the next opener.
    let shared = native.0.clone();
    let mut config = shared.config.clone();
    config.persistence.as_mut().unwrap().create = false;
    let stalled = shared.recovered_term.lock().unwrap();
    let error = native.begin_read(Instant::now()).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::TryAgain);
    assert_eq!(shared.lanes.lock().unwrap().waiting, 1);
    let (closed, wait) = mpsc::channel();
    let closer = thread::spawn(move || {
        drop(servers);
        closed.send(()).unwrap();
    });
    assert!(matches!(
        wait.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(stalled);
    drop(shared);
    closer.join().unwrap();
    let reopened = DB::open_config(config).unwrap();
    assert_eq!(reopened.get(b"a").unwrap(), Some(b"next".to_vec()));
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn plain_reads_share_the_window_without_consuming_a_saved_result() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = std::env::temp_dir().join(format!("read-window-{}", std::process::id()));
    let servers = cluster(&root, 1, 0);
    let db = &leader(&servers).db;
    db.set_session_limits(SessionLimits {
        window: 1,
        ..Default::default()
    })
    .unwrap();
    // A cold read and the first recoverable transaction also share a window.
    let other = db.clone();
    let nested = db.with_transaction_admission(Arc::new(move |_| {
        let e = other.get(b"a").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::SessionBusy);
        assert_eq!(e.transaction_id(), None);
        Ok(())
    }));
    quiet(&servers, "overlap", || {
        assert_eq!(nested.get(b"a").unwrap(), None)
    });
    drop(nested);
    let pending = db.transaction();
    pending.put(b"a", b"value").unwrap();
    quiet(&servers, "gap", || {
        let e = db.get(b"a").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::SessionBusy);
        assert_eq!(e.transaction_id(), None);
    });
    let id = pending.transaction_id().unwrap();
    pending.commit().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    wait_for_first_cutoff(&servers);
    quiet(&servers, "delivered", || {
        for _ in 0..3 {
            assert_eq!(db.get(b"a").unwrap(), Some(b"value".to_vec()));
        }
        assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
    });
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let checked = db.with_transaction_admission(Arc::new(move |_| {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }));
    quiet(&servers, "lost", || {
        DROP_COMMIT_REPLY.set(true);
        assert_eq!(checked.get(b"a").unwrap(), Some(b"value".to_vec()));
        assert_eq!(count.load(Ordering::Relaxed), 4);
        assert!(db.pending_transactions().is_empty());
    });
    drop(checked);
    db.put(b"a", b"next").unwrap();
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn a_slow_sync_holds_the_window_until_its_result_is_delivered() {
    let root = std::env::temp_dir().join(format!("read-sync-{}", std::process::id()));
    let servers = cluster(&root, 1, 0);
    let server = leader(&servers);
    let db = &server.db;
    let window = db.session_limits().unwrap().window;
    assert_eq!(window, 128);
    thread::scope(|scope| {
        let (syncing, paused) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let first = scope.spawn(move || {
            let mut write = WriteOptions::default();
            write.set_sync(true);
            let tx = db.transaction_opt(&write, &Default::default());
            tx.put(b"slow", b"applied").unwrap();
            let id = tx.transaction_id().unwrap();
            BEFORE_SYNC.set(Some(Box::new(move || {
                syncing.send(id).unwrap();
                resume.recv_timeout(TIMEOUT).unwrap();
            })));
            tx.commit().unwrap();
        });
        let id = paused.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(id.attempt, 1);
        // The write is already visible. Ordinary writes and reads both
        // consume numbers, but none can acknowledge the forced commit.
        for n in 2..=window {
            if n % 2 == 0 {
                db.put(b"ordinary", n.to_be_bytes()).unwrap();
            } else {
                assert_eq!(db.get(b"slow").unwrap().unwrap(), b"applied");
            }
        }
        let waiting = server.native.0.session.on_next_wait();
        let read = scope.spawn(|| db.get(b"ordinary").unwrap());
        waiting.recv_timeout(TIMEOUT).unwrap();
        let write = scope.spawn(|| {
            let tx = db.transaction();
            tx.put(b"next", b"value").unwrap();
            let next = tx.transaction_id().unwrap();
            tx.commit().unwrap();
            next
        });
        assert!(!read.is_finished());
        release.send(()).unwrap();
        first.join().unwrap();
        assert_eq!(read.join().unwrap().unwrap(), window.to_be_bytes());
        let next = write.join().unwrap();
        assert_eq!(next.session(), id.session());
        assert_eq!(next.attempt, u64::from(window) + 2);
        assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
    });
    assert!(db.pending_transactions().is_empty());
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn cold_read_cleanup_and_result_resolution_wake_waiters() {
    let root = std::env::temp_dir().join(format!("read-room-{}", std::process::id()));
    let servers = cluster(&root, 1, 0);
    let server = leader(&servers);
    let db = &server.db;
    let session = &server.native.0.session;
    db.set_session_limits(SessionLimits {
        window: 1,
        ..Default::default()
    })
    .unwrap();
    let cold = server.native.begin_read(Instant::now() + TIMEOUT).unwrap();
    assert!(!session.is_open());
    thread::scope(|scope| {
        let waiting = session.on_next_wait();
        let write = scope.spawn(|| db.put(b"first", b"value"));
        waiting.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(session.close().unwrap_err().code, w::ErrorCode::SessionBusy);
        // A later caller with a shorter deadline can leave the queue. This
        // thread itself owns the read preventing progress.
        let start = Instant::now();
        let deadline = start + Duration::from_secs(1);
        let error = server.native.begin_read(deadline).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::SessionBusy);
        assert_eq!(error.transaction_id(), None);
        assert!(start.elapsed() >= Duration::from_millis(500));
        assert!(!write.is_finished());
        cold.rollback().unwrap();
        write.join().unwrap().unwrap();
    });

    // Plenty of numbers, but the one missing reply fills the byte budget.
    db.set_session_limits(SessionLimits {
        result_bytes: 1,
        ..Default::default()
    })
    .unwrap();
    let tx = db.transaction();
    tx.put(b"lost", b"committed").unwrap();
    let id = tx.transaction_id().unwrap();
    DROP_COMMIT_REPLY.set(true);
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
    thread::scope(|scope| {
        let waiting = session.on_next_wait();
        let write = scope.spawn(|| db.put(b"next", b"value"));
        waiting.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(db.pending_transactions(), [id]);
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        write.join().unwrap().unwrap();
    });
    assert_eq!(db.get(b"lost").unwrap().unwrap(), b"committed");
    assert!(db.pending_transactions().is_empty());
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn read_restarts_if_the_term_changes_before_certification() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = std::env::temp_dir().join(format!("read-term-{}", std::process::id()));
    let servers = cluster(&root, 1, 1);
    let server = leader(&servers);
    server.db.put(b"a", b"committed").unwrap();
    let node = server.node.clone();
    let original = node.raft_status().unwrap().term;
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let db = server.db.with_transaction_admission(Arc::new(move |term| {
        if calls.fetch_add(1, Ordering::Relaxed) == 1 {
            // The value has reached the coordinator. Revoke its permit now.
            assert_eq!(term, Some(original));
            node.raft_for_test()
                .step_down(original, Instant::now() + Duration::from_millis(50))
                .unwrap();
        }
        Ok(())
    }));
    assert_eq!(db.get(b"a").unwrap(), Some(b"committed".to_vec()));
    assert!(count.load(Ordering::Relaxed) >= 4);
    assert!(server.node.raft_status().unwrap().term > original);
    assert!(db.pending_transactions().is_empty());
    db.put(b"a", b"again").unwrap();
    drop(db);
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn a_leader_outage_longer_than_the_read_deadline_does_not_cost_a_stream() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = std::env::temp_dir().join(format!("read-recover-{}", std::process::id()));
    let servers = cluster(&root, 1, 1);
    let server = leader(&servers);
    server.db.put(b"a", b"committed").unwrap();
    let node = server.node.clone();
    let original = node.raft_status().unwrap().term;
    let calls = AtomicUsize::new(0);
    let checked = server.db.with_transaction_admission(Arc::new(move |term| {
        if calls.fetch_add(1, Ordering::Relaxed) == 1 {
            assert_eq!(term, Some(original));
            node.raft_for_test()
                .step_down(original, Instant::now() + 3 * TIMEOUT)
                .unwrap();
        }
        Ok(())
    }));
    let started = Instant::now();
    let error = checked.get(b"a").unwrap_err();
    assert!(started.elapsed() < TIMEOUT + Duration::from_secs(1));
    assert_eq!(error.kind(), ErrorKind::TryAgain);
    assert_eq!(error.transaction_id(), None);
    assert!(checked.pending_transactions().is_empty());
    // Let this one-stream handle serve again without closing the database.
    server
        .node
        .raft_for_test()
        .defer_election(Instant::now(), false)
        .unwrap();
    let current = leader(&servers);
    assert!(current.node.raft_status().unwrap().term > original);
    assert!(!current
        .native
        .0
        .lanes
        .lock()
        .unwrap()
        .slots
        .iter()
        .any(|s| matches!(s, Lane::ReadFenced)));
    assert_eq!(current.db.get(b"a").unwrap(), Some(b"committed".to_vec()));
    current.db.put(b"a", b"again").unwrap();
    drop(checked);
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn losing_a_majority_before_certification_never_delivers_the_buffered_read() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = std::env::temp_dir().join(format!("read-quorum-{}", std::process::id()));
    let mut servers = cluster(&root, 1, 3);
    let first = leader(&servers);
    first.db.put(b"a", b"committed").unwrap();
    let index = servers.iter().position(|s| std::ptr::eq(s, first)).unwrap();
    let old = servers.remove(index);
    let node = old.node.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let db = old.db.with_transaction_admission(Arc::new(move |_| {
        // After both keys, before the shared validation barrier.
        if calls.fetch_add(1, Ordering::Relaxed) == 2 {
            node.raft_for_test().set_isolated(true);
        }
        Ok(())
    }));
    let started = Instant::now();
    for result in db.multi_get([b"a", b"b"]) {
        let e = result.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::TryAgain);
        assert_eq!(e.transaction_id(), None);
    }
    assert!(started.elapsed() < TIMEOUT + Duration::from_secs(1));
    assert!(count.load(Ordering::Relaxed) >= 3);
    assert!(db.pending_transactions().is_empty());
    let new = leader(&servers);
    thread::scope(|scope| {
        scope
            .spawn(|| assert_eq!(new.db.get(b"a").unwrap(), Some(b"committed".to_vec())))
            .join()
            .unwrap();
    });
    old.node.raft_for_test().set_isolated(false);
    drop(db);
    drop(old);
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn a_delayed_leader_confirmation_can_retry_the_whole_read() {
    use mako_runtime::{gateway_protocol::GatewayClient, rpc::Network};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use sto_core::protocol::contracts::Transport;

    // Hold the first round past discovery's 500 ms per-peer cap. All
    // messages are delivered. The next round can confirm the same leader.
    fn delay_round(server: &Server) {
        let peers = Mutex::new(std::collections::BTreeSet::new());
        server
            .node
            .raft_for_test()
            .set_replication_hook(move |peer, _, _, reply| {
                if !reply && peers.lock().unwrap().insert(peer) {
                    thread::sleep(Duration::from_millis(720));
                }
                true
            });
    }

    struct Discovery(Arc<Network>, AtomicUsize);
    impl Transport for Discovery {
        fn call(
            &self,
            address: &str,
            message: w::Message,
            timeout: Duration,
        ) -> w::Result<w::Reply> {
            if matches!(message, w::Message::ConfirmLeader { .. }) {
                self.1.fetch_add(1, Ordering::Relaxed);
            }
            self.0.call(address, message, timeout)
        }
    }

    let root = std::env::temp_dir().join(format!("read-discovery-{}", std::process::id()));
    let servers = start_shards(&root, &[1, 3]);
    let local = leader(&servers[..1]);
    let remote = leader(&servers[1..]);
    let cf = local.db.cf_handle("other").unwrap();
    local.db.put_cf(cf, b"k", b"committed").unwrap();
    let table = w::TableKey {
        table: 2,
        warehouse: 0,
    };
    let target = local.node.schema.target(table, b"k", 0, false).unwrap();
    assert_eq!(target.owner, 1);
    let expected = Some(b"committed".to_vec());
    let config = &local.native.0.config;

    // Client::run leaves replay of application code to the caller. Exercise
    // the same whole-body retry as the transaction example.
    let mut client = Client::new(
        local.node.network.clone(),
        config.peers.clone(),
        w::Stream { node: 0, worker: 0 },
        0,
        TIMEOUT,
    )
    .unwrap();
    for (&owner, group) in &config.replica_groups {
        client.set_replicas(owner, group.clone()).unwrap();
    }
    let store = &local.node.store;
    let mut worker = store.database.worker().unwrap();
    let read = |tx: &mut client::Transaction<'_, '_>| tx.get(&target, b"k");
    delay_round(remote);
    let error = client.run(store.clone(), &mut worker, read).unwrap_err();
    assert_eq!(error.code, w::ErrorCode::RouteChanged);
    assert!(!client.is_fenced());
    assert_eq!(
        client.run(store.clone(), &mut worker, read).unwrap(),
        expected
    );
    drop((worker, client));

    let transport = Arc::new(Discovery(local.node.network.clone(), AtomicUsize::new(0)));
    let mut gateway = GatewayClient::connect(
        transport.clone(),
        remote.native.0.config.listen.clone(),
        TIMEOUT,
    )
    .unwrap();
    gateway
        .set_replicas(1, config.replica_groups[&1].clone())
        .unwrap();
    assert_eq!(gateway.get(target.clone(), b"k").unwrap(), expected);
    transport.1.store(0, Ordering::Relaxed);
    delay_round(remote);
    assert_eq!(gateway.get(target, b"k").unwrap(), expected);
    assert!(transport.1.load(Ordering::Relaxed) >= 2);

    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let db = local.db.with_transaction_admission(Arc::new(move |_| {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }));
    delay_round(remote);
    assert_eq!(db.get_cf(cf, b"k").unwrap(), expected);
    // First operation interrupted, then one operation and final admission.
    assert!(attempts.load(Ordering::Relaxed) >= 3);
    assert!(db.pending_transactions().is_empty());
    drop((db, gateway, transport));
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
fn uncertain_open(kind: sto_core::protocol::sessions::Kind) {
    use mako_runtime::gateway_client::GatewayClient;
    use sto_core::protocol::sessions::{issued_id, Kind, Live};

    fn live(server: &Server) -> BTreeMap<u64, Live> {
        let storage = server.node.store.database.persistent().unwrap();
        storage
            .metadata()
            .unwrap()
            .into_iter()
            .filter(|(key, _)| key.first() == Some(&4))
            .map(|(key, value)| (w::decode(&key[1..]).unwrap(), w::decode(&value).unwrap()))
            .collect()
    }

    fn gateway(server: &Server) -> GatewayClient {
        GatewayClient::connect(server.native.0.config.listen.clone(), TIMEOUT).unwrap()
    }

    // Deliver one new record to every voter. The proposer loses its term
    // without knowing whether the record will survive.
    fn lose_reply(servers: &[Server], operation: impl FnOnce(&Server)) -> (&Server, u64) {
        let old = leader(servers);
        let before = old.db.check_authority(TIMEOUT).unwrap();
        let index = before.committed_index + 1;
        let host = old.node.raft_for_test();
        let node = old.node.clone();
        // Permit the read barriers before the proposal. Deliver the append to both
        // followers but lose every reply once the new entry is in the log.
        host.set_replication_hook(move |_, _, _, reply| {
            !reply || node.raft_status().unwrap().raft_last_index.unwrap() < index
        });
        thread::scope(|scope| {
            scope.spawn(|| {
                let until = Instant::now() + TIMEOUT;
                while servers
                    .iter()
                    .any(|s| s.node.raft_status().unwrap().raft_last_index != Some(index))
                {
                    assert!(Instant::now() < until, "proposal {index} did not replicate");
                    thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(host.status().committed.index, index - 1);
                host.step_down(before.term, Instant::now() + TIMEOUT)
                    .unwrap();
                host.set_replication_hook(|_, _, _, _| true);
            });
            operation(old);
        });
        let next = servers.iter().find(|s| !std::ptr::eq(*s, old)).unwrap();
        next.node.raft_for_test().campaign().unwrap();
        let new = leader(servers);
        assert!(!std::ptr::eq(old, new));
        assert!(new.node.raft_status().unwrap().term > before.term);
        host.defer_election(Instant::now(), false).unwrap();
        (new, index)
    }

    let root = std::env::temp_dir().join(format!("lost-open-{kind:?}-{}", std::process::id()));
    let servers = cluster(&root, 1, 3);
    let limits = SessionLimits {
        max_sessions: 2,
        ..Default::default()
    };
    // Another session command can also be uncertain before numbering.
    // Changing a limit has a visible effect, so its answer must stay unknown.
    let (current, _) = lose_reply(&servers, |old| {
        let error = old.db.set_session_limits(limits).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownCommit, "{error}");
    });
    assert_eq!(current.db.session_limits().unwrap(), limits);
    for count in 1..=limits.max_sessions {
        let (new, open) = lose_reply(&servers, |old| match kind {
            Kind::Client => {
                let tx = old.db.transaction();
                let error = tx.get(b"a").unwrap_err();
                assert_eq!(error.kind(), ErrorKind::TryAgain, "{error}");
                assert_eq!(error.transaction_id(), None);
                assert_eq!(tx.transaction_id(), None);
                assert!(old.db.pending_transactions().is_empty());
            }
            Kind::Gateway => {
                // Exercise both explicit number selection and the Open
                // performed implicitly by a first mutation.
                let error = if count == 1 {
                    gateway(old).request_id().unwrap_err()
                } else {
                    let table = w::TableKey {
                        table: 1,
                        warehouse: 0,
                    };
                    let target = old.node.schema.target(table, b"a", 0, false).unwrap();
                    gateway(old).put(target, b"a", b"must not run").unwrap_err()
                };
                assert_eq!(error.code, w::ErrorCode::RouteChanged, "{error}");
            }
        });
        // The successor committed the unused Open but no transaction.
        let sessions = live(new);
        assert_eq!(sessions.len(), count as usize);
        let unused = &sessions[&issued_id(open).unwrap()];
        assert_eq!((unused.kind, unused.ack, unused.stored), (kind, 0, 0));
    }

    let current = leader(&servers);
    let tx = current.db.transaction();
    assert_eq!(tx.get(b"a").unwrap_err().kind(), ErrorKind::SessionBusy);
    assert_eq!(tx.transaction_id(), None);
    assert_eq!(
        gateway(current).request_id().unwrap_err().code,
        w::ErrorCode::SessionBusy
    );
    assert_eq!(live(current).len(), limits.max_sessions as usize);
    drop(tx);

    // Let the normal expiry worker reclaim both unused sessions.
    current
        .db
        .set_session_limits(SessionLimits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    let until = Instant::now() + TIMEOUT;
    while servers.iter().any(|s| !live(s).is_empty()) {
        assert!(
            Instant::now() < until,
            "unused {kind:?} sessions did not expire"
        );
        thread::sleep(Duration::from_millis(10));
    }
    current.db.set_session_limits(limits).unwrap();
    let tx = current.db.transaction();
    assert_eq!(tx.get(b"a").unwrap(), None);
    assert_eq!(tx.transaction_id().unwrap().attempt, 1);
    tx.commit().unwrap();
    assert_eq!(gateway(current).request_id().unwrap().1, 1);
    drop(servers);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "native-fixtures")]
#[test]
fn uncertain_embedded_open_is_retryable_before_the_first_number() {
    uncertain_open(sto_core::protocol::sessions::Kind::Client);
}

#[cfg(feature = "native-fixtures")]
#[test]
fn uncertain_gateway_open_is_retryable_before_the_first_number() {
    uncertain_open(sto_core::protocol::sessions::Kind::Gateway);
}
