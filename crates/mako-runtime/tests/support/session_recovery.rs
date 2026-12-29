//! Sessions whose requests stall, conflict, expire or end early.
use super::sessions::{descriptor, gateway, metadata, resume};
use super::*;
use mako_runtime::{
    client::{resolve_issued, resolve_transaction, ClientSession},
    gateway_client::GatewayClient,
};
use mako_sharding::gateway as core;
use parking_lot::Mutex;
use std::time::Instant;
use sto_core::protocol::{
    contracts::{CommitLog, CommitPermit},
    journal::{Entry, Journal, Outcome, Record, TransactionId},
    sessions::{Kind as SessionKind, Limits, SessionKey, Sessions},
};

/// Forwards to the real log, except for the records selected by a test.
struct Faults {
    log: Arc<LocalLog>,
    fail: Mutex<Vec<Fault>>,
    begins: Mutex<Vec<TransactionId>>,
}
struct Fault {
    selects: fn(&Record) -> bool,
    code: ErrorCode,
    /// Whether the record reaches the log and just the reply is lost.
    applied: bool,
}
impl Faults {
    fn next(&self, times: usize, code: ErrorCode, applied: bool, selects: fn(&Record) -> bool) {
        self.fail.lock().extend((0..times).map(|_| Fault {
            selects,
            code,
            applied,
        }));
    }
}
impl Journal for Faults {
    fn durable(&self) -> bool {
        self.log.durable()
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        if let Record::Begin(tx) = record {
            self.begins.lock().push(tx.id);
        }
        let fault = {
            let mut faults = self.fail.lock();
            let found = faults.iter().position(|fault| (fault.selects)(record));
            found.map(|i| faults.remove(i))
        };
        let Some(fault) = fault else {
            return self.log.apply(record);
        };
        if fault.applied {
            self.log.apply(record)?;
        }
        Err(Error::new(fault.code, "injected fault"))
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        self.log.lookup(id)
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        self.log.entries()
    }
}
impl CommitLog for Faults {
    fn sessions(&self) -> Option<&dyn Sessions> {
        self.log.sessions()
    }
    fn persistent(&self) -> bool {
        self.log.persistent()
    }
    fn checkpoint(&self) -> Result<(u64, u64)> {
        CommitLog::checkpoint(&*self.log)
    }
    fn publish(&self, id: TransactionId, effect: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        self.log.publish(id, effect)
    }
    fn ready(&self) -> bool {
        self.log.ready()
    }
    fn health(&self) -> Result<()> {
        self.log.health()
    }
    fn shutdown(&self) {
        self.log.shutdown()
    }
    fn replica_status(&self, owner: u32) -> ReplicaStatus {
        self.log.replica_status(owner)
    }
    fn retains_gateway_receipts(&self) -> bool {
        self.log.retains_gateway_receipts()
    }
    fn gateway_receipt(&self, request: &GatewayRequest) -> Result<Option<GatewayResponse>> {
        self.log.gateway_receipt(request)
    }
    fn admit(&self) -> Result<Box<dyn CommitPermit>> {
        self.log.admit()
    }
    fn append(&self, bytes: &[u8], commit_time: CommitTime) -> Result<()> {
        self.log.append(bytes, commit_time)
    }
}

fn start_faulty(root: &Path) -> (Arc<Faults>, Arc<Store>) {
    let (log, store) = start(root, true);
    stop(log, store);
    let log = LocalLog::new(Duration::from_secs(5)).unwrap();
    let faults = Arc::new(Faults {
        log: log.clone(),
        fail: Mutex::default(),
        begins: Mutex::default(),
    });
    let store = Store::with_engine(
        0,
        false,
        faults.clone(),
        mako_storage_rocksdb::database(root.join("data"), 0, true).unwrap(),
    )
    .unwrap();
    let schema = attach(&store, false);
    log.start_engine(
        local_config(root, false),
        &store,
        schema,
        b"checkpoint fixture".to_vec(),
    )
    .unwrap();
    (faults, store)
}
fn stop_faulty(log: Arc<Faults>, store: Arc<Store>) {
    store.shutdown();
    log.shutdown();
}

