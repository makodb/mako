use super::*;
use sto_core::protocol::{
    read_lease::Id as ViewId, reader_exclusion::Admission as ReadAdmission,
    write_reservations::Scope,
};

struct Actor<'a> {
    node: &'a Node,
    stream: Stream,
    lease: u64,
    sequence: u64,
    scope: Scope,
}
impl<'a> Actor<'a> {
    fn open(node: &'a Node, worker: u32, prefix: &[u8]) -> Result<Self> {
        let stream = Stream { node: 0, worker };
        let lease = node.open_actor(stream, 71);
        let mut actor = Self {
            node,
            stream,
            lease,
            sequence: 0,
            scope: Scope::new(1, prefix.to_vec()).unwrap(),
        };
        actor.op(Action::CaptureScopedReadView {
            owner: node.store.owner,
            scope: actor.scope.clone(),
        })?;
        Ok(actor)
    }
    fn op(&mut self, action: Action) -> Result<Value> {
        self.sequence += 1;
        self.node.op(self.stream, self.lease, self.sequence, action)
    }
    fn reserve(&mut self) -> Id {
        let Value::WriterClaim(Acquisition::Granted(id)) = self
            .op(Action::AcquireWriter {
                owner: self.node.store.owner,
                claim: Claim {
                    scope: self.scope.clone(),
                    mode: Mode::Reserved,
                },
            })
            .unwrap()
        else {
            panic!("Reserved writer")
        };
        id
    }
    fn exclude(&mut self, source: Option<ViewId>) -> Result<ReadAdmission> {
        match self.op(Action::ExcludeReaders {
            owner: self.node.store.owner,
            scope: self.scope.clone(),
            source,
        })? {
            Value::ReaderExclusion(admission) => Ok(admission),
            _ => panic!("reader exclusion reply"),
        }
    }
    fn export(&mut self) -> ViewId {
        let Value::OwnedReadView(id) = self
            .op(Action::ExportReadView {
                owner: self.node.store.owner,
            })
            .unwrap()
        else {
            panic!("export")
        };
        id
    }
    fn id(&self) -> TransactionId {
        TransactionId {
            coordinator: 0,
            worker: self.stream.worker,
            incarnation: 71,
            attempt: 1,
        }
    }
    fn tx(&self, action: TransactionAction) -> Result<TransactionValue> {
        let Reply::Transaction(reply) = self.node.call(Message::Transaction(TransactionRequest {
            id: self.id(),
            lease: self.lease,
            term: 0,
            action,
        })) else {
            panic!("transaction reply")
        };
        assert_eq!(reply.id, self.id());
        reply.result
    }
    fn abort(&mut self) {
        self.op(Action::Abort).unwrap();
    }
}
fn close(node: &Node, id: ViewId) {
    let Reply::ReadView(reply) = node.call(Message::ReadView(ReadViewRequest {
        id,
        action: ReadViewAction::Close,
    })) else {
        panic!("close reply")
    };
    assert_eq!(reply.result.unwrap(), ReadViewValue::Done);
}

#[test]
fn real_pending_exclusion_blocks_new_readers_and_retry_grants_after_old_reader_finishes() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut old = Actor::open(&node, 1, b"db/").unwrap();
    let mut writer = Actor::open(&node, 2, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Pending);
    assert_eq!(
        writer.tx(TransactionAction::Lock).unwrap_err().code,
        ErrorCode::Busy
    );
    assert_eq!(
        Actor::open(&node, 3, b"db/").err().unwrap().code,
        ErrorCode::Busy
    );
    assert!(matches!(
        old.op(Action::Get {
            access: access(),
            key: b"db/a".to_vec()
        })
        .unwrap(),
        Value::Point { value: Some(_), .. }
    ));
    let mut other = Actor::open(&node, 4, b"other/").unwrap();
    old.abort();
    assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
    let before = node
        .store
        .writer_claims
        .registry
        .lock()
        .readers
        .gate_count();
    writer.reserve(); // exact writer reacquisition must retain the gate
    assert_eq!(before, 1);
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        1
    );
    assert_eq!(
        Actor::open(&node, 5, b"db/").err().unwrap().code,
        ErrorCode::Busy
    );
    writer.abort();
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        0
    );
    Actor::open(&node, 6, b"db/").unwrap().abort();
    other.abort();
}

