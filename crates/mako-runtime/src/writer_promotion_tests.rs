use super::*;

fn target(owner: u32) -> Target {
    Target {
        owner,
        log_id: 1,
        access: access(),
    }
}

fn shared_actor(node: &Node, worker: u32) -> (Stream, u64) {
    let stream = Stream {
        node: node.store.owner,
        worker,
    };
    let lease = node.open_actor(stream, 71);
    node.op(
        stream,
        lease,
        1,
        Action::CaptureReadView {
            owner: node.store.owner,
        },
    )
    .unwrap();
    assert!(matches!(
        node.op(
            stream,
            lease,
            2,
            Action::AcquireWriter {
                owner: node.store.owner,
                claim: claim(Mode::Shared),
            }
        )
        .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    (stream, lease)
}

fn partial_promotion(retry: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    // A foreign coordinator has Shared ownership only on the second owner.
    let (blocker, lease) = shared_actor(&nodes[1], 7);
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    for owner in 0..2 {
        tx.mutate(&target(owner), Mutation::Put, b"db/a", b"private")
            .unwrap();
    }
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(tx.id(), id);
    for owner in 0..2 {
        assert_eq!(
            tx.get(&target(owner), b"db/a").unwrap(),
            Some(b"private".to_vec())
        );
    }
    // Partial reversal must restore Shared, not cancel or leave Reserved.
    assert_eq!(nodes[0].store.writer_claims.registry.lock().writers.len(), 1);
    let (probe, probe_lease) = shared_actor(&nodes[0], 6);
    nodes[0].op(probe, probe_lease, 3, Action::Abort).unwrap();
    nodes[1].op(blocker, lease, 3, Action::Abort).unwrap();
    if retry {
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        assert_eq!(tx.id(), id);
    }
    tx.commit().unwrap();
    for node in &nodes {
        let p = node
            .store
            .journal
            .lookup(id)
            .unwrap()
            .unwrap()
            .participant
            .unwrap();
        assert_eq!(
            p.writer,
            Some(claim(if retry { Mode::Reserved } else { Mode::Shared }))
        );
        assert_eq!(p.rows.unwrap().len(), 1);
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    let mut check = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    for owner in 0..2 {
        assert_eq!(
            check.get(&target(owner), b"db/a").unwrap(),
            Some(b"private".to_vec())
        );
    }
    check.abort().unwrap();
}

#[test]
fn partial_refusal_preserves_private_rows_and_can_commit_shared() {
    partial_promotion(false);
}

#[test]
fn partial_refusal_can_retry_reserved_without_replacing_the_attempt() {
    partial_promotion(true);
}

#[derive(Clone, Copy)]
enum Lost {
    Promote,
    Revert,
    Confirm,
}

fn lost_reply(lost: Lost, remote: usize, unavailable_abort: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let blocker = matches!(lost, Lost::Revert).then(|| shared_actor(&nodes[1], 7));
    let service = nodes[remote].service.clone();
    let once = Arc::new(AtomicBool::new(true));
    let fault = once.clone();
    let unavailable = Arc::new(AtomicBool::new(unavailable_abort));
    let blocked = unavailable.clone();
    let mut proxy = RpcServer::start(
        &nodes[remote].network,
        "127.0.0.1:0",
        move |message, respond| {
            if blocked.load(Ordering::Acquire) && (
                matches!(&message, Message::Participant(r) if r.action == Action::Abort)
                || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
            ) {
                respond(Reply::Error(Error::new(ErrorCode::Transport, "promotion cleanup unavailable")));
                return;
            }
            let lose = matches!(&message, Message::Participant(r) if matches!(
                (&r.action, lost),
                (Action::PromoteWriter { .. }, Lost::Promote)
                | (Action::RevertWriterPromotion { .. }, Lost::Revert)
                | (Action::ConfirmWriterPromotion { .. }, Lost::Confirm)
            )) && fault.swap(false, Ordering::AcqRel);
            service.dispatch(
                message,
                Box::new(move |reply| {
                    if lose {
                        assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                        respond(Reply::Error(Error::new(
                            ErrorCode::Transport,
                            "lost promotion phase reply",
                        )));
                    } else {
                        respond(reply);
                    }
                }),
            );
        },
    )
    .unwrap();
    let local = &nodes[1 - remote];
    let mut client = local.client(
        0,
        BTreeMap::from([(remote as u32, proxy.address().to_owned())]),
    );
    let mut worker = local.store.database.worker().unwrap();
    let mut tx = client.begin(local.store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    for owner in 0..2 {
        tx.mutate(&target(owner), Mutation::Put, b"db/a", b"discard")
            .unwrap();
    }
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved))
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert!(!once.load(Ordering::Acquire));
    assert_eq!(tx.id(), id);
    assert_eq!(
        tx.get(&target(0), b"db/a").unwrap_err().code,
        ErrorCode::Transport
    );
    // A replaced claim ID remains owned even if its reply never reached us.
    assert_eq!(nodes[0].store.writer_claims.registry.lock().writers.len(), 1);
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1 + usize::from(blocker.is_some())
    );
    if unavailable_abort {
        assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
        assert!(client.is_fenced());
        assert_eq!(nodes[remote].store.writer_claims.registry.lock().writers.len(), 1);
        unavailable.store(false, Ordering::Release);
        for _ in 0..2 {
            assert_eq!(
                crate::client::resolve_transaction(
                    local.network.clone(),
                    local.store.clone(),
                    id,
                    Duration::from_secs(5)
                )
                .unwrap(),
                Outcome::Abort
            );
        }
    } else {
        tx.abort().unwrap();
    }
    if let Some((stream, lease)) = blocker {
        nodes[1].op(stream, lease, 3, Action::Abort).unwrap();
    }
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    let mut next_client = local.client(
        1,
        BTreeMap::from([(remote as u32, nodes[remote].endpoint.clone())]),
    );
    let mut next = next_client.begin(local.store.clone(), &mut worker).unwrap();
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        assert_eq!(
            next.get(&target(owner), b"db/a").unwrap(),
            Some(b"base".to_vec())
        );
    }
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn lost_promotion_reply_keeps_the_replacement_claim_until_abort() {
    lost_reply(Lost::Promote, 1, false);
}
#[test]
fn lost_reversal_reply_poisoned_attempt_still_aborts_its_original_rows() {
    lost_reply(Lost::Revert, 0, false);
}
#[test]
fn lost_first_confirmation_reply_never_exposes_partial_reservation() {
    lost_reply(Lost::Confirm, 0, false);
}
#[test]
fn lost_last_confirmation_reply_never_exposes_unacknowledged_reservation() {
    lost_reply(Lost::Confirm, 1, false);
}

#[test]
fn lost_promotion_and_unavailable_abort_resolve_only_the_original_attempt() {
    lost_reply(Lost::Promote, 1, true);
}

fn promoted_actor(node: &Node) -> (Stream, u64, Id) {
    let (stream, lease) = shared_actor(node, 7);
    node.op(
        stream,
        lease,
        3,
        Action::Stage {
            writes: vec![Write {
                access: access(),
                mutation: Mutation::Put,
                key: b"db/a".to_vec(),
                value: b"private".to_vec(),
            }],
        },
    )
    .unwrap();
    let Value::WriterClaim(Acquisition::Granted(id)) = node
        .op(
            stream,
            lease,
            4,
            Action::PromoteWriter {
                owner: 0,
                claim: claim(Mode::Reserved),
            },
        )
        .unwrap()
    else {
        panic!("promotion");
    };
    (stream, lease, id)
}

#[test]
fn pending_promotion_rejects_new_mutation_and_aborts_original_rows() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let (stream, lease, _) = promoted_actor(&node);
    assert_eq!(
        node.op(
            stream,
            lease,
            5,
            Action::Stage {
                writes: vec![Write {
                    access: access(),
                    mutation: Mutation::Put,
                    key: b"db/b".to_vec(),
                    value: b"new".to_vec(),
                }]
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    assert_eq!(tx.get(&target(0), b"db/a").unwrap(), Some(b"base".to_vec()));
    assert_eq!(tx.get(&target(0), b"db/b").unwrap(), None);
    tx.abort().unwrap();
}

#[test]
fn pending_promotion_cannot_lock_and_exact_reversal_keeps_original_private_rows() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let (stream, lease, id) = promoted_actor(&node);
    let Reply::Transaction(reply) = node.call(Message::Transaction(TransactionRequest {
        id: TransactionId {
            coordinator: 0,
            worker: 7,
            incarnation: 71,
            attempt: 1,
        },
        lease,
        term: 0,
        action: TransactionAction::Lock,
    })) else {
        panic!("lock reply");
    };
    assert_eq!(reply.result.unwrap_err().code, ErrorCode::Invalid);
    for sequence in [5, 5] {
        assert_eq!(
            node.op(
                stream,
                lease,
                sequence,
                Action::PromoteWriter {
                    owner: 0,
                    claim: claim(Mode::Reserved)
                }
            )
            .unwrap(),
            Value::WriterClaim(Acquisition::Granted(id))
        );
    }
    // Same sequence retransmission and a new-sequence duplicate are idempotent.
    for sequence in [6, 6, 7] {
        assert_eq!(
            node.op(
                stream,
                lease,
                sequence,
                Action::RevertWriterPromotion { id }
            )
            .unwrap(),
            Value::Done
        );
    }
    assert!(
        matches!(node.op(stream, lease, 8, Action::Get { access: access(), key: b"db/a".to_vec() }).unwrap(), Value::Point { value: Some(value), .. } if value == b"private")
    );
    let Value::WriterClaim(Acquisition::Granted(next)) = node
        .op(
            stream,
            lease,
            9,
            Action::PromoteWriter {
                owner: 0,
                claim: claim(Mode::Reserved),
            },
        )
        .unwrap()
    else {
        panic!("retry promotion");
    };
    assert_ne!(next, id);
    for sequence in [10, 10, 11] {
        assert_eq!(
            node.op(
                stream,
                lease,
                sequence,
                Action::ConfirmWriterPromotion { id: next }
            )
            .unwrap(),
            Value::Done
        );
    }
    // A delayed reversal of an earlier generation cannot undo this reservation.
    assert_eq!(
        node.op(stream, lease, 12, Action::RevertWriterPromotion { id })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
}

#[test]
fn late_final_confirmation_cannot_revive_expired_promoted_writers() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let (hold, held) = mpsc::sync_channel(1);
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let pause = matches!(&message, Message::Participant(r) if matches!(r.action, Action::ConfirmWriterPromotion { .. }));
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
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
            Admission::Admitted
        );
        for owner in 0..2 {
            tx.mutate(&target(owner), Mutation::Put, b"db/a", b"abandoned")
                .unwrap();
        }
        let admission = tx.admit_scoped_write(claim(Mode::Reserved));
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
                "late admission must poison the original attempt"
            );
        }
        finished.send((admission, tx.abort())).unwrap();
    });
    let (reply, respond) = held.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(matches!(&reply, Reply::Participant(r) if matches!(r.result, Ok(Value::Done))));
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
    other.capture_read_view().unwrap();
    assert_eq!(
        other.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    respond(reply);
    let (admission, cleanup) = result.recv_timeout(Duration::from_secs(10)).unwrap();
    thread.join().unwrap();
    assert_eq!(admission.unwrap_err().code, ErrorCode::Transport);
    cleanup.unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
    }
    other.abort().unwrap();
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    proxy.shutdown();
}

#[test]
fn promoted_writer_unknown_prepare_retains_its_claim_until_exact_resolution() {
    lost_prepare_claim(true);
}
#[test]
fn promoted_writer_unknown_commit_never_replays_original_rows() {
    unknown_reserved_claim(true);
}
