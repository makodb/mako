use super::*;

#[test]
fn lost_connection_export_reply_keeps_only_the_unacknowledged_finite_lease() {
    for remote in 0..2 {
        let disks = [Disk::new(), Disk::new()];
        let nodes = [
            Node::open(&disks[0].0, 0, true),
            Node::open(&disks[1].0, 1, true),
        ];
        let service = nodes[remote].service.clone();
        let once = Arc::new(AtomicBool::new(true));
        let fault = once.clone();
        let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
            let lose = matches!(&message, Message::Participant(r) if matches!(r.action, Action::ExportConnectionLease { .. }))
                && fault.swap(false, Ordering::AcqRel);
            service.dispatch(message, Box::new(move |reply| {
                if lose {
                    assert!(matches!(&reply, Reply::Participant(r) if matches!(&r.result, Ok(Value::ConnectionLease(_)))));
                    respond(Reply::Error(Error::new(ErrorCode::Transport, "lost connection export reply")));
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
        tx.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap();
        let id = tx.id();
        assert_eq!(
            tx.export_connection().err().unwrap().code,
            ErrorCode::Transport
        );
        assert_eq!(
            tx.export_connection().err().unwrap().code,
            ErrorCode::Transport
        );
        assert_eq!(tx.id(), id);
        tx.abort().unwrap();
        assert!(!once.load(Ordering::Acquire));
        assert_eq!(local.store.writer_claims.connection_count(), 0);
        assert_eq!(nodes[remote].store.writer_claims.connection_count(), 1);
        for node in &nodes {
            assert_eq!(node.store.writer_claims.reader_count(), 0);
            assert!(node
                .store
                .epochs
                .drained(node.store.epochs.cut().unwrap())
                .unwrap());
        }
        nodes[remote]
            .store
            .connections
            .elapse(crate::connection_lease::LEASE_MILLIS + 1);
        nodes[remote].store.connections.sweep().unwrap();
        assert_eq!(nodes[remote].store.writer_claims.connection_count(), 0);
        let mut tx = client.begin(local.store.clone(), &mut worker).unwrap();
        tx.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap();
        let connection = tx.export_connection().unwrap();
        tx.abort().unwrap();
        connection.check().unwrap();
        drop(connection);
        proxy.shutdown();
    }
}

#[test]
fn foreign_connection_check_reply_after_commit_fails_handle_without_changing_commit() {
    for remote in 0..2 {
        let disks = [Disk::new(), Disk::new()];
        let nodes = [
            Node::open(&disks[0].0, 0, true),
            Node::open(&disks[1].0, 1, true),
        ];
        let service = nodes[remote].service.clone();
        let once = Arc::new(AtomicBool::new(true));
        let fault = once.clone();
        let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
            let corrupt = matches!(&message, Message::ConnectionLease(r) if r.action == ConnectionLeaseAction::Check)
                && fault.swap(false, Ordering::AcqRel);
            service.dispatch(message, Box::new(move |mut reply| {
                if corrupt {
                    let Reply::ConnectionLease(response) = &mut reply else { panic!("connection response") };
                    response.result.as_ref().unwrap();
                    response.id.serial += 1;
                }
                respond(reply);
            }));
        }).unwrap();
        let local = &nodes[1 - remote];
        let mut client = local.client(
            0,
            BTreeMap::from([(remote as u32, proxy.address().to_owned())]),
        );
        let mut worker = local.store.database.worker().unwrap();
        let mut tx = client.begin(local.store.clone(), &mut worker).unwrap();
        tx.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap();
        let connection = tx.export_connection().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
            Admission::Admitted
        );
        let id = tx.id();
        for owner in 0..2 {
            tx.mutate(
                &Target {
                    owner,
                    log_id: 1,
                    access: access(),
                },
                Mutation::Put,
                b"db/a",
                b"committed",
            )
            .unwrap();
        }
        assert_eq!(tx.commit().unwrap_err().code, ErrorCode::CommittedFailure);
        assert!(!once.load(Ordering::Acquire));
        assert!(!client.is_fenced());
        assert!(connection.check().is_err());
        for node in &nodes {
            let entry = node.store.journal.lookup(id).unwrap().unwrap();
            assert_eq!(entry.participant.unwrap().outcome, Some(Outcome::Commit));
            assert_eq!(node.store.writer_claims.connection_count(), 0);
        }
        let mut check = client.begin(local.store.clone(), &mut worker).unwrap();
        for owner in 0..2 {
            assert_eq!(
                check
                    .get(
                        &Target {
                            owner,
                            log_id: 1,
                            access: access()
                        },
                        b"db/a"
                    )
                    .unwrap(),
                Some(b"committed".to_vec())
            );
        }
        check.abort().unwrap();
        assert!(connection.check().is_err());
        proxy.shutdown();
    }
}
#[test]
fn connection_binding_requires_original_membership_scope_and_a_fresh_candidate() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let peers = BTreeMap::from([(1, nodes[1].endpoint.clone())]);
    let mut seed_client = nodes[0].client(0, peers.clone());
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut sources = Vec::new();
    for _ in 0..2 {
        let mut seed = seed_client
            .begin(nodes[0].store.clone(), &mut worker)
            .unwrap();
        seed.capture_scoped_read_view(claim(Mode::Shared).scope)
            .unwrap();
        let source = seed.export_connection().unwrap();
        seed.abort().unwrap();
        source.check().unwrap();
        sources.push(source);
    }
    for invalid in 0..5 {
        let mut client = nodes[0].client(
            1,
            if invalid == 0 {
                BTreeMap::new()
            } else {
                peers.clone()
            },
        );
        let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
        let scope = if invalid == 1 {
            sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap()
        } else {
            claim(Mode::Shared).scope
        };
        tx.capture_scoped_read_view(scope).unwrap();
        if invalid == 2 {
            assert_eq!(
                tx.get(
                    &Target {
                        owner: 0,
                        log_id: 1,
                        access: access()
                    },
                    b"db/a"
                )
                .unwrap()
                .unwrap(),
                b"base"
            );
        }
        if invalid == 3 {
            assert_eq!(
                tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
                Admission::Admitted
            );
        }
        if invalid == 4 {
            tx.bind_connection_source(sources[0].clone()).unwrap();
            tx.bind_connection_source(sources[0].clone()).unwrap();
        }
        assert_eq!(
            tx.bind_connection_source(sources[usize::from(invalid == 4)].clone())
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        tx.abort().unwrap();
        for source in &sources {
            source.check().unwrap();
        }
    }
    drop(sources.pop());
    let source = sources.pop().unwrap();
    let mut client = nodes[0].client(2, peers);
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(claim(Mode::Shared).scope)
        .unwrap();
    tx.bind_connection_source(source.clone()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        tx.exclude_connections().unwrap(),
        sto_core::protocol::reader_exclusion::Admission::Granted
    );
    tx.abort().unwrap();
    source.check().unwrap();
}