fn write(client: &mut Client, store: &Arc<Store>, key: &[u8]) -> Result<()> {
    let mut worker = store.database.worker().unwrap();
    client.run(store.clone(), &mut worker, |tx| {
        tx.mutate(&target(), Mutation::Put, key, b"value")
            .map(|_| ())
    })
}

fn configure(log: &dyn CommitLog, limits: Limits) {
    log.sessions().unwrap().configure(limits).unwrap();
}
/// Let everything expire which was idle until now.
fn expire(log: &dyn CommitLog) {
    let sessions = log.sessions().unwrap();
    let limits = sessions.limits().unwrap();
    configure(
        log,
        Limits {
            idle_ms: 1,
            ..limits
        },
    );
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    configure(log, limits);
}

fn request(session: SessionKey, sequence: u64, kind: u32) -> Message {
    Message::NumberedGateway {
        request: GatewayRequest {
            client: session.id,
            sequence,
            session: 0,
            kind,
            target: Some(target()),
            key: b"key".to_vec(),
            value: b"value".to_vec(),
            forwarded: false,
        },
        token: session.token,
        acknowledged: 0,
    }
}
fn call(address: &str, message: Message) -> Reply {
    // Sixteen runs take many synced writes, which can be slow on a busy disk.
    Network::default()
        .call(address, message, Duration::from_secs(60))
        .unwrap()
}
#[track_caller]
fn response(address: &str, message: Message) -> GatewayResponse {
    match call(address, message) {
        Reply::Gateway(response) => response,
        reply => panic!("unexpected reply {reply:?}"),
    }
}
#[track_caller]
fn refused(address: &str, message: Message) -> ErrorCode {
    match call(address, message) {
        Reply::Error(error) => error.code,
        Reply::Session(Err(error)) | Reply::SessionClosed(Err(error)) => error.code,
        reply => panic!("unexpected reply {reply:?}"),
    }
}

#[test]
fn a_transaction_which_never_began_becomes_an_abort_and_the_window_moves_on() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start_faulty(root.path());
    configure(
        &*log,
        Limits {
            window: 1,
            ..Limits::default()
        },
    );
    let mut client = client();
    log.next(1, ErrorCode::Unknown, false, |r| {
        matches!(r, Record::Begin(_))
    });
    assert_eq!(
        write(&mut client, &store, b"lost").unwrap_err().code,
        ErrorCode::Unknown
    );
    let lost = client.last_attempt_id();
    assert!(client.is_fenced());
    assert_eq!(client.resolve(store.clone(), lost).unwrap(), Outcome::Abort);
    // The answer is final. A copy of Begin which is still on its way loses.
    let mut late = descriptor(lost.session(), lost.attempt);
    late.id = lost;
    assert!(log.log.apply(&Record::Begin(late.clone())).is_err());
    assert_eq!(client.resolve(store.clone(), lost).unwrap(), Outcome::Abort);
    stop_faulty(log, store);

    let (log, store) = start(root.path(), false);
    let network = Arc::new(Network::default());
    assert_eq!(
        resolve_transaction(network, store.clone(), lost, Duration::from_secs(5)).unwrap(),
        Outcome::Abort
    );
    assert!(log.apply(&Record::Begin(late)).is_err());
    assert_eq!(metadata(&store, 5), 1);
    assert_eq!(get(&store, b"lost"), None);
    stop(log, store);
}

#[test]
fn a_client_continues_in_its_session_after_a_lost_start() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start_faulty(root.path());
    configure(
        &*log,
        Limits {
            window: 1,
            ..Limits::default()
        },
    );
    let mut client = client();
    log.next(1, ErrorCode::Unknown, false, |r| {
        matches!(r, Record::Begin(_))
    });
    write(&mut client, &store, b"lost").unwrap_err();
    let lost = client.last_attempt_id();
    client.resolve(store.clone(), lost).unwrap();
    write(&mut client, &store, b"next").unwrap();
    let next = client.last_attempt_id();
    assert_eq!((next.session(), next.attempt), (lost.session(), 2));
    // Its successor acknowledged the seal, which is gone now.
    assert_eq!(metadata(&store, 5), 0);
    assert_eq!(log.lookup(lost).unwrap_err().code, ErrorCode::OldNumber);
    // A start which did reach the log is aborted there instead.
    log.next(1, ErrorCode::Unknown, true, |r| {
        matches!(r, Record::Begin(_))
    });
    write(&mut client, &store, b"late").unwrap_err();
    let late = client.last_attempt_id();
    assert_eq!(client.resolve(store.clone(), late).unwrap(), Outcome::Abort);
    assert_eq!(metadata(&store, 5), 0);
    write(&mut client, &store, b"after").unwrap();
    for (key, saved) in [(b"lost", false), (b"next", true), (b"late", false)] {
        assert_eq!(get(&store, key).is_some(), saved);
    }
    stop_faulty(log, store);
}

