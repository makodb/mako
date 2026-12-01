use super::*;
use sto_core::protocol::reader_exclusion::Admission as Exclusion;

#[test]
fn alias_capture_retries_share_one_guard_and_cancel_releases_only_that_alias() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut actor = Actor::new(&node);
    let original = scopes().as_slice().len();
    assert_eq!(node.store.writer_claims.reader_count(), original);
    let first = Descriptor::new(1, scope()).unwrap();
    super::super::binding::confirm(&mut actor, &first);
    for _ in 0..3 {
        assert_eq!(
            actor.view(&first, Operation::Capture).unwrap(),
            ViewReply::Admission(CaptureAdmission::Admitted)
        );
        assert_eq!(node.store.writer_claims.reader_count(), original + 1);
    }
    let second = Descriptor::new(2, scope()).unwrap();
    assert_eq!(
        actor.view(&second, Operation::Capture).unwrap(),
        ViewReply::Admission(CaptureAdmission::Admitted)
    );
    assert_eq!(node.store.writer_claims.reader_count(), original + 2);
    actor.view(&second, Operation::Cancel).unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), original + 1);
    actor.call(Action::Abort).unwrap();
    clean(&[node]);
}

#[test]
fn sibling_reader_keeps_alias_exclusion_pending_without_losing_private_writes() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let sibling = captured(tx.capture_catalog_view(scope()).unwrap());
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
    for _ in 0..2 {
        assert_eq!(
            tx.exclude_catalog_alias_readers(&writer).unwrap(),
            Exclusion::Pending
        );
        assert_eq!(
            tx.capture_catalog_view(scope()).unwrap(),
            CatalogCapture::Blocked
        );
        for owner in 0..2 {
            assert_value(&mut tx, &sibling, owner, b"db/a", Some(b"base"));
            assert_value(&mut tx, &writer, owner, b"db/a", Some(b"private"));
        }
    }
    captured(tx.capture_catalog_view(other()).unwrap());
    assert_eq!(tx.id(), id);
    tx.abort().unwrap();
    clean(&nodes);
    published(&nodes, b"db/a", Some(b"base"));
}

#[test]
fn writer_alias_exempts_its_own_export_and_disjoint_alias_but_blocks_fresh_siblings() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let writer = captured(tx.capture_catalog_view(scope()).unwrap());
    captured(tx.capture_catalog_view(other()).unwrap());
    let exported = tx.export_catalog_view(&writer).unwrap();
    assert_eq!(
        tx.admit_catalog_writer(&writer, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&writer, &target(owner), Mutation::Put, b"db/a", b"saved")
            .unwrap();
    }
    for _ in 0..2 {
        assert_eq!(
            tx.exclude_catalog_alias_readers(&writer).unwrap(),
            Exclusion::Granted
        );
        assert_eq!(
            tx.capture_catalog_view(scope()).unwrap(),
            CatalogCapture::Blocked
        );
    }
    tx.commit().unwrap();
    exported.check().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 1);
    }
    drop(exported);
    clean(&nodes);
    published(&nodes, b"db/a", Some(b"saved"));
}

#[test]
fn completed_source_exempts_one_alias_and_waits_for_the_siblings_final_borrower() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(scope()).unwrap();
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    let sibling = captured(tx.capture_catalog_view(scope()).unwrap());
    let source = tx.export_catalog_view(&first).unwrap();
    let sibling = tx.export_catalog_view(&sibling).unwrap();
    tx.commit().unwrap();
    let borrower = sibling.clone();
    let mut next = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    next.capture_scoped_read_view(scope()).unwrap();
    next.bind_exclusion_source(source.clone()).unwrap();
    let writer = captured(next.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        next.admit_catalog_writer(&writer, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        next.exclude_catalog_alias_readers(&writer).unwrap(),
        Exclusion::Pending
    );
    drop(sibling);
    assert_eq!(
        next.exclude_catalog_alias_readers(&writer).unwrap(),
        Exclusion::Pending
    );
    borrower.check().unwrap();
    drop(borrower);
    assert_eq!(
        next.exclude_catalog_alias_readers(&writer).unwrap(),
        Exclusion::Granted
    );
    next.commit().unwrap();
    source.check().unwrap();
    drop(source);
    clean(&nodes);
}

#[test]
fn alias_reader_capacity_on_last_owner_cleans_partial_capture_and_keeps_prior_alias() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    nodes[1].store.writer_claims.registry.lock().readers = reader_exclusion::Registry::new(
        1,
        crate::receiver::fresh_lease().unwrap(),
        scopes().as_slice().len() + 1,
        reader_exclusion::MAX_GATES,
    )
    .unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    for _ in 0..2 {
        assert_eq!(
            tx.capture_catalog_view(scope()).unwrap(),
            CatalogCapture::Capacity
        );
        for node in &nodes {
            assert_eq!(
                node.store.writer_claims.reader_count(),
                scopes().as_slice().len() + 1
            );
        }
    }
    for owner in 0..2 {
        assert_value(&mut tx, &first, owner, b"db/a", Some(b"base"));
    }
    tx.abort().unwrap();
    clean(&nodes);
}

#[test]
fn legacy_exclusion_cannot_reuse_an_alias_gate() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(scope()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        tx.exclude_catalog_alias_readers(&alias).unwrap(),
        Exclusion::Granted
    );
    assert_eq!(
        tx.exclude_catalog_readers(scope()).unwrap_err().code,
        ErrorCode::Invalid
    );
    tx.abort().unwrap();
    clean(&[node]);
}

fn lost_exclusion(remote: usize, mismatch: bool) {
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
            Action::CatalogView { operation: Operation::ExcludeReaders { .. }, .. }))
            && inject.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |mut reply| {
            if lose {
                let Reply::Participant(response) = &mut reply else { panic!("participant") };
                let Ok(Value::CatalogView { view, reply: ViewReply::ReaderExclusion(Exclusion::Granted) })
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
        tx.exclude_catalog_alias_readers(&writer).unwrap_err().code,
        ErrorCode::Transport
    );
    assert!(!armed.load(Ordering::Acquire));
    assert_eq!(
        tx.exclude_catalog_alias_readers(&writer).unwrap_err().code,
        ErrorCode::Transport
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    {
        let state = nodes[remote].store.writer_claims.registry.lock();
        assert_eq!(state.readers.gate_count(), 1);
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
                .readers
                .gate_count(),
            0
        );
    }
    clean(&nodes);
    published(&nodes, b"db/a", Some(b"base"));
    proxy.shutdown();
}

#[test]
fn lost_first_alias_exclusion_reply_retains_the_original_gate_until_resolution() {
    lost_exclusion(0, false);
}
#[test]
fn lost_last_alias_exclusion_reply_resolves_all_original_owners() {
    lost_exclusion(1, false);
}
#[test]
fn mismatched_alias_exclusion_reply_fences_the_original_writer() {
    lost_exclusion(1, true);
}
