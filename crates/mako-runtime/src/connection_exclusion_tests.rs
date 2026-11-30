use super::*;

impl Actor<'_> {
    fn export_connection(&mut self) -> ConnectionLeaseId {
        let Value::ConnectionLease(id) = self
            .op(Action::ExportConnectionLease {
                owner: self.node.store.owner,
            })
            .unwrap()
        else {
            panic!("connection lease reply")
        };
        id
    }
    fn exclude_connections(&mut self, source: Option<ConnectionLeaseId>) -> Result<ReadAdmission> {
        match self.op(Action::ExcludeConnections {
            owner: self.node.store.owner,
            scope: self.scope.clone(),
            source,
        })? {
            Value::ConnectionExclusion(admission) => Ok(admission),
            _ => panic!("connection exclusion reply"),
        }
    }
}
fn connection_action(
    node: &Node,
    id: ConnectionLeaseId,
    action: ConnectionLeaseAction,
) -> Result<()> {
    let Reply::ConnectionLease(reply) =
        node.call(Message::ConnectionLease(ConnectionLeaseRequest {
            id,
            action,
        }))
    else {
        panic!("connection operation reply")
    };
    assert_eq!(reply.id, id);
    reply.result
}
fn completed_connection(node: &Node, worker: u32, prefix: &[u8]) -> ConnectionLeaseId {
    let mut source = Actor::open(node, worker, prefix).unwrap();
    let id = source.export_connection();
    source.abort();
    connection_action(node, id, ConnectionLeaseAction::Check).unwrap();
    id
}
fn gates(node: &Node) -> (usize, usize) {
    let state = node.store.writer_claims.registry.lock();
    (state.readers.gate_count(), state.connections.gate_count())
}

#[test]
fn connection_exclusion_requires_reserved_writer_and_granted_actual_reader_gate() {
    for mode in 0..4 {
        let disk = Disk::new();
        let node = Node::open(&disk.0, 0, true);
        let mut writer = Actor::open(&node, 1, b"db/").unwrap();
        let mut foreign = if mode == 3 {
            Some(Actor::open(&node, 2, b"db/").unwrap())
        } else {
            None
        };
        if mode == 1 {
            writer
                .op(Action::AcquireWriter {
                    owner: 0,
                    claim: claim(Mode::Shared),
                })
                .unwrap();
        } else if mode >= 2 {
            writer.reserve();
        }
        if mode == 3 {
            assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Pending);
        }
        assert!(writer.exclude_connections(None).is_err());
        assert_eq!(gates(&node), (0, 0));
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        if let Some(foreign) = &mut foreign {
            foreign.abort();
        }
        Actor::open(&node, 3, b"db/").unwrap().abort();
    }
}

#[test]
fn pending_connection_gate_keeps_exact_closed_source_and_waits_for_borrowed_foreign_member() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let own = completed_connection(&node, 1, b"db/");
    let foreign = completed_connection(&node, 2, b"db/");
    let borrowed_own = node.store.connections.get(own).unwrap();
    let borrowed_foreign = node.store.connections.get(foreign).unwrap();
    let mut writer = Actor::open(&node, 3, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Pending
    );
    assert_eq!(gates(&node), (1, 1));
    assert_eq!(
        writer.tx(TransactionAction::Lock).unwrap_err().code,
        ErrorCode::Busy
    );
    assert_eq!(
        Actor::open(&node, 4, b"db/").err().unwrap().code,
        ErrorCode::Busy
    );
    Actor::open(&node, 5, b"other/").unwrap().abort();
    connection_action(&node, own, ConnectionLeaseAction::Renew).unwrap();
    connection_action(&node, foreign, ConnectionLeaseAction::Renew).unwrap();
    connection_action(&node, own, ConnectionLeaseAction::Close).unwrap();
    assert!(node.store.connections.get(own).is_err());
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Pending
    );
    connection_action(&node, foreign, ConnectionLeaseAction::Close).unwrap();
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Pending
    );
    drop(borrowed_foreign);
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Granted
    );
    drop(borrowed_own);
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Granted
    );
    writer.abort();
    assert_eq!(gates(&node), (0, 0));
    Actor::open(&node, 6, b"db/").unwrap().abort();
}

#[test]
fn expired_foreign_membership_releases_pending_connection_exclusion() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let foreign = completed_connection(&node, 1, b"db/");
    let mut writer = Actor::open(&node, 2, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
    assert_eq!(
        writer.exclude_connections(None).unwrap(),
        ReadAdmission::Pending
    );
    node.store
        .connections
        .elapse(crate::connection_lease::LEASE_MILLIS + 1);
    node.store.connections.sweep().unwrap();
    assert!(connection_action(&node, foreign, ConnectionLeaseAction::Check).is_err());
    assert_eq!(
        writer.exclude_connections(None).unwrap(),
        ReadAdmission::Granted
    );
    writer.abort();
    assert_eq!(gates(&node), (0, 0));
}