#[test]
fn asking_for_a_missing_transaction_does_not_keep_its_session() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let session = log.sessions().unwrap().open(SessionKind::Client).unwrap();
    configure(
        &*log,
        Limits {
            idle_ms: 3000,
            ..Limits::default()
        },
    );
    let network = Arc::new(Network::default());
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let asked = resolve_transaction(
            network.clone(),
            store.clone(),
            descriptor(session, 1).id,
            Duration::from_secs(5),
        );
        match asked.unwrap_err().code {
            ErrorCode::SessionExpired => break,
            code => assert_eq!(code, ErrorCode::Unknown),
        }
        assert!(Instant::now() < deadline, "polling kept the session alive");
        std::thread::sleep(Duration::from_millis(10));
    }
    stop(log, store);
}

#[test]
fn a_running_transaction_is_not_aborted_by_a_question() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let mut worker = store.database.worker().unwrap();
    let mut client = client();
    client
        .run(store.clone(), &mut worker, |tx| {
            tx.mutate(&target(), Mutation::Put, b"running", b"value")?;
            let id = tx.id();
            let network = Arc::new(Network::default());
            let asked = resolve_issued(network, store.clone(), id, Duration::from_secs(5));
            assert_eq!(asked.unwrap_err().code, ErrorCode::SessionBusy);
            Ok(())
        })
        .unwrap();
    drop(worker);
    assert!(get(&store, b"running").is_some());
    stop(log, store);
}

#[test]
fn a_panic_in_a_body_leaves_no_gap() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    configure(
        &*log,
        Limits {
            window: 1,
            ..Limits::default()
        },
    );
    let session = ClientSession::default();
    let mut first = client().with_session(session.clone());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut worker = store.database.worker().unwrap();
        let _ = first.run(store.clone(), &mut worker, |tx| -> Result<()> {
            tx.mutate(&target(), Mutation::Put, b"panicked", b"value")?;
            panic!("body fails after its first write")
        });
    }));
    assert!(caught.is_err());
    let mut second = client().with_session(session);
    write(&mut second, &store, b"next").unwrap();
    assert_eq!(second.last_attempt_id().attempt, 2);
    assert_eq!(get(&store, b"panicked"), None);
    stop(log, store);
}

#[test]
fn new_work_after_expiry_opens_a_session_and_only_old_questions_report_it() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let mut client = client();
    write(&mut client, &store, b"first").unwrap();
    let old = client.last_attempt_id();
    expire(&*log);
    assert_eq!(metadata(&store, 4), 0);
    // Reading, then writing, on a handle that was idle for too long.
    let mut worker = store.database.worker().unwrap();
    let read = client.run(store.clone(), &mut worker, |tx| tx.get(&target(), b"first"));
    assert_eq!(read.unwrap().as_deref(), Some(b"value".as_slice()));
    let read = client.last_attempt_id();
    assert!(read.incarnation > old.incarnation);
    assert_eq!(read.attempt, 1);
    expire(&*log);
    write(&mut client, &store, b"second").unwrap();
    assert!(client.last_attempt_id().incarnation > read.incarnation);
    for id in [old, read] {
        let network = Arc::new(Network::default());
        assert_eq!(
            resolve_issued(network, store.clone(), id, Duration::from_secs(5))
                .unwrap_err()
                .code,
            ErrorCode::SessionExpired
        );
    }
    drop(worker);
    stop(log, store);
}

