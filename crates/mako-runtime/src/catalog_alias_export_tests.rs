use super::*;
use sto_core::protocol::remote::SuccessorState;

#[test]
fn alias_exports_count_only_their_own_committed_catalog_rows() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let writer = captured(tx.capture_catalog_view(scope()).unwrap());
    let sibling = captured(tx.capture_catalog_view(scope()).unwrap());
    let other_writer = captured(tx.capture_catalog_view(other()).unwrap());
    let exported = tx.export_catalog_view(&writer).unwrap();
    assert!(Arc::ptr_eq(
        &exported,
        &tx.export_catalog_view(&writer).unwrap()
    ));
    let other_export = tx.export_catalog_view(&other_writer).unwrap();
    let sibling_export = tx.export_catalog_view(&sibling).unwrap();
    assert!(exported.check().is_err());
    assert_eq!(
        tx.admit_catalog_writer(&writer, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        tx.admit_catalog_writer(&other_writer, Mode::Shared)
            .unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&writer, &target(owner), Mutation::Put, b"db/a", b"written")
            .unwrap();
        tx.mutate_catalog_view(
            &other_writer,
            &target(owner),
            Mutation::Put,
            b"other/a",
            b"one",
        )
        .unwrap();
        tx.mutate_catalog_view(
            &other_writer,
            &target(owner),
            Mutation::Put,
            b"other/b",
            b"two",
        )
        .unwrap();
        assert!(!tx
            .mutate_catalog_view(
                &writer,
                &target(owner),
                Mutation::Remove,
                b"db/missing",
                b""
            )
            .unwrap());
    }
    tx.commit().unwrap();
    assert_eq!(exported.successor_state().unwrap(), SuccessorState::Current);
    assert_eq!(
        other_export.successor_state().unwrap(),
        SuccessorState::Current
    );
    assert_eq!(
        sibling_export.successor_state().unwrap(),
        SuccessorState::Changed
    );
    publish_key(&nodes, b"other/a", b"foreign");
    assert_eq!(exported.successor_state().unwrap(), SuccessorState::Current);
    assert_eq!(
        other_export.successor_state().unwrap(),
        SuccessorState::Changed
    );
    publish_key(&nodes, b"db/a", b"foreign");
    assert_eq!(exported.successor_state().unwrap(), SuccessorState::Changed);
    drop((exported, other_export, sibling_export));
    clean(&nodes);
}

fn export_failure(remote: usize, mismatch: bool) {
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
            if matches!(&r.action, Action::CatalogView { operation: Operation::Export, .. }))
            && inject.swap(false, Ordering::AcqRel);
        let observed = observed.clone();
        service.dispatch(message, Box::new(move |mut reply| {
            if lose {
                let Reply::Participant(response) = &mut reply else { panic!("participant"); };
                let Ok(Value::CatalogView { view, reply: ViewReply::Exported(id) }) = &mut response.result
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
    let prior = tx.export_catalog_view(&earlier).unwrap();
    let id = tx.id();
    unavailable.store(true, Ordering::Release);
    armed.store(true, Ordering::Release);
    assert_eq!(
        tx.export_catalog_view(&alias).err().unwrap().code,
        ErrorCode::Transport
    );
    assert!(!armed.load(Ordering::Acquire));
    assert_eq!(
        tx.export_catalog_view(&alias).err().unwrap().code,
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
    assert_ne!(nodes[remote].store.writer_claims.reader_count(), 0);
    nodes[remote].store.read_views.close(lost).unwrap();
    drop(prior);
    clean(&nodes);
    proxy.shutdown();
}

#[test]
fn lost_first_alias_export_keeps_original_writer_cleanup_identity() {
    export_failure(0, false);
}
#[test]
fn lost_last_alias_export_closes_the_acknowledged_partial_set() {
    export_failure(1, false);
}
#[test]
fn mismatched_alias_export_reply_cannot_attach_another_snapshot() {
    export_failure(1, true);
}
