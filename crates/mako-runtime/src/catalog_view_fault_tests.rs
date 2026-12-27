use super::*;

#[derive(Clone, Copy)]
enum Fault {
    Capture,
    Check,
    Confirm,
    Cancel,
    Stale,
    Descriptor,
}
fn run(fault_kind: Fault, remote: usize) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let service = nodes[remote].service.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let fault = armed.clone();
    let unavailable = Arc::new(AtomicBool::new(false));
    let blocked = unavailable.clone();
    let stale = Arc::new(AtomicBool::new(false));
    let stale_check = stale.clone();
    let mut proxy=RpcServer::start(&nodes[remote].network,"127.0.0.1:0",move |message,respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message,Message::Participant(r) if r.action==Action::Abort)
            || matches!(&message,Message::Transaction(r) if matches!(r.action,TransactionAction::Decide { outcome:Outcome::Abort,.. }))
        ) { respond(Reply::Error(Error::new(ErrorCode::Transport,"alias cleanup unavailable")));return; }
        let operation=match &message { Message::Participant(r)=>match &r.action { Action::CatalogView { operation,.. }=>Some(operation),_=>None },_=>None };
        let make_stale=matches!(operation,Some(Operation::Check)) && stale_check.swap(false,Ordering::AcqRel);
        let matches=match fault_kind {
            Fault::Capture|Fault::Descriptor=>matches!(operation,Some(Operation::Capture)),
            Fault::Check=>matches!(operation,Some(Operation::Check)),
            Fault::Confirm=>matches!(operation,Some(Operation::Confirm)),
            Fault::Cancel=>matches!(operation,Some(Operation::Cancel)),
            Fault::Stale=>false,
        };
        let inject=matches && fault.swap(false,Ordering::AcqRel);
        service.dispatch(message,Box::new(move |mut reply| {
            if make_stale {
                let Reply::Participant(response)=&mut reply else { panic!("participant") };
                let Ok(Value::CatalogView { reply:ViewReply::Check(facts),.. })=&mut response.result else { panic!("check facts") };
                facts.current_generation=facts.captured_generation.checked_add(1).unwrap();
            }
            if inject {
                assert!(matches!(&reply,Reply::Participant(r) if r.result.is_ok()));
                if matches!(fault_kind,Fault::Descriptor) {
                    let Reply::Participant(response)=&mut reply else { unreachable!() };
                    let Ok(Value::CatalogView { view,.. })=&mut response.result else { unreachable!() };
                    *view=Descriptor::new(view.serial()+1,view.scope().clone()).unwrap();
                } else { reply=Reply::Error(Error::new(ErrorCode::Transport,"lost alias reply")); }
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
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    let id = tx.id();
    let view = tx.export_read_view().unwrap();
    armed.store(true, Ordering::Release);
    stale.store(
        matches!(fault_kind, Fault::Cancel | Fault::Stale),
        Ordering::Release,
    );
    if !matches!(fault_kind, Fault::Stale) {
        unavailable.store(true, Ordering::Release);
    }
    let result = tx.capture_catalog_view(scope());
    assert_eq!(tx.id(), id);
    if matches!(fault_kind, Fault::Stale) {
        assert_eq!(result.unwrap(), CatalogCapture::Blocked);
        assert!(!stale.load(Ordering::Acquire));
        assert_eq!(
            tx.get_catalog_view(&first, &target(remote as u32), b"db/a")
                .unwrap()
                .as_deref(),
            Some(b"base".as_slice())
        );
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        captured(tx.capture_catalog_view(scope()).unwrap());
        tx.abort().unwrap();
        view.check().unwrap();
        drop(view);
    } else {
        assert_eq!(result.unwrap_err().code, ErrorCode::Transport);
        assert!(!armed.load(Ordering::Acquire));
        assert_eq!(
            tx.get_catalog_view(&first, &target(remote as u32), b"db/a")
                .unwrap_err()
                .code,
            ErrorCode::Transport
        );
        assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
        assert!(client.is_fenced());
        // Three original scope guards, the earlier alias, and the second
        // alias unless cancellation already released its unconfirmed claim.
        assert_eq!(nodes[remote].store.writer_claims.reader_count(),
            if matches!(fault_kind, Fault::Cancel) { 4 } else { 5 });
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
        assert!(view.check().is_err());
    }
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
    }
    proxy.shutdown();
}
#[test]
fn lost_first_alias_capture_retains_original_authority_until_resolution() {
    run(Fault::Capture, 0);
}
#[test]
fn lost_last_alias_capture_retains_original_authority_until_resolution() {
    run(Fault::Capture, 1);
}
#[test]
fn lost_alias_check_cannot_expose_an_uncertified_view() {
    run(Fault::Check, 1);
}
#[test]
fn lost_first_alias_confirmation_requires_original_id_resolution() {
    run(Fault::Confirm, 0);
}
#[test]
fn lost_last_alias_confirmation_requires_original_id_resolution() {
    run(Fault::Confirm, 1);
}
#[test]
fn lost_alias_cancellation_fences_all_prior_views() {
    run(Fault::Cancel, 0);
}
#[test]
fn stale_alias_round_cancels_additions_and_keeps_prior_views_usable() {
    run(Fault::Stale, 1);
}
#[test]
fn mismatched_alias_reply_cannot_grant_another_view() {
    run(Fault::Descriptor, 0);
}