#[test]
fn the_gateway_client_replaces_an_expired_session_but_not_an_unanswered_request() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let mut client =
        GatewayClient::connect(server.address().to_owned(), Duration::from_secs(5)).unwrap();
    let first = client.session_id().unwrap();
    assert!(client.insert(target(), b"a", b"1").unwrap());
    expire(&*log);
    // The first request after the pause is new, so it can use a new session.
    assert_eq!(
        client.get(target(), b"a").unwrap().as_deref(),
        Some(b"1".as_slice())
    );
    let second = client.session_id().unwrap();
    assert!(second.id > first.id);
    // Asking for the key to save after a pause gives one which works.
    expire(&*log);
    let third = client.session_id().unwrap();
    assert!(third.id > second.id);
    assert!(client.insert(target(), b"b", b"2").unwrap());
    // An open group continues in the new session.
    client.begin_session().unwrap();
    client.put(target(), b"c", b"3").unwrap();
    expire(&*log);
    client.put(target(), b"d", b"4").unwrap();
    client.end_session(false).unwrap();
    let last = client.session_id().unwrap();

    // The reply for number 1 of this connection might have been lost, and its
    // result is gone. The client must learn that, but only once.
    let mut resumed = resume(&server, last, 9);
    expire(&*log);
    assert_eq!(
        resumed.insert(target(), b"e", b"5").unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert_eq!(resumed.get(target(), b"e").unwrap(), None);
    assert!(resumed.insert(target(), b"e", b"5").unwrap());
    drop((client, resumed, server));
    stop(log, store);
}

fn conflict(record: &Record) -> bool {
    matches!(record, Record::Prepare { .. })
}

#[test]
fn the_server_repeats_a_conflicting_write_under_its_number() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start_faulty(root.path());
    let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    let server = gateway(&store);
    log.next(3, ErrorCode::Conflict, false, conflict);
    let reply = response(server.address(), request(session, 1, core::INSERT));
    assert_eq!((reply.outcome, reply.op_result), (core::COMMITTED, true));
    assert_eq!(log.begins.lock().len(), 4);
    assert_eq!(get(&store, b"key").as_deref(), Some(b"value".as_slice()));
    // Three aborted runs left nothing but the committed one behind.
    let entries = || {
        let mut saved = log.entries().unwrap();
        saved.retain(|e| e.transaction.id.incarnation == session.id);
        saved
    };
    let saved = entries();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].decision, Some(Outcome::Commit));
    assert_eq!(metadata(&store, 3), 1);
    assert_eq!(metadata(&store, 5), 0);
    assert_eq!(
        response(server.address(), request(session, 1, core::INSERT)),
        reply
    );
    assert_eq!(
        log.begins
            .lock()
            .iter()
            .filter(|id| id.incarnation == session.id)
            .count(),
        4
    );

    // Too many conflicts. The server gives up once and for all.
    log.next(16, ErrorCode::Conflict, false, conflict);
    let runs = || {
        log.begins
            .lock()
            .iter()
            .filter(|id| id.incarnation == session.id && id.attempt == 2)
            .count()
    };
    let reply = response(server.address(), request(session, 2, core::PUT));
    assert_eq!(reply.outcome, core::ABORTED);
    assert_eq!(runs(), 16);
    assert!(log.fail.lock().is_empty());
    assert_eq!(entries().len(), 1);
    assert_eq!(metadata(&store, 5), 1);
    assert_eq!(
        response(server.address(), request(session, 2, core::PUT)),
        reply
    );
    assert_eq!(runs(), 16);
    // The next number uses the same lanes.
    let reply = response(server.address(), request(session, 3, core::PUT));
    assert_eq!(reply.outcome, core::COMMITTED);
    drop(server);
    stop_faulty(log, store);
}

