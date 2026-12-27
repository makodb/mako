use super::*;

#[test]
fn partial_promotion_refusal_preserves_existing_writer_and_private_rows() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&alias, &target(owner), Mutation::Put, b"db/a", b"private")
            .unwrap();
    }
    let mut blocker = Actor::new(&nodes[1]);
    blocker
        .call(Action::AcquireWriter {
            owner: 1,
            claim: claim(Mode::Shared),
        })
        .unwrap();
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
        Admission::WriterBusy
    );
    for owner in 0..2 {
        assert_value(&mut tx, &alias, owner, b"db/a", Some(b"private"));
    }
    // The first owner's pending promotion must have reverted to Shared.
    let mut first_probe = Actor::new(&nodes[0]);
    assert!(matches!(
        first_probe
            .call(Action::AcquireWriter {
                owner: 0,
                claim: claim(Mode::Shared)
            })
            .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    first_probe.call(Action::Abort).unwrap();
    blocker.call(Action::Abort).unwrap();
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"private"));
    clean(&nodes);
}

#[test]
fn pending_alias_cannot_lock_and_exact_cancellation_keeps_capture_usable() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let stream = Stream { node: 0, worker: 7 };
    let lease = node.open_actor(stream, 71);
    let mut actor = Actor {
        node: &node,
        stream,
        lease,
        sequence: 0,
    };
    actor
        .call(Action::CaptureCatalogReadView {
            owner: 0,
            scopes: scopes(),
        })
        .unwrap();
    let view = Descriptor::new(1, scope()).unwrap();
    confirm_capture(&mut actor, &view);
    actor
        .view(
            &view,
            Operation::StageWriter {
                attempt: 1,
                mode: Mode::Shared,
            },
        )
        .unwrap();
    for action in [TransactionAction::Lock, TransactionAction::LockReadView] {
        let Reply::Transaction(reply) = node.call(Message::Transaction(TransactionRequest {
            id: TransactionId {
                coordinator: 0,
                worker: 7,
                incarnation: 71,
                attempt: 1,
            },
            lease,
            term: 0,
            action,
        })) else {
            panic!("lock reply")
        };
        assert_eq!(reply.result.unwrap_err().code, ErrorCode::Invalid);
    }
    actor
        .view(&view, Operation::CancelWriter { attempt: 1 })
        .unwrap();
    assert!(matches!(
        actor
            .view(
                &view,
                Operation::Get {
                    access: access(),
                    key: b"db/a".to_vec()
                }
            )
            .unwrap(),
        ViewReply::Point { value: Some(_), .. }
    ));
    actor
        .view(
            &view,
            Operation::StageWriter {
                attempt: 2,
                mode: Mode::Shared,
            },
        )
        .unwrap();
    actor
        .view(&view, Operation::CheckWriter { attempt: 2 })
        .unwrap();
    for _ in 0..2 {
        actor
            .view(&view, Operation::ConfirmWriter { attempt: 2 })
            .unwrap();
    }
    actor
        .view(
            &view,
            Operation::Mutate {
                access: access(),
                mutation: Mutation::Put,
                key: b"db/a".to_vec(),
                value: b"private".to_vec(),
            },
        )
        .unwrap();
    actor.call(Action::Abort).unwrap();
    published(std::slice::from_ref(&node), b"db/a", Some(b"base"));
    clean(&[node]);
}

