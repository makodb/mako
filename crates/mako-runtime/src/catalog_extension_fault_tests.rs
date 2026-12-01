use super::*;

#[derive(Clone, Copy)]
enum Lost {
    Prepare,
    Confirm,
    Cancel,
}

fn lost_reply(lost: Lost, remote: usize) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let blocker = matches!(lost, Lost::Cancel).then(|| block_new_catalog(&nodes[1]));
    let service = nodes[remote].service.clone();
    let once = Arc::new(AtomicBool::new(true));
    let fault = once.clone();
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) { respond(Reply::Error(Error::new(ErrorCode::Transport, "catalog extension cleanup unavailable"))); return; }
        let matching = match (&message, lost) {
            (Message::Participant(r), Lost::Prepare) => matches!(r.action, Action::PrepareCatalogExtension { .. }),
            (Message::Participant(r), Lost::Confirm) => matches!(r.action, Action::ConfirmCatalogExtension { .. }),
            (Message::Participant(r), Lost::Cancel) => matches!(r.action, Action::CancelCatalogExtension { .. }),
            _ => false,
        };
        let lose = matching && fault.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost catalog extension reply")));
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
    tx.capture_catalog_read_view(initial()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let view = tx.export_read_view().unwrap();
    let connection = tx.export_connection().unwrap();
    let id = tx.id();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap_err().code,
        ErrorCode::Transport
    );
    assert!(!once.load(Ordering::Acquire));
    assert_eq!(tx.id(), id);
    assert_eq!(
        tx.get(&target(0), b"db/a").unwrap_err().code,
        ErrorCode::Transport
    );
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    let remote_readers = if matches!(lost, Lost::Cancel) { 1 } else { 2 };
    assert_eq!(
        nodes[remote].store.writer_claims.reader_count(),
        remote_readers
    );
    assert_eq!(
        nodes[remote]
            .store
            .writer_claims
            .registry
            .lock()
            .writers
            .len(),
        1
    );
    assert!(view.check().is_err());
    assert!(connection.check().is_err());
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
    if let Some((stream, lease)) = blocker {
        nodes[1].op(stream, lease, 4, Action::Abort).unwrap();
    }
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
        assert_eq!(node.store.writer_claims.connection_count(), 0);
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
    }
    assert!(view.check().is_err());
    assert!(connection.check().is_err());
    proxy.shutdown();
}

#[test]
fn lost_first_extension_prepare_preserves_original_claims_until_resolution() {
    lost_reply(Lost::Prepare, 0);
}
#[test]
fn lost_last_extension_prepare_preserves_original_claims_until_resolution() {
    lost_reply(Lost::Prepare, 1);
}
#[test]
fn lost_first_extension_confirmation_cannot_expose_a_partial_collection() {
    lost_reply(Lost::Confirm, 0);
}
#[test]
fn lost_last_extension_confirmation_cannot_replace_or_reactivate_old_exports() {
    lost_reply(Lost::Confirm, 1);
}
#[test]
fn lost_extension_cancellation_fences_the_original_attempt_and_its_exports() {
    lost_reply(Lost::Cancel, 0);
}
