use super::*;

#[derive(Clone, Copy)]
enum Fault {
    Stage,
    Check,
    Confirm,
    Cancel,
    Attempt,
    Refusal,
}

fn run(kind: Fault, remote: usize, promotion: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let service = nodes[remote].service.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let inject = armed.clone();
    let unavailable = Arc::new(AtomicBool::new(false));
    let blocked = unavailable.clone();
    let stale = Arc::new(AtomicBool::new(false));
    let stale_check = stale.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "alias writer cleanup unavailable")));
            return;
        }
        let operation = match &message {
            Message::Participant(r) => match &r.action {
                Action::CatalogView { operation, .. } => Some(operation),
                _ => None,
            },
            _ => None,
        };
        let make_stale = matches!(operation, Some(Operation::CheckWriter { .. })) && stale_check.swap(false, Ordering::AcqRel);
        let selected = match kind {
            Fault::Stage | Fault::Attempt => matches!(operation, Some(Operation::StageWriter { .. })),
            Fault::Check => matches!(operation, Some(Operation::CheckWriter { .. })),
            Fault::Confirm => matches!(operation, Some(Operation::ConfirmWriter { .. })),
            Fault::Cancel => matches!(operation, Some(Operation::CancelWriter { .. })),
            Fault::Refusal => false,
        };
        let lose = selected && inject.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |mut reply| {
            if make_stale {
                let Reply::Participant(response) = &mut reply else { panic!("participant") };
                let Ok(Value::CatalogView { reply: ViewReply::Writer { admission, .. }, .. }) = &mut response.result else { panic!("writer check") };
                assert!(matches!(admission, WriterAdmission::Pending | WriterAdmission::AlreadyWritable));
                *admission = WriterAdmission::SnapshotChanged;
            }
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                if matches!(kind, Fault::Attempt) {
                    let Reply::Participant(response) = &mut reply else { unreachable!() };
                    let Ok(Value::CatalogView { reply: ViewReply::Writer { attempt, .. }, .. }) = &mut response.result else { unreachable!() };
                    *attempt += 1;
                } else {
                    reply = Reply::Error(Error::new(ErrorCode::Transport, "lost alias writer reply"));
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
    let prior = captured(tx.capture_catalog_view(other()).unwrap());
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&prior, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(
            &prior,
            &target(owner),
            Mutation::Put,
            b"other/a",
            b"prior-private",
        )
        .unwrap();
    }
    if promotion {
        assert_eq!(
            tx.admit_catalog_writer(&alias, Mode::Shared).unwrap(),
            Admission::Admitted
        );
        for owner in 0..2 {
            tx.mutate_catalog_view(
                &alias,
                &target(owner),
                Mutation::Put,
                b"db/a",
                b"prior-main",
            )
            .unwrap();
        }
    }
    let id = tx.id();
    armed.store(true, Ordering::Release);
    stale.store(
        matches!(kind, Fault::Cancel | Fault::Refusal),
        Ordering::Release,
    );
    unavailable.store(!matches!(kind, Fault::Refusal), Ordering::Release);
    let result = tx.admit_catalog_writer(&alias, Mode::Reserved);
    assert_eq!(tx.id(), id);
    if matches!(kind, Fault::Refusal) {
        assert_eq!(result.unwrap(), Admission::SnapshotChanged);
        assert!(!stale.load(Ordering::Acquire));
        for owner in 0..2 {
            assert_value(&mut tx, &prior, owner, b"other/a", Some(b"prior-private"));
        }
        for node in &nodes {
            assert_eq!(
                node.store.writer_claims.registry.lock().writers.len(),
                if promotion { 2 } else { 1 }
            );
        }
        assert_eq!(
            tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
            Admission::Admitted
        );
        for owner in 0..2 {
            tx.mutate_catalog_view(&alias, &target(owner), Mutation::Put, b"db/a", b"retry")
                .unwrap();
        }
        tx.commit().unwrap();
        published(&nodes, b"other/a", Some(b"prior-private"));
        published(&nodes, b"db/a", Some(b"retry"));
    } else {
        assert_eq!(result.unwrap_err().code, ErrorCode::Transport);
        assert!(!armed.load(Ordering::Acquire));
        if matches!(kind, Fault::Cancel) {
            // The first lost cancellation must not skip the last owner.
            for node in &nodes {
                assert_eq!(
                    node.store.writer_claims.registry.lock().writers.len(),
                    if promotion { 2 } else { 1 }
                );
            }
        }
        assert_eq!(
            tx.get_catalog_view(&prior, &target(remote as u32), b"other/a")
                .unwrap_err()
                .code,
            ErrorCode::Transport
        );
        assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
        assert!(client.is_fenced());
        assert!(!nodes[remote]
            .store
            .writer_claims
            .registry
            .lock()
            .writers
            .is_empty());
        assert_ne!(nodes[remote].store.writer_claims.reader_count(), 0);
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
        published(&nodes, b"other/a", None);
        published(&nodes, b"db/a", Some(b"base"));
    }
    clean(&nodes);
    proxy.shutdown();
}

#[test]
fn lost_first_writer_stage_retains_original_private_effects_until_resolution() {
    run(Fault::Stage, 0, false);
}
#[test]
fn lost_last_writer_stage_retains_original_private_effects_until_resolution() {
    run(Fault::Stage, 1, false);
}
#[test]
fn lost_first_writer_check_fences_the_original_transaction() {
    run(Fault::Check, 0, false);
}
#[test]
fn lost_last_writer_check_fences_the_original_transaction() {
    run(Fault::Check, 1, false);
}
#[test]
fn lost_first_writer_confirmation_never_exposes_partial_admission() {
    run(Fault::Confirm, 0, false);
}
#[test]
fn lost_last_writer_confirmation_requires_original_resolution() {
    run(Fault::Confirm, 1, false);
}
#[test]
fn lost_first_writer_cancellation_still_cancels_every_other_owner() {
    run(Fault::Cancel, 0, false);
}
#[test]
fn lost_last_writer_cancellation_preserves_earlier_claims_until_resolution() {
    run(Fault::Cancel, 1, false);
}
#[test]
fn mismatched_writer_attempt_reply_cannot_confirm_another_round() {
    run(Fault::Attempt, 1, false);
}
#[test]
fn check_refusal_preserves_earlier_private_effects_and_retries_the_same_alias() {
    run(Fault::Refusal, 1, false);
}
#[test]
fn promotion_check_refusal_restores_prior_modes_and_private_effects() {
    run(Fault::Refusal, 1, true);
}
#[test]
fn lost_promotion_cancellation_never_discards_the_prior_native_writer() {
    run(Fault::Cancel, 0, true);
}
#[test]
fn lost_promotion_confirmation_requires_original_private_writer_resolution() {
    run(Fault::Confirm, 1, true);
}
