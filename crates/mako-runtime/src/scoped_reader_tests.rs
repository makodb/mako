use super::*;
use sto_core::protocol::reader_exclusion::Exclusion;

fn actor(node: &Node, worker: u32, prefix: &[u8]) -> (Stream, u64, Origin) {
    let stream = Stream {
        node: node.store.owner,
        worker,
    };
    let lease = node.open_actor(stream, 71);
    node.op(
        stream,
        lease,
        1,
        Action::CaptureScopedReadView {
            owner: node.store.owner,
            scope: sto_core::protocol::write_reservations::Scope::new(1, prefix.to_vec()).unwrap(),
        },
    )
    .unwrap();
    (
        stream,
        lease,
        Origin {
            transaction: TransactionId {
                coordinator: stream.node,
                worker,
                incarnation: 71,
                attempt: 1,
            },
            participant_lease: lease,
            term: 0,
        },
    )
}

#[test]
fn pending_gate_blocks_new_capture_but_keeps_old_and_other_namespace_readers() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let (old, old_lease, _) = actor(&node, 6, b"db/");
    let (writer, writer_lease, origin) = actor(&node, 7, b"db/");
    let c = claim(Mode::Reserved);
    assert!(matches!(
        node.op(
            writer,
            writer_lease,
            2,
            Action::AcquireWriter {
                owner: 0,
                claim: c.clone()
            }
        )
        .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    // Inject the already specified gate under the common mutex. Production
    // exclusion RPC/durable binding is a later checkpoint; capture is real.
    let Exclusion::Pending(gate) = node
        .store
        .writer_claims
        .registry
        .lock()
        .readers
        .request(origin, c.scope, None, true, true)
        .unwrap()
    else {
        panic!("pending gate")
    };
    let probe = Stream { node: 0, worker: 5 };
    let probe_lease = node.open_actor(probe, 72);
    assert_eq!(
        node.op(
            probe,
            probe_lease,
            1,
            Action::CaptureScopedReadView {
                owner: 0,
                scope: claim(Mode::Shared).scope,
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Busy
    );
    assert_eq!(node.store.writer_claims.reader_count(), 2);
    assert!(matches!(
        node.op(
            old,
            old_lease,
            2,
            Action::Get {
                access: access(),
                key: b"db/a".to_vec()
            }
        )
        .unwrap(),
        Value::Point { value: Some(_), .. }
    ));
    let (other, other_lease, _) = actor(&node, 4, b"other/");
    node.op(old, old_lease, 3, Action::Abort).unwrap();
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .readers
            .advance(gate, origin, true, true)
            .unwrap(),
        Exclusion::Granted(gate)
    );
    node.op(writer, writer_lease, 3, Action::Abort).unwrap();
    node.store
        .writer_claims
        .registry
        .lock()
        .readers
        .finish(gate, origin, true)
        .unwrap();
    let (next, next_lease, _) = actor(&node, 3, b"db/");
    node.op(other, other_lease, 2, Action::Abort).unwrap();
    node.op(next, next_lease, 2, Action::Abort).unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), 0);
}

#[test]
fn reader_capacity_refusal_cleans_partial_capture_and_preserves_the_older_reader() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    nodes[1].store.writer_claims.registry.lock().readers = reader_exclusion::Registry::new(
        1,
        crate::receiver::fresh_lease().unwrap(),
        1,
        reader_exclusion::MAX_GATES,
    )
    .unwrap();
    let (old, lease, _) = actor(&nodes[1], 7, b"other/");
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    let id = tx.id();
    assert_eq!(
        tx.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    assert_eq!(tx.id(), id);
    tx.abort().unwrap();
    assert_eq!(nodes[0].store.writer_claims.reader_count(), 0);
    assert_eq!(nodes[1].store.writer_claims.reader_count(), 1);
    nodes[1].op(old, lease, 2, Action::Abort).unwrap();
    assert_eq!(nodes[1].store.writer_claims.reader_count(), 0);
}

fn lost_capture(remote: usize, unavailable_abort: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let service = nodes[remote].service.clone();
    let once = Arc::new(AtomicBool::new(true));
    let fault = once.clone();
    let unavailable = Arc::new(AtomicBool::new(unavailable_abort));
    let blocked = unavailable.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "scoped capture cleanup unavailable")));
            return;
        }
        let lose = matches!(&message, Message::Participant(r) if matches!(r.action, Action::CaptureScopedReadView { .. }))
            && fault.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost scoped capture reply")));
            } else { respond(reply); }
        }));
    }).unwrap();
    let local = &nodes[1 - remote];
    let mut client = local.client(
        0,
        BTreeMap::from([(remote as u32, proxy.address().to_owned())]),
    );
    let mut worker = local.store.database.worker().unwrap();
    let mut tx = client.begin(local.store.clone(), &mut worker).unwrap();
    let id = tx.id();
    assert_eq!(
        tx.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert!(!once.load(Ordering::Acquire));
    assert_eq!(tx.id(), id);
    assert_eq!(nodes[remote].store.writer_claims.reader_count(), 1);
    if unavailable_abort {
        assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
        assert!(client.is_fenced());
        assert_eq!(nodes[remote].store.writer_claims.reader_count(), 1);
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
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
    proxy.shutdown();
}
#[test]
fn lost_first_scoped_capture_cleans_the_original_reader() {
    lost_capture(0, false);
}
#[test]
fn lost_last_scoped_capture_cleans_all_original_readers() {
    lost_capture(1, false);
}
#[test]
fn unknown_first_scoped_capture_retains_its_reader_until_exact_resolution() {
    lost_capture(0, true);
}
#[test]
fn unknown_last_scoped_capture_retains_its_reader_until_exact_resolution() {
    lost_capture(1, true);
}