#[test]
fn a_new_server_continues_after_the_aborted_run_of_the_previous_one() {
    for recorded in 1..=3 {
        let root = tempfile::tempdir().unwrap();
        let (log, store) = start(root.path(), true);
        let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
        let mut run = descriptor(session, 1);
        // Another lane than the one which gets the retry.
        run.id.worker = 0x8000_0007;
        let records = [
            Record::Begin(run.clone()),
            Record::Decide {
                transaction: run.clone(),
                outcome: Outcome::Abort,
            },
            Record::Complete {
                transaction: run.clone(),
                outcome: Outcome::Abort,
            },
        ];
        for record in &records[..recorded] {
            log.apply(record).unwrap();
        }
        log.checkpoint().unwrap();
        stop(log, store);

        let (log, store) = start(root.path(), false);
        let server = gateway(&store);
        let reply = response(server.address(), request(session, 1, core::INSERT));
        assert_eq!(
            (reply.outcome, reply.op_result),
            (core::COMMITTED, true),
            "{recorded} {reply:?}"
        );
        assert_eq!(metadata(&store, 2), 1);
        // The first run cannot come back.
        assert!(log.apply(&records[0]).is_err());
        drop(server);
        stop(log, store);

        let (log, store) = start(root.path(), false);
        let server = gateway(&store);
        assert_eq!(
            response(server.address(), request(session, 1, core::INSERT)),
            reply
        );
        drop(server);
        stop(log, store);
    }
}

#[test]
fn a_session_from_a_lost_log_tail_does_not_reach_its_successor() {
    let lost = tempfile::tempdir().unwrap();
    let (log, store) = start(lost.path(), true);
    let before = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    stop(log, store);
    // The same position is given out again, as after a crash without syncs.
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let after = sessions.open(SessionKind::Gateway).unwrap();
    assert_eq!(before.id, after.id);
    assert_ne!(before.token, after.token);
    let server = gateway(&store);
    let address = server.address();
    let reply = response(address, request(after, 1, core::INSERT));
    assert_eq!(reply.outcome, core::COMMITTED);

    // Without the check this returns the result of the other client.
    let expired = ErrorCode::SessionExpired;
    assert_eq!(refused(address, request(before, 1, core::INSERT)), expired);
    assert_eq!(refused(address, request(before, 2, core::PUT)), expired);
    for message in [
        Message::OpenSession(Some((before, 1))),
        Message::CloseSession(before),
        Message::OpenNumberedStream {
            id: descriptor(before, 2).id,
            run: 1,
        },
    ] {
        assert_eq!(refused(address, message), expired);
    }
    let foreign = descriptor(before, 1);
    assert_eq!(log.lookup(foreign.id).unwrap_err().code, expired);
    assert_eq!(
        log.apply(&Record::Begin(foreign.clone())).unwrap_err().code,
        expired
    );
    assert_eq!(sessions.touch(before, 1).unwrap_err().code, expired);
    for seal in [false, true] {
        assert_eq!(
            sessions.never_began(foreign.id, seal).unwrap_err().code,
            expired
        );
    }
    // None of this changed the session of the other client.
    assert_eq!(response(address, request(after, 1, core::INSERT)), reply);
    assert_eq!(
        response(address, request(after, 2, core::PUT)).outcome,
        core::COMMITTED
    );
    drop(server);
    stop(log, store);
}

#[test]
fn closing_frees_the_place_and_results_but_not_under_an_open_question() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start_faulty(root.path());
    configure(
        &*log,
        Limits {
            max_sessions: 1,
            ..Limits::default()
        },
    );
    let mut client = client();
    write(&mut client, &store, b"one").unwrap();
    let id = client.last_attempt_id();
    let sessions = log.sessions().unwrap();
    let busy = |result: Result<SessionKey>| result.unwrap_err().code == ErrorCode::SessionBusy;
    assert!(busy(sessions.open(SessionKind::Client)));

    // This one is decided, but its caller does not get an answer.
    log.next(1000, ErrorCode::Unknown, false, |r| {
        matches!(r, Record::Complete { .. })
    });
    write(&mut client, &store, b"two").unwrap_err();
    log.fail.lock().clear();
    let pending = client.last_attempt_id();
    assert_eq!(client.close().unwrap_err().code, ErrorCode::SessionBusy);
    // The log refuses as well, whoever asks.
    assert_eq!(
        sessions.close(pending.session()).unwrap_err().code,
        ErrorCode::SessionBusy
    );
    assert_eq!(
        client.resolve(store.clone(), pending).unwrap(),
        Outcome::Commit
    );
    client.close().unwrap();
    client.close().unwrap();
    for kind in 2..=5 {
        assert_eq!(metadata(&store, kind), 0);
    }
    assert_eq!(log.lookup(id).unwrap_err().code, ErrorCode::SessionExpired);

    // A body which only started keeps its session, too.
    let next = sessions.open(SessionKind::Client).unwrap();
    let permit = log.admit().unwrap();
    let running = sessions
        .reserve(
            descriptor(next, 1).id,
            0,
            SessionKind::Client,
            permit.authority().unwrap(),
        )
        .unwrap();
    assert_eq!(
        sessions.close(next).unwrap_err().code,
        ErrorCode::SessionBusy
    );
    drop((running, permit));
    sessions.close(next).unwrap();
    // The handle can be used again after it closed its session.
    write(&mut client, &store, b"three").unwrap();
    let last = client.last_attempt_id();
    assert!(last.incarnation > next.id);
    client.close().unwrap();
    stop_faulty(log, store);
    let (log, store) = start(root.path(), false);
    assert_eq!(metadata(&store, 4), 0);
    assert_eq!(
        log.lookup(last).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    stop(log, store);
}