fn publication_round(after_check: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let armed = Arc::new(AtomicBool::new(false));
    let hold = armed.clone();
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let selected = matches!(&message, Message::Participant(r) if matches!(&r.action,
            Action::CatalogView { operation: Operation::StageWriter { .. }, .. } if !after_check)
            || matches!(&r.action, Action::CatalogView { operation: Operation::CheckWriter { .. }, .. } if after_check));
        if selected && hold.swap(false, Ordering::AcqRel) {
            let release = release_rx.clone();
            let reached = reached_tx.clone();
            let service = service.clone();
            if after_check {
                service.dispatch(message, Box::new(move |reply| {
                    assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                    reached.send(()).unwrap();
                    std::thread::spawn(move || {
                        release.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                        respond(reply);
                    });
                }));
            } else {
                reached.send(()).unwrap();
                std::thread::spawn(move || {
                    release.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                    service.dispatch(message, respond);
                });
            }
        } else { service.dispatch(message, respond); }
    }).unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    let result = std::thread::scope(|threads| {
        let publish_nodes = &nodes;
        let publisher = threads.spawn(move || {
            reached_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            // Only owner0 changes. A wrong stage/check-per-owner loop would
            // have certified it before owner1 stages and miss this publication.
            publish_key(&publish_nodes[..1], b"db/a", b"foreign");
            release_tx.send(()).unwrap();
        });
        armed.store(true, Ordering::Release);
        let result = tx.admit_catalog_writer(&alias, Mode::Shared).unwrap();
        publisher.join().unwrap();
        result
    });
    assert!(!armed.load(Ordering::Acquire));
    if after_check {
        // Certification has finished; confirmation cannot turn this into a
        // healthy refusal. Native OCC must reject the later stale write.
        assert_eq!(result, Admission::Admitted);
        if let Err(error) =
            tx.mutate_catalog_view(&alias, &target(0), Mutation::Put, b"db/a", b"must-abort")
        {
            assert_eq!(error.code, ErrorCode::Conflict);
        }
        assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Conflict);
        published(&nodes[..1], b"db/a", Some(b"foreign"));
        published(&nodes[1..], b"db/a", Some(b"base"));
    } else {
        assert_eq!(result, Admission::SnapshotChanged);
        for node in &nodes {
            assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
        }
        let fresh = captured(tx.capture_catalog_view(scope()).unwrap());
        assert_eq!(
            tx.admit_catalog_writer(&fresh, Mode::Shared).unwrap(),
            Admission::Admitted
        );
        for owner in 0..2 {
            tx.mutate_catalog_view(&fresh, &target(owner), Mutation::Put, b"db/a", b"retry")
                .unwrap();
        }
        tx.commit().unwrap();
        published(&nodes, b"db/a", Some(b"retry"));
    }
    clean(&nodes);
    proxy.shutdown();
}
#[test]
fn all_owners_stage_before_any_alias_writer_is_certified() {
    publication_round(false);
}
#[test]
fn publication_after_certification_requires_native_conflict_instead_of_partial_refusal() {
    publication_round(true);
}

#[test]
fn delayed_final_alias_confirmation_cannot_revive_expired_original_authority() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let (hold, held) = mpsc::sync_channel(1);
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let pause = matches!(&message, Message::Participant(r) if matches!(&r.action,
            Action::CatalogView { operation: Operation::ConfirmWriter { .. }, .. }));
        let hold = hold.clone();
        service.dispatch(
            message,
            Box::new(move |reply| {
                if pause {
                    hold.try_send((reply, respond))
                        .unwrap_or_else(|_| panic!("confirmation hold occupied"));
                } else {
                    respond(reply);
                }
            }),
        );
    })
    .unwrap();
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
        tx.capture_catalog_read_view(scopes()).unwrap();
        let alias = captured(tx.capture_catalog_view(scope()).unwrap());
        let admission = tx.admit_catalog_writer(&alias, Mode::Reserved);
        if admission.is_err() {
            assert_eq!(
                tx.get_catalog_view(&alias, &target(0), b"db/a")
                    .unwrap_err()
                    .code,
                ErrorCode::Transport
            );
        }
        finished.send((admission, tx.abort())).unwrap();
    });
    let (reply, respond) = held.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(&reply, Reply::Participant(r) if matches!(r.result, Ok(Value::CatalogView { reply: ViewReply::WriterDone { .. }, .. })))
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while nodes
        .iter()
        .any(|node| !node.store.writer_claims.registry.lock().writers.is_empty())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "alias participants did not expire"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut client = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut next = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    next.capture_catalog_read_view(scopes()).unwrap();
    let alias = captured(next.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        next.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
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
    next.abort().unwrap();
    clean(&nodes);
    proxy.shutdown();
}
