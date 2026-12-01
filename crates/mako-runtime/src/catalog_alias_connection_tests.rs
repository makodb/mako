use super::*;
use sto_core::protocol::reader_exclusion::Admission as Exclusion;

#[test]
fn alias_membership_retries_keep_distinct_claims_without_retaining_data_pins() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut actor = Actor::new(&node);
    let first = Descriptor::new(1, scope()).unwrap();
    let sibling = Descriptor::new(2, scope()).unwrap();
    super::super::binding::confirm(&mut actor, &first);
    super::super::binding::confirm(&mut actor, &sibling);
    let ViewReply::ConnectionExported(own) =
        actor.view(&first, Operation::ExportConnection).unwrap()
    else {
        panic!("membership")
    };
    let ViewReply::ConnectionExported(other) =
        actor.view(&sibling, Operation::ExportConnection).unwrap()
    else {
        panic!("membership")
    };
    assert_ne!(own, other);
    for _ in 0..3 {
        assert_eq!(
            actor.view(&first, Operation::ExportConnection).unwrap(),
            ViewReply::ConnectionExported(own)
        );
        assert_eq!(node.store.writer_claims.connection_count(), 2);
    }
    assert_eq!(
        node.store.connections.get(own).err().unwrap().code,
        ErrorCode::Busy
    );
    actor.call(Action::Heartbeat { owner: 0 }).unwrap();
    actor.call(Action::Abort).unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    assert!(node
        .store
        .epochs
        .drained(node.store.epochs.cut().unwrap())
        .unwrap());
    let borrower = node.store.connections.get(other).unwrap();
    node.store.connections.close(other).unwrap();
    assert_eq!(node.store.writer_claims.connection_count(), 2);
    node.store.connections.close(own).unwrap();
    assert_eq!(node.store.writer_claims.connection_count(), 1);
    drop(borrower);
    assert_eq!(node.store.writer_claims.connection_count(), 0);
    clean(&[node]);
}

#[test]
fn completed_alias_membership_exempts_only_its_source_and_waits_for_the_last_borrower() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    let sibling = captured(tx.capture_catalog_view(scope()).unwrap());
    let separate = captured(tx.capture_catalog_view(other()).unwrap());
    let own = tx.export_catalog_connection(&first).unwrap();
    assert!(Arc::ptr_eq(
        &own,
        &tx.export_catalog_connection(&first).unwrap()
    ));
    let sibling = tx.export_catalog_connection(&sibling).unwrap();
    let separate = tx.export_catalog_connection(&separate).unwrap();
    tx.commit().unwrap();
    assert_eq!(own.outcome().unwrap(), Outcome::Commit);
    clean(&nodes);
    let ids = sibling.exclusion_sources(&scope().into(), &[0, 1]).unwrap();
    let borrower = nodes[1].store.connections.get(ids[&1]).unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let writer = captured(tx.capture_catalog_view(scope()).unwrap());
    tx.bind_catalog_connection_source(&writer, own.clone())
        .unwrap();
    tx.bind_catalog_connection_source(&writer, own.clone())
        .unwrap();
    assert_eq!(
        tx.admit_catalog_writer(&writer, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&writer, &target(owner), Mutation::Put, b"db/a", b"saved")
            .unwrap();
    }
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Pending
    );
    for node in &nodes {
        let state = node.store.writer_claims.registry.lock();
        assert_eq!(state.readers.gate_count(), 1);
        assert_eq!(state.connections.gate_count(), 1);
    }
    drop(sibling);
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Pending
    );
    drop(borrower);
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Granted
    );
    tx.commit().unwrap();
    own.check().unwrap();
    separate.check().unwrap();
    drop((own, separate));
    clean(&nodes);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.connection_count(), 0);
    }
    published(&nodes, b"db/a", Some(b"saved"));
}

#[test]
fn alias_connection_exclusion_waits_for_data_before_registering_stronger_gates() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(scope()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    let member = tx.export_catalog_connection(&alias).unwrap();
    let data = tx.export_catalog_view(&alias).unwrap();
    tx.commit().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(scope()).unwrap();
    let writer = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&writer, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Pending
    );
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .connections
            .gate_count(),
        0
    );
    drop(data);
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Pending
    );
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .connections
            .gate_count(),
        1
    );
    drop(member);
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer).unwrap(),
        Exclusion::Granted
    );
    assert_eq!(
        tx.capture_catalog_view(scope()).unwrap(),
        CatalogCapture::Blocked
    );
    tx.abort().unwrap();
    assert_eq!(node.store.writer_claims.connection_count(), 0);
    clean(&[node]);
}

#[test]
fn legacy_connection_exclusion_cannot_reuse_an_alias_reader_gate() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut actor = Actor::new(&node);
    let writer = Descriptor::new(1, scope()).unwrap();
    super::super::binding::confirm(&mut actor, &writer);
    assert!(matches!(
        actor
            .view(
                &writer,
                Operation::StageWriter {
                    attempt: 1,
                    mode: Mode::Reserved
                }
            )
            .unwrap(),
        ViewReply::Writer {
            admission: WriterAdmission::Pending,
            ..
        }
    ));
    actor
        .view(&writer, Operation::CheckWriter { attempt: 1 })
        .unwrap();
    actor
        .view(&writer, Operation::ConfirmWriter { attempt: 1 })
        .unwrap();
    assert_eq!(
        actor
            .view(&writer, Operation::ExcludeReaders { source: None })
            .unwrap(),
        ViewReply::ReaderExclusion(Exclusion::Granted)
    );
    assert_eq!(
        actor
            .call(Action::ExcludeConnections {
                owner: 0,
                scope: scope(),
                source: None
            })
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    actor.call(Action::Abort).unwrap();
    assert_eq!(node.store.writer_claims.connection_count(), 0);
    clean(&[node]);
}

