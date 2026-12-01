use super::*;
use std::sync::atomic::AtomicU64;

#[derive(Clone, Copy)]
enum Lost {
    Acquire,
    Promote,
    Revert,
    Confirm,
}

fn lost_reply(lost: Lost, remote: usize) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let blocker = matches!(lost, Lost::Revert).then(|| {
        let (stream, lease, admission) = actor(&nodes[1], 7, catalog(b"z/", Mode::Shared));
        assert!(matches!(admission, Acquisition::Granted(_)));
        (stream, lease)
    });
    let service = nodes[remote].service.clone();
    let once = Arc::new(AtomicBool::new(true));
    let fault = once.clone();
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let last_promotion = Arc::new(AtomicU64::new(0));
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) { respond(Reply::Error(Error::new(ErrorCode::Transport, "catalog writer cleanup unavailable"))); return; }
        let promotes_last = matches!(&message, Message::Participant(r) if matches!(&r.action, Action::PromoteWriter { claim, .. } if claim.scope.prefix() == b"z/"));
        let matching = match (&message, lost) {
            (Message::Participant(r), Lost::Acquire) => matches!(&r.action, Action::AcquireWriter { claim, .. } if claim.scope.prefix() == b"z/"),
            (_, Lost::Promote) => promotes_last,
            (Message::Participant(r), Lost::Revert) => matches!(&r.action, Action::RevertWriterPromotion { .. }),
            (Message::Participant(r), Lost::Confirm) => matches!(&r.action, Action::ConfirmWriterPromotion { id } if id.serial == last_promotion.load(Ordering::Acquire)),
            _ => false,
        };
        let lose = matching && fault.swap(false, Ordering::AcqRel);
        let saved_promotion = last_promotion.clone();
        service.dispatch(message, Box::new(move |reply| {
            if promotes_last {
                if let Reply::Participant(response) = &reply {
                    if let Ok(Value::WriterClaim(Acquisition::Granted(id))) = &response.result {
                        saved_promotion.store(id.serial, Ordering::Release);
                    }
                }
            }
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost later catalog writer reply")));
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
    tx.capture_catalog_read_view(scopes()).unwrap();
    let mut prior = vec![
        (b"db/".as_slice(), Mode::Shared),
        (b"keep/".as_slice(), Mode::Reserved),
    ];
    if !matches!(lost, Lost::Acquire) {
        prior.push((b"z/", Mode::Shared));
    }
    assert_eq!(
        tx.admit_catalog_writes(requested(&prior)).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    if !matches!(lost, Lost::Acquire) {
        for owner in 0..2 {
            for key in [b"db/a".as_slice(), b"z/a"] {
                tx.mutate(&target(owner), Mutation::Put, key, b"discard")
                    .unwrap();
            }
        }
    }
    let mut desired = vec![
        (b"db/".as_slice(), Mode::Reserved),
        (b"z/".as_slice(), Mode::Reserved),
    ];
    if matches!(lost, Lost::Acquire) {
        desired.push((b"a-new/", Mode::Reserved));
    }
    assert_eq!(
        tx.admit_catalog_writes(requested(&desired))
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
    let held = if matches!(lost, Lost::Acquire) { 4 } else { 3 }
        + usize::from(blocker.is_some() && remote == 1);
    assert_eq!(
        nodes[remote]
            .store
            .writer_claims
            .registry
            .lock()
            .writers
            .len(),
        held
    );
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    assert_eq!(
        nodes[remote]
            .store
            .writer_claims
            .registry
            .lock()
            .writers
            .len(),
        held
    );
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
        nodes[1].op(stream, lease, 3, Action::Abort).unwrap();
    }
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
    let mut next_client = local.client(
        1,
        BTreeMap::from([(remote as u32, nodes[remote].endpoint.clone())]),
    );
    let mut next = next_client.begin(local.store.clone(), &mut worker).unwrap();
    next.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(
        next.admit_catalog_writes(requested(&[
            (b"db/", Mode::Reserved),
            (b"z/", Mode::Reserved)
        ]))
        .unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        assert_eq!(
            next.get(&target(owner), b"db/a").unwrap(),
            Some(b"base".to_vec())
        );
        assert_eq!(next.get(&target(owner), b"z/a").unwrap(), None);
        assert_eq!(next.get(&target(owner), b"a-new/a").unwrap(), None);
    }
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn lost_first_owner_later_catalog_acquisition_retains_original_claims() {
    lost_reply(Lost::Acquire, 0);
}
#[test]
fn lost_last_owner_later_catalog_acquisition_retains_original_claims() {
    lost_reply(Lost::Acquire, 1);
}
#[test]
fn lost_later_catalog_promotion_retains_every_mode_until_original_abort() {
    lost_reply(Lost::Promote, 1);
}
#[test]
fn lost_catalog_reversal_fences_without_discarding_other_catalog_claims() {
    lost_reply(Lost::Revert, 1);
}
#[test]
fn lost_first_owner_final_catalog_confirmation_cannot_expose_partial_modes() {
    lost_reply(Lost::Confirm, 0);
}
#[test]
fn lost_last_owner_final_catalog_confirmation_cannot_replay_private_rows() {
    lost_reply(Lost::Confirm, 1);
}