#[test]
fn completed_source_is_exempt_and_exact_gate_retry_survives_its_closed_lease() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut source = Actor::open(&node, 1, b"db/").unwrap();
    let view = source.export();
    source.abort();
    let borrowed = node.store.read_views.get(view).unwrap();
    let mut writer = Actor::open(&node, 2, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Granted);
    close(&node, view);
    assert!(node.store.read_views.get(view).is_err());
    assert_eq!(node.store.writer_claims.reader_count(), 2);
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Granted);
    assert_eq!(
        Actor::open(&node, 3, b"db/").err().unwrap().code,
        ErrorCode::Busy
    );
    drop(borrowed);
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Granted);
    writer.abort();
    Actor::open(&node, 4, b"db/").unwrap().abort();
}

#[test]
fn pending_gate_remembers_closed_source_until_every_foreign_reader_finishes() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut source = Actor::open(&node, 1, b"db/").unwrap();
    let view = source.export();
    source.abort();
    let mut foreign = Actor::open(&node, 2, b"db/").unwrap();
    let mut writer = Actor::open(&node, 3, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Pending);
    close(&node, view);
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Pending);
    foreign.abort();
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Granted);
    writer.abort();
}

#[test]
fn changed_exemption_aborts_the_original_gate_without_exempting_another_reader() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut source = Actor::open(&node, 1, b"db/").unwrap();
    let view = source.export();
    source.abort();
    let mut writer = Actor::open(&node, 2, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(Some(view)).unwrap(), ReadAdmission::Granted);
    assert_eq!(writer.exclude(None).unwrap_err().code, ErrorCode::Invalid);
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        0
    );
    Actor::open(&node, 3, b"db/").unwrap().abort();
    close(&node, view);
}

#[test]
fn source_must_be_completed_and_have_the_same_scope_before_first_exclusion() {
    for completed in [false, true] {
        let disk = Disk::new();
        let node = Node::open(&disk.0, 0, true);
        let mut source = Actor::open(&node, 1, if completed { b"other/" } else { b"db/" }).unwrap();
        let view = source.export();
        if completed {
            source.abort();
        }
        let mut writer = Actor::open(&node, 2, b"db/").unwrap();
        writer.reserve();
        assert!(writer.exclude(Some(view)).is_err());
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        assert_eq!(
            node.store
                .writer_claims
                .registry
                .lock()
                .readers
                .gate_count(),
            0
        );
        if !completed {
            source.abort();
        }
        close(&node, view);
    }
}

#[test]
fn granted_rpc_exclusion_is_prepared_with_redo_and_released_only_after_physical_completion() {
    for outcome in [Outcome::Commit, Outcome::Abort] {
        let disk = Disk::new();
        let node = Node::open(&disk.0, 0, true);
        let mut writer = Actor::open(&node, 1, b"db/").unwrap();
        writer.reserve();
        assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
        writer
            .op(Action::Stage {
                writes: vec![Write {
                    access: access(),
                    mutation: Mutation::Put,
                    key: b"db/a".to_vec(),
                    value: b"changed".to_vec(),
                }],
            })
            .unwrap();
        let TransactionValue::Locked { timestamp, durable } =
            writer.tx(TransactionAction::Lock).unwrap()
        else {
            panic!("lock")
        };
        let transaction = Transaction {
            version: journal::VERSION,
            id: writer.id(),
            commit_time: sto_core::clock::distributed::CommitTime::new(
                timestamp,
                sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
            ),
            durable,
            members: vec![Member {
                owner: 0,
                endpoints: vec![node.endpoint.clone()],
                lease: writer.lease,
            }],
        };
        node.store
            .journal
            .apply(&Record::Begin(transaction.clone()))
            .unwrap();
        assert_eq!(
            writer
                .tx(TransactionAction::Prepare(transaction.clone()))
                .unwrap(),
            TransactionValue::Prepared
        );
        let saved = node.store.journal.lookup(writer.id()).unwrap().unwrap();
        let participant = saved.participant.unwrap();
        assert!(participant.reader_exclusion);
        assert_eq!(participant.writer, Some(claim(Mode::Reserved)));
        assert_eq!(participant.rows.unwrap().len(), 1);
        node.store
            .journal
            .apply(&Record::Decide {
                transaction: transaction.clone(),
                outcome,
            })
            .unwrap();
        node.store
            .journal
            .apply(&Record::Complete {
                transaction: transaction.clone(),
                outcome,
            })
            .unwrap();
        assert_eq!(
            Actor::open(&node, 2, b"db/").err().unwrap().code,
            ErrorCode::Busy
        );
        assert_eq!(
            writer
                .tx(TransactionAction::Decide {
                    transaction,
                    outcome
                })
                .unwrap(),
            TransactionValue::Completed(outcome)
        );
        assert_eq!(
            node.store
                .writer_claims
                .registry
                .lock()
                .readers
                .gate_count(),
            0
        );
        let mut next = Actor::open(&node, 3, b"db/").unwrap();
        let Value::Point { value, .. } = next
            .op(Action::Get {
                access: access(),
                key: b"db/a".to_vec(),
            })
            .unwrap()
        else {
            panic!("point")
        };
        assert_eq!(
            value.unwrap(),
            if outcome == Outcome::Commit {
                b"changed".to_vec()
            } else {
                b"base".to_vec()
            }
        );
        next.abort();
    }
}