#[test]
fn pending_or_foreign_connection_source_cannot_exempt_membership() {
    for invalid in 0..4 {
        let disk = Disk::new();
        let node = Node::open(&disk.0, 0, true);
        let original = if invalid == 0 {
            None
        } else {
            Some(completed_connection(
                &node,
                1,
                if invalid == 1 { b"other/" } else { b"db/" },
            ))
        };
        let mut writer = Actor::open(&node, 2, b"db/").unwrap();
        let source = if let Some(mut id) = original {
            if invalid == 2 {
                id.incarnation += 1;
            }
            if invalid == 3 {
                id.owner += 1;
            }
            id
        } else {
            writer.export_connection() // same participant is still pending
        };
        writer.reserve();
        assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
        assert!(writer.exclude_connections(Some(source)).is_err());
        if invalid == 3 {
            // Admission rejects a malformed owner before executing or consuming
            // its sequence. Original ownership survives until explicit abort.
            assert_eq!(gates(&node), (1, 0));
            writer.sequence -= 1;
            writer.abort();
        }
        assert_eq!(gates(&node), (0, 0));
        if let Some(original) = original {
            connection_action(&node, original, ConnectionLeaseAction::Check).unwrap();
            connection_action(&node, original, ConnectionLeaseAction::Close).unwrap();
        }
    }
}

#[test]
fn changed_connection_exemption_aborts_original_gates_without_rebinding() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let own = completed_connection(&node, 1, b"db/");
    let foreign = completed_connection(&node, 2, b"db/");
    let mut writer = Actor::open(&node, 3, b"db/").unwrap();
    writer.reserve();
    assert_eq!(writer.exclude(None).unwrap(), ReadAdmission::Granted);
    assert_eq!(
        writer.exclude_connections(Some(own)).unwrap(),
        ReadAdmission::Pending
    );
    assert_eq!(
        writer.exclude_connections(Some(foreign)).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(gates(&node), (0, 0));
    for id in [own, foreign] {
        connection_action(&node, id, ConnectionLeaseAction::Check).unwrap();
        connection_action(&node, id, ConnectionLeaseAction::Close).unwrap();
    }
    Actor::open(&node, 4, b"db/").unwrap().abort();
}
#[test]
fn lost_or_corrupt_connection_exclusion_reply_retains_original_cleanup_identity() {
    use std::sync::atomic::AtomicUsize;
    for corrupt in [false, true] {
        for pending in [false, true] {
            let disks = [Disk::new(), Disk::new()];
            let nodes = [
                Node::open(&disks[0].0, 0, true),
                Node::open(&disks[1].0, 1, true),
            ];
            let foreign = pending.then(|| completed_connection(&nodes[1], 9, b"db/"));
            let blocked = Arc::new(AtomicBool::new(true));
            let cleanup_blocked = blocked.clone();
            let requests = Arc::new(AtomicUsize::new(0));
            let request_count = requests.clone();
            let service = nodes[1].service.clone();
            let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
                let abort = matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort))
                    || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }));
                if abort && cleanup_blocked.load(Ordering::Acquire) {
                    respond(Reply::Error(Error::new(ErrorCode::Transport, "connection cleanup unavailable")));
                    return;
                }
                let fault = matches!(&message, Message::Participant(r) if matches!(r.action, Action::ExcludeConnections { .. }));
                if fault { request_count.fetch_add(1, Ordering::AcqRel); }
                service.dispatch(message, Box::new(move |mut reply| {
                    if fault {
                        if corrupt {
                            let Reply::Participant(response) = &mut reply else { panic!("participant reply") };
                            assert!(matches!(response.result, Ok(Value::ConnectionExclusion(_))));
                            response.result = Ok(Value::Done);
                        } else {
                            reply = Reply::Error(Error::new(ErrorCode::Transport, "lost connection exclusion reply"));
                        }
                    }
                    respond(reply);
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
            assert_eq!(
                tx.exclude_connections().unwrap_err().code,
                ErrorCode::Transport
            );
            assert_eq!(tx.id(), id);
            assert_eq!(
                tx.exclude_connections().unwrap_err().code,
                ErrorCode::Transport
            );
            assert_eq!(
                tx.get(&target, b"db/new").unwrap_err().code,
                ErrorCode::Transport
            );
            assert_eq!(requests.load(Ordering::Acquire), 1);
            for node in &nodes {
                assert_eq!(gates(node), (1, 1));
                assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
            }
            if let Some(id) = foreign {
                connection_action(&nodes[1], id, ConnectionLeaseAction::Renew).unwrap();
            }
            assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
            assert!(client.is_fenced());
            assert_eq!(gates(&nodes[0]), (0, 0));
            assert_eq!(gates(&nodes[1]), (1, 1));
            blocked.store(false, Ordering::Release);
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
            for node in &nodes {
                assert_eq!(gates(node), (0, 0));
                assert!(node.store.writer_claims.registry.lock().writers.is_empty());
            }
            if let Some(id) = foreign {
                connection_action(&nodes[1], id, ConnectionLeaseAction::Check).unwrap();
                connection_action(&nodes[1], id, ConnectionLeaseAction::Close).unwrap();
            }
            let mut next_client =
                nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
            let mut next = next_client
                .begin(nodes[0].store.clone(), &mut worker)
                .unwrap();
            next.capture_scoped_read_view(claim(Mode::Reserved).scope)
                .unwrap();
            assert_eq!(next.get(&target, b"db/new").unwrap(), None);
            next.abort().unwrap();
            proxy.shutdown();
        }
    }
}
