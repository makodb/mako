use super::*;
use mako_rocksdb::SessionLimits;
use mako_runtime::wire::{ErrorCode, Message, Reply};

#[test]
fn concurrent_numbers_share_a_prefix_across_lanes_and_close_unused_gaps() {
    let root = Directory::new();
    let mut opts = options(false);
    opts.set_max_transactions(3);
    let db = DB::open(&opts, &root.0).unwrap();
    let mut limits = db.session_limits().unwrap();
    assert_eq!(
        limits,
        SessionLimits {
            idle_ms: 1_800_000,
            window: 128,
            max_sessions: 4096,
            result_bytes: 1_048_576,
        }
    );
    limits.window = 3;
    db.set_session_limits(limits).unwrap();
    let first = db.transaction();
    first.put(b"first", b"a").unwrap();
    let second = db.transaction();
    second.put(b"second", b"b").unwrap();
    let third = db.transaction();
    third.put(b"third", b"c").unwrap();
    let ids = [&first, &second, &third].map(|tx| tx.transaction_id().unwrap());
    assert_eq!(ids.map(|id| id.attempt), [1, 2, 3]);
    assert_eq!(ids.map(|id| id.incarnation), [ids[0].incarnation; 3]);
    assert_ne!(ids[0].worker, ids[1].worker);
    third.commit().unwrap();
    assert_eq!(db.resolve(ids[2]).unwrap(), Outcome::Commit);
    assert_eq!(
        db.put(b"full", b"x").unwrap_err().kind(),
        ErrorKind::SessionBusy
    );

    // Lowering the limit cannot invalidate the two earlier, running bodies.
    limits.window = 1;
    db.set_session_limits(limits).unwrap();
    second.commit().unwrap();
    assert_eq!(db.resolve(ids[1]).unwrap(), Outcome::Commit);
    assert_eq!(db.resolve(ids[2]).unwrap(), Outcome::Commit);
    assert_eq!(
        db.put(b"full", b"x").unwrap_err().kind(),
        ErrorKind::SessionBusy
    );
    first.commit().unwrap();
    for id in ids {
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    }
    // No registration is needed for a discarded local body. The next
    // successful request closes these gaps, even under a window of one.
    let skipped = db.transaction();
    skipped.put(b"unused", b"value").unwrap();
    let fourth = skipped.transaction_id().unwrap();
    assert_eq!(fourth.attempt, 4);
    skipped.rollback().unwrap();
    drop(skipped);
    let dropped = db.transaction();
    dropped.put(b"unused", b"value").unwrap();
    let fifth = dropped.transaction_id().unwrap();
    assert_eq!(fifth.attempt, 5);
    drop(dropped);
    db.put(b"next", b"winner").unwrap();
    for id in ids.into_iter().chain([fourth, fifth]) {
        assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
    }
    assert!(db.pending_transactions().is_empty());
    assert_eq!(db.get(b"full").unwrap(), None);
    assert_eq!(db.get(b"unused").unwrap(), None);
    drop(db);
    opts.create_if_missing(false);
    let db = DB::open(&opts, &root.0).unwrap();
    assert_eq!(db.session_limits().unwrap(), limits);
    // The last handle had an answer for each number, so it closed the session.
    assert_eq!(
        db.resolve(ids[0]).unwrap_err().kind(),
        ErrorKind::SessionExpired
    );
    assert_eq!(
        db.get(b"next").unwrap().as_deref(),
        Some(b"winner".as_slice())
    );
}

#[test]
fn an_unseen_number_is_unknown_and_its_first_request_can_still_commit() {
    let root = Directory::new();
    let mut opts = options(false);
    opts.set_max_transactions(1);
    let db = DB::open(&opts, &root.0).unwrap();
    let tx = db.transaction();
    tx.put(b"first", b"a").unwrap();
    let mut next = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    next.attempt += 1;
    assert_eq!(
        db.resolve(next).unwrap_err().kind(),
        ErrorKind::UnknownCommit
    );
    assert!(db.pending_transactions().is_empty());
    let delayed = db.transaction();
    delayed.put(b"second", b"b").unwrap();
    assert_eq!(delayed.transaction_id(), Some(next));
    delayed.commit().unwrap();
    assert_eq!(db.resolve(next).unwrap(), Outcome::Commit);
}