#[test]
fn lost_exclusion_reply_poisoned_attempt_keeps_partial_gates_until_original_cleanup() {
    use std::sync::atomic::AtomicUsize;
    for pending in [false, true] {
        for unavailable in [false, true] {
            let disks = [Disk::new(), Disk::new()];
            let nodes = [
                Node::open(&disks[0].0, 0, true),
                Node::open(&disks[1].0, 1, true),
            ];
            let mut old = pending.then(|| Actor::open(&nodes[1], 9, b"db/").unwrap());
            let blocked = Arc::new(AtomicBool::new(unavailable));
            let cleanup_blocked = blocked.clone();
            let requests = Arc::new(AtomicUsize::new(0));
            let request_count = requests.clone();
            let service = nodes[1].service.clone();
            let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
                let abort = matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort))
                    || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }));
                if abort && cleanup_blocked.load(Ordering::Acquire) {
                    respond(Reply::Error(Error::new(ErrorCode::Transport, "exclusion cleanup unavailable")));
                    return;
                }
                let lose = matches!(&message, Message::Participant(r) if matches!(r.action, Action::ExcludeReaders { .. }));
                if lose { request_count.fetch_add(1, Ordering::AcqRel); }
                service.dispatch(message, Box::new(move |reply| {
                    respond(if lose { Reply::Error(Error::new(ErrorCode::Transport, "lost reader exclusion reply")) } else { reply });
                }));
            }).unwrap();
            let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
            let mut worker = nodes[0].store.database.worker().unwrap();
            let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
            tx.capture_scoped_read_view(claim(Mode::Reserved).scope)
                .unwrap();
            assert_eq!(
                tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
                Admission::Admitted
            );
            let target = Target {
                owner: 1,
                log_id: 1,
                access: access(),
            };
            tx.mutate(&target, Mutation::Put, b"db/new", b"private")
                .unwrap();
            let id = tx.id();
            assert_eq!(tx.exclude_readers().unwrap_err().code, ErrorCode::Transport);
            assert_eq!(tx.id(), id);
            assert_eq!(tx.exclude_readers().unwrap_err().code, ErrorCode::Transport);
            assert_eq!(
                tx.get(&target, b"db/new").unwrap_err().code,
                ErrorCode::Transport
            );
            assert_eq!(requests.load(Ordering::Acquire), 1);
            for node in &nodes {
                let state = node.store.writer_claims.registry.lock();
                assert_eq!(state.writers.len(), 1);
                assert_eq!(state.readers.gate_count(), 1);
            }
            if let Some(old) = &mut old {
                assert!(matches!(
                    old.op(Action::Get {
                        access: access(),
                        key: b"db/a".to_vec()
                    })
                    .unwrap(),
                    Value::Point { value: Some(_), .. }
                ));
            }
            let cleanup = tx.abort();
            if unavailable {
                assert_eq!(cleanup.unwrap_err().code, ErrorCode::Unknown);
                assert!(client.is_fenced());
                assert_eq!(
                    nodes[0]
                        .store
                        .writer_claims
                        .registry
                        .lock()
                        .readers
                        .gate_count(),
                    0
                );
                assert_eq!(
                    nodes[1]
                        .store
                        .writer_claims
                        .registry
                        .lock()
                        .readers
                        .gate_count(),
                    1
                );
                assert_eq!(
                    Actor::open(&nodes[1], 31, b"db/").err().unwrap().code,
                    ErrorCode::Busy
                );
                assert_eq!(
                    nodes[0].store.journal.lookup(id).unwrap().unwrap().decision,
                    Some(Outcome::Abort)
                );
                blocked.store(false, Ordering::Release);
                for _ in 0..2 {
                    assert_eq!(
                        crate::client::resolve_transaction(
                            nodes[0].network.clone(),
                            nodes[0].store.clone(),
                            id,
                            Duration::from_secs(5)
                        )
                        .unwrap(),
                        Outcome::Abort
                    );
                }
                assert!(client.is_fenced());
            } else {
                cleanup.unwrap();
                assert!(!client.is_fenced());
            }
            for node in &nodes {
                let state = node.store.writer_claims.registry.lock();
                assert!(state.writers.is_empty());
                assert_eq!(state.readers.gate_count(), 0);
            }
            if let Some(old) = &mut old {
                old.abort();
            }
            let mut next = Actor::open(&nodes[1], 32, b"db/").unwrap();
            assert!(matches!(
                next.op(Action::Get {
                    access: access(),
                    key: b"db/new".to_vec()
                })
                .unwrap(),
                Value::Point { value: None, .. }
            ));
            next.reserve();
            assert_eq!(next.exclude(None).unwrap(), ReadAdmission::Granted);
            next.abort();
            proxy.shutdown();
        }
    }
}