#[test]
fn the_gateway_client_closes_its_session_after_the_last_answer() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let mut client =
        GatewayClient::connect(server.address().to_owned(), Duration::from_secs(5)).unwrap();
    // Nothing to close yet.
    client.close().unwrap();
    client.put(target(), b"a", b"1").unwrap();
    let session = client.session_id().unwrap();
    assert_eq!(metadata(&store, 4), 1);
    // Until the pending request is repeated, its result has to stay.
    let mut resumed = resume(&server, session, 1);
    assert_eq!(resumed.close().unwrap_err().code, ErrorCode::Unknown);
    resumed.put(target(), b"a", b"1").unwrap();
    client.close().unwrap();
    for kind in 2..=5 {
        assert_eq!(metadata(&store, kind), 0);
    }
    // The other connection had its answer, so it can close and go on as well.
    resumed.close().unwrap();
    resumed.put(target(), b"b", b"2").unwrap();
    client.put(target(), b"c", b"3").unwrap();
    assert_eq!(metadata(&store, 4), 2);
    drop((client, resumed, server));
    stop(log, store);
}

#[test]
fn saved_bytes_hold_back_new_requests_but_never_a_retry() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    // Each result below takes about 6000 bytes: its entry and its receipt.
    let limits = Limits {
        result_bytes: 8192,
        ..Limits::default()
    };
    configure(&*log, limits);
    let server = gateway(&store);
    let address = server.address();
    let large = |sequence, acknowledged| {
        let Message::NumberedGateway {
            mut request, token, ..
        } = request(session, sequence, core::PUT)
        else {
            unreachable!()
        };
        request.value = vec![7; 3000];
        Message::NumberedGateway {
            request,
            token,
            acknowledged,
        }
    };
    let first = response(address, large(1, 0));
    let second = response(address, large(2, 0));
    assert_eq!(second.outcome, core::COMMITTED);
    assert_eq!(refused(address, large(3, 0)), ErrorCode::SessionBusy);
    assert_eq!(response(address, large(1, 0)), first);
    assert_eq!(response(address, large(2, 0)), second);
    log.checkpoint().unwrap();
    drop(server);
    stop(log, store);

    // The count is rebuilt from the saved results.
    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    let address = server.address();
    assert_eq!(refused(address, large(3, 0)), ErrorCode::SessionBusy);
    // The result which this request acknowledges is on its way out.
    assert_eq!(response(address, large(3, 1)).outcome, core::COMMITTED);
    assert_eq!(refused(address, large(4, 1)), ErrorCode::SessionBusy);
    assert_eq!(response(address, large(4, 3)).outcome, core::COMMITTED);
    assert_eq!(metadata(&store, 3), 1);
    drop(server);
    stop(log, store);
}

#[test]
fn an_abort_which_nobody_completed_does_not_hold_its_session() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let session = sessions.open(SessionKind::Client).unwrap();
    let tx = descriptor(session, 1);
    log.apply(&Record::Begin(tx.clone())).unwrap();
    log.apply(&Record::Decide {
        transaction: tx.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    configure(
        &*log,
        Limits {
            idle_ms: 1,
            ..Limits::default()
        },
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while metadata(&store, 4) != 0 {
        assert!(Instant::now() < deadline, "the session never expired");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        log.lookup(tx.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    stop(log, store);
}
