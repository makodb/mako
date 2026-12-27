use super::*;

#[test]
fn known_abort_retains_the_lost_prepare_reply_cause() {
    lost_prepare_reply(false);
}

#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_known_abort_retains_the_lost_prepare_reply_cause() {
    lost_prepare_reply(true);
}

fn lost_prepare_reply(masstree: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open_with_engine(&disks[0].0, 0, true, masstree),
        Node::open_with_engine(&disks[1].0, 1, true, masstree),
    ];
    let lose_reply = Arc::new(AtomicBool::new(true));
    let injected = lose_reply.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let lose = matches!(&message, Message::Transaction(r)
            if matches!(r.action, TransactionAction::Prepare { .. }))
            && injected.swap(false, Ordering::AcqRel);
        service.dispatch(
            message,
            Box::new(move |reply| {
                respond(if lose {
                    Reply::Error(Error::new(
                        ErrorCode::Transport,
                        "injected lost prepare acknowledgement",
                    ))
                } else {
                    reply
                });
            }),
        );
    })
    .unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let target = Target {
        owner: 1,
        log_id: 1,
        access: access(),
    };
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(claim(Mode::Reserved).scope)
        .unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    tx.mutate(&target, Mutation::Put, b"db/known-abort", b"uncommitted")
        .unwrap();
    let id = tx.id();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(!client.is_fenced());
    assert!(!lose_reply.load(Ordering::Acquire));
    for node in &nodes {
        let entry = node.store.journal.lookup(id).unwrap().unwrap();
        assert!(!entry.unresolved());
        assert_eq!(entry.participant.unwrap().outcome, Some(Outcome::Abort));
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    assert_eq!(
        nodes[0].store.journal.lookup(id).unwrap().unwrap().decision,
        Some(Outcome::Abort)
    );
    // A confirmed abort permits a new attempt. Its read must see no private
    // effect from the failed write, and its next write must be able to commit.
    client
        .run(nodes[0].store.clone(), &mut worker, |tx| {
            tx.capture_scoped_read_view(claim(Mode::Reserved).scope)?;
            assert_eq!(
                tx.admit_scoped_write(claim(Mode::Reserved))?,
                Admission::Admitted
            );
            assert_eq!(tx.get(&target, b"db/known-abort")?, None);
            tx.mutate(&target, Mutation::Put, b"db/known-abort", b"after abort")
        })
        .unwrap();
    proxy.shutdown();
    assert!(
        error
            .message
            .contains("injected lost prepare acknowledgement"),
        "{error:?}"
    );
    assert!(error.message.contains("Transport"), "{error:?}");
}