#[test]
fn lost_prepare_reply_keeps_durable_exclusion_until_original_abort_resolution() {
    lost_prepare_claim_with_exclusion(false, true);
}

#[test]
fn a_late_exclusion_reply_cannot_restore_expired_gates_or_release_their_successors() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let (hold, held) = mpsc::sync_channel(1);
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let pause = matches!(&message, Message::Participant(r) if matches!(r.action, Action::ExcludeReaders { .. }));
        let hold = hold.clone();
        service.dispatch(message, Box::new(move |reply| {
            if pause { hold.try_send((reply, respond)).unwrap_or_else(|_| panic!("final check hold occupied")); }
            else { respond(reply); }
        }));
    }).unwrap();
    let network = nodes[0].network.clone();
    let store = nodes[0].store.clone();
    let endpoint = proxy.address().to_owned();
    let (finished, result) = mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        let mut client = Client::new(
            network,
            BTreeMap::from([(1, endpoint)]),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(60),
        )
        .unwrap();
        let mut worker = store.database.worker().unwrap();
        let mut tx = client.begin(store, &mut worker).unwrap();
        tx.capture_scoped_read_view(claim(Mode::Reserved).scope)
            .unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        let admission = tx.exclude_readers();
        if admission.is_err() {
            assert_eq!(
                tx.get(
                    &Target {
                        owner: 0,
                        log_id: 1,
                        access: access()
                    },
                    b"db/a"
                )
                .unwrap_err()
                .code,
                ErrorCode::Transport,
                "late exclusion must poison the original attempt"
            );
        }
        finished.send((admission, tx.abort())).unwrap();
    });
    let (reply, respond) = held.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(&reply, Reply::Participant(r) if matches!(r.result, Ok(Value::ReaderExclusion(ReadAdmission::Granted))))
    );
    // Hold an already successful final response while both affine owners reach
    // their real idle expiry. Returning this old reply cannot revive the claim.
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while nodes
        .iter()
        .any(|n| !n.store.writer_claims.registry.lock().writers.is_empty())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "participants did not expire"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut client = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut other = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    other
        .capture_scoped_read_view(claim(Mode::Reserved).scope)
        .unwrap();
    assert_eq!(
        other.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(other.exclude_readers().unwrap(), ReadAdmission::Granted);
    respond(reply);
    let (admission, cleanup) = result.recv_timeout(Duration::from_secs(10)).unwrap();
    thread.join().unwrap();
    assert_eq!(admission.unwrap_err().code, ErrorCode::Transport);
    cleanup.unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
        assert_eq!(
            node.store
                .writer_claims
                .registry
                .lock()
                .readers
                .gate_count(),
            1
        );
    }
    other.abort().unwrap();
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        assert_eq!(
            node.store
                .writer_claims
                .registry
                .lock()
                .readers
                .gate_count(),
            0
        );
    }
    proxy.shutdown();
}

#[path = "connection_exclusion_tests.rs"]
mod connection_exclusion;