#[test]
fn busy_expired_and_old_do_not_turn_into_aborts_or_reserve_another_lane() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    let db = open_config(cfg.clone());
    // Another client of this database, which connects over the network.
    let open_other = || {
        let reply = Network::default()
            .call(
                &peers[&0],
                Message::OpenSession(None),
                Duration::from_secs(5),
            )
            .unwrap();
        let Reply::Session(opened) = reply else {
            panic!("unexpected reply {reply:?}")
        };
        opened.map(|session| session.unwrap().client)
    };
    let mut limits = SessionLimits {
        max_sessions: 1,
        ..SessionLimits::default()
    };
    db.set_session_limits(limits).unwrap();
    let tx = db.transaction();
    tx.put(b"live", b"one").unwrap();
    let id = tx.transaction_id().unwrap();
    limits.idle_ms = 100;
    db.set_session_limits(limits).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    // Another body can start on the same session even after a long pause.
    db.put(b"parallel", b"value").unwrap();
    limits.idle_ms = SessionLimits::default().idle_ms;
    db.set_session_limits(limits).unwrap();
    tx.commit().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(open_other().unwrap_err().code, ErrorCode::SessionBusy);
    drop(db);
    cfg.persistence.as_mut().unwrap().create = false;
    let db = open_config(cfg);
    // A clean shutdown frees the place for the next client.
    open_other().unwrap();
    assert_eq!(
        db.put(b"second", b"no").unwrap_err().kind(),
        ErrorKind::SessionBusy
    );
    assert!(db.pending_transactions().is_empty());
    limits.idle_ms = 100;
    db.set_session_limits(limits).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    db.put(b"second", b"yes").unwrap();
    assert_eq!(
        db.resolve(id).unwrap_err().kind(),
        ErrorKind::SessionExpired
    );
    assert!(db.pending_transactions().is_empty());
    limits.idle_ms = SessionLimits::default().idle_ms;
    db.set_session_limits(limits).unwrap();
    assert_eq!(db.get(b"live").unwrap().as_deref(), Some(b"one".as_slice()));
    assert_eq!(
        db.get(b"second").unwrap().as_deref(),
        Some(b"yes".as_slice())
    );
}

#[test]
fn new_work_after_a_pause_uses_a_new_session() {
    let root = Directory::new();
    let db = DB::open(&options(false), &root.0).unwrap();
    let tx = db.transaction();
    tx.put(b"before", b"pause").unwrap();
    let old = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    db.set_session_limits(SessionLimits {
        idle_ms: 200,
        ..SessionLimits::default()
    })
    .unwrap();
    for round in 0..3u8 {
        std::thread::sleep(Duration::from_millis(400));
        if round % 2 == 0 {
            assert_eq!(
                db.get(b"before").unwrap().as_deref(),
                Some(b"pause".as_slice())
            );
        }
        db.put(b"after", [round]).unwrap();
        assert_eq!(db.get(b"after").unwrap(), Some(vec![round]));
        assert_eq!(
            db.resolve(old).unwrap_err().kind(),
            ErrorKind::SessionExpired
        );
    }
    assert!(db.pending_transactions().is_empty());
}

#[test]
fn an_abandoned_number_resolves_to_an_abort() {
    let root = Directory::new();
    let db = DB::open(&options(false), &root.0).unwrap();
    let tx = db.transaction();
    tx.put(b"never", b"committed").unwrap();
    let id = tx.transaction_id().unwrap();
    // Its body can still commit, so there is no answer yet.
    assert!(db.resolve(id).is_err());
    tx.rollback().unwrap();
    drop(tx);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
    db.put(b"next", b"value").unwrap();
    assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
    assert_eq!(db.get(b"never").unwrap(), None);
}