fn connection_export_failure(remote: usize, mismatch: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let service = nodes[remote].service.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let inject = armed.clone();
    let unavailable = Arc::new(AtomicBool::new(false));
    let blocked = unavailable.clone();
    let lost_id = Arc::new(std::sync::Mutex::new(None));
    let observed = lost_id.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "alias export cleanup unavailable")));
            return;
        }
        let lose = matches!(&message, Message::Participant(r)
            if matches!(&r.action, Action::CatalogView { operation: Operation::ExportConnection, .. }))
            && inject.swap(false, Ordering::AcqRel);
        let observed = observed.clone();
        service.dispatch(message, Box::new(move |mut reply| {
            if lose {
                let Reply::Participant(response) = &mut reply else { panic!("participant"); };
                let Ok(Value::CatalogView { view, reply: ViewReply::ConnectionExported(id) }) = &mut response.result
                    else { panic!("alias export"); };
                *observed.lock().unwrap() = Some(*id);
                if mismatch {
                    *view = Descriptor::new(view.serial() + 1, view.scope().clone()).unwrap();
                } else {
                    reply = Reply::Error(Error::new(ErrorCode::Transport, "lost alias export reply"));
                }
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
    tx.capture_catalog_read_view(scopes()).unwrap();
    let earlier = captured(tx.capture_catalog_view(other()).unwrap());
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&earlier, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(
            &earlier,
            &target(owner),
            Mutation::Put,
            b"other/a",
            b"private",
        )
        .unwrap();
    }
    let prior = tx.export_catalog_connection(&earlier).unwrap();
    let id = tx.id();
    unavailable.store(true, Ordering::Release);
    armed.store(true, Ordering::Release);
    assert_eq!(
        tx.export_catalog_connection(&alias).err().unwrap().code,
        ErrorCode::Transport
    );
    assert!(!armed.load(Ordering::Acquire));
    assert_eq!(
        tx.export_catalog_connection(&alias).err().unwrap().code,
        ErrorCode::Transport
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    assert!(prior.check().is_err());
    assert!(!nodes[remote]
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    unavailable.store(false, Ordering::Release);
    for _ in 0..2 {
        assert_eq!(
            crate::client::resolve_transaction(
                local.network.clone(),
                local.store.clone(),
                id,
                Duration::from_secs(5),
            )
            .unwrap(),
            Outcome::Abort
        );
    }
    assert!(prior.check().is_err());
    published(&nodes, b"other/a", None);
    // The fixture knows the unacknowledged lease from its intercepted reply.
    // The client cannot close it and must rely on the finite server lease.
    let lost = lost_id.lock().unwrap().unwrap();
    assert_ne!(nodes[remote].store.writer_claims.connection_count(), 0);
    nodes[remote].store.connections.close(lost).unwrap();
    drop(prior);
    clean(&nodes);
    proxy.shutdown();
}

#[test]
fn lost_first_alias_connection_export_keeps_original_writer_cleanup_identity() {
    connection_export_failure(0, false);
}
#[test]
fn lost_last_alias_connection_export_closes_the_acknowledged_partial_set() {
    connection_export_failure(1, false);
}
#[test]
fn mismatched_alias_connection_export_cannot_attach_another_membership() {
    connection_export_failure(1, true);
}

fn lost_connection_exclusion(remote: usize, mismatch: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let service = nodes[remote].service.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let inject = armed.clone();
    let unavailable = Arc::new(AtomicBool::new(false));
    let blocked = unavailable.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "alias exclusion cleanup unavailable")));
            return;
        }
        let lose = matches!(&message, Message::Participant(r) if matches!(&r.action,
            Action::CatalogView { operation: Operation::ExcludeConnections { .. }, .. }))
            && inject.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |mut reply| {
            if lose {
                let Reply::Participant(response) = &mut reply else { panic!("participant") };
                let Ok(Value::CatalogView { view, reply: ViewReply::ConnectionExclusion(Exclusion::Granted) })
                    = &mut response.result else { panic!("granted exclusion") };
                if mismatch {
                    *view = Descriptor::new(view.serial() + 1, view.scope().clone()).unwrap();
                } else {
                    reply = Reply::Error(Error::new(ErrorCode::Transport, "lost alias exclusion reply"));
                }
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
    tx.capture_catalog_read_view(scopes()).unwrap();
    let writer = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&writer, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&writer, &target(owner), Mutation::Put, b"db/a", b"private")
            .unwrap();
    }
    let id = tx.id();
    unavailable.store(true, Ordering::Release);
    armed.store(true, Ordering::Release);
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer)
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert!(!armed.load(Ordering::Acquire));
    assert_eq!(
        tx.exclude_catalog_alias_connections(&writer)
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    {
        let state = nodes[remote].store.writer_claims.registry.lock();
        assert_eq!(state.connections.gate_count(), 1);
        assert_eq!(state.writers.len(), 1);
    }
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
    for node in &nodes {
        assert_eq!(
            node.store
                .writer_claims
                .registry
                .lock()
                .connections
                .gate_count(),
            0
        );
    }
    clean(&nodes);
    published(&nodes, b"db/a", Some(b"base"));
    proxy.shutdown();
}

#[test]
fn lost_first_alias_connection_exclusion_reply_retains_the_original_gate_until_resolution() {
    lost_connection_exclusion(0, false);
}
#[test]
fn lost_last_alias_connection_exclusion_reply_resolves_all_original_owners() {
    lost_connection_exclusion(1, false);
}
#[test]
fn mismatched_alias_connection_exclusion_reply_fences_the_original_writer() {
    lost_connection_exclusion(1, true);
}
