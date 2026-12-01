use super::*;
use sto_core::protocol::catalog_view::WriterAdmission;
#[path = "catalog_alias_writer_fault_tests.rs"]
mod faults;
#[path = "catalog_alias_writer_interleaving_tests.rs"]
mod interleaving;
#[path = "catalog_alias_writer_recovery_tests.rs"]
mod recovery;
#[path = "catalog_alias_export_tests.rs"]
mod exports;
#[path = "catalog_alias_connection_tests.rs"]
mod connections;

fn other() -> Scope {
    Scope::new(1, b"other/".to_vec()).unwrap()
}
fn publish_key(nodes: &[Node], key: &[u8], value: &[u8]) {
    std::thread::scope(|threads| {
        threads
            .spawn(|| {
                let peers = nodes
                    .iter()
                    .skip(1)
                    .map(|node| (node.store.owner, node.endpoint.clone()))
                    .collect();
                let mut client = nodes[0].client(1, peers);
                let mut worker = nodes[0].store.database.worker().unwrap();
                let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
                for node in nodes {
                    tx.mutate(&target(node.store.owner), Mutation::Put, key, value)
                        .unwrap();
                }
                tx.commit().unwrap();
            })
            .join()
            .unwrap();
    });
}
fn assert_value(
    tx: &mut crate::client::Transaction<'_, '_>,
    alias: &CatalogReadView,
    owner: u32,
    key: &[u8],
    value: Option<&[u8]>,
) {
    assert_eq!(
        tx.get_catalog_view(alias, &target(owner), key)
            .unwrap()
            .as_deref(),
        value
    );
}
fn published(nodes: &[Node], key: &[u8], expected: Option<&[u8]>) {
    std::thread::scope(|threads| {
        threads
            .spawn(|| {
                let peers = nodes
                    .iter()
                    .skip(1)
                    .map(|node| (node.store.owner, node.endpoint.clone()))
                    .collect();
                let mut client = nodes[0].client(2, peers);
                let mut worker = nodes[0].store.database.worker().unwrap();
                let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
                for node in nodes {
                    assert_eq!(
                        tx.get(&target(node.store.owner), key).unwrap().as_deref(),
                        expected
                    );
                }
                tx.commit().unwrap();
            })
            .join()
            .unwrap();
    });
}
fn clean(nodes: &[Node]) {
    for node in nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
    }
}

#[test]
fn stale_alias_refusal_preserves_old_reads_while_fresh_alias_commits() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let id = tx.id();
    let old = captured(tx.capture_catalog_view(scope()).unwrap());
    for owner in 0..2 {
        assert_value(&mut tx, &old, owner, b"db/a", Some(b"base"));
    }
    publish_key(&nodes, b"db/a", b"later");
    assert_eq!(
        tx.admit_catalog_writer(&old, Mode::Shared).unwrap(),
        Admission::SnapshotChanged
    );
    let fresh = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&fresh, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        assert!(tx
            .mutate_catalog_view(&fresh, &target(owner), Mutation::Put, b"db/a", b"private")
            .unwrap());
        assert_value(&mut tx, &old, owner, b"db/a", Some(b"base"));
        assert_value(&mut tx, &fresh, owner, b"db/a", Some(b"private"));
    }
    assert_eq!(tx.id(), id);
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"private"));
    clean(&nodes);
}

#[test]
fn unrelated_publication_does_not_refuse_alias_admission_or_revalidate_readonly_siblings() {
    let disk = Disk::new();
    let nodes = [open(&disk.0, 0)];
    let mut client = nodes[0].client(0, BTreeMap::new());
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let main = captured(tx.capture_catalog_view(scope()).unwrap());
    let aux = captured(tx.capture_catalog_view(other()).unwrap());
    assert_value(&mut tx, &aux, 0, b"other/a", None);
    publish_key(&nodes, b"other/a", b"later");
    assert_eq!(
        tx.admit_catalog_writer(&main, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    tx.mutate_catalog_view(&main, &target(0), Mutation::Put, b"db/a", b"main-private")
        .unwrap();
    assert_value(&mut tx, &aux, 0, b"other/a", None);
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"main-private"));
    published(&nodes, b"other/a", Some(b"later"));
    clean(&nodes);
}

#[test]
fn last_owner_stale_refusal_cancels_first_native_admission_before_fresh_retry() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let old = captured(tx.capture_catalog_view(scope()).unwrap());
    publish_key(&nodes[1..], b"db/a", b"only-last-owner");
    assert_eq!(
        tx.admit_catalog_writer(&old, Mode::Reserved).unwrap(),
        Admission::SnapshotChanged
    );
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
    }
    let fresh = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&fresh, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&fresh, &target(owner), Mutation::Put, b"db/a", b"fresh")
            .unwrap();
        assert_value(&mut tx, &old, owner, b"db/a", Some(b"base"));
    }
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"fresh"));
    clean(&nodes);
}

#[test]
fn last_owner_claim_refusal_retracts_only_new_alias_claims_and_can_retry() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut blocker = Actor::new(&nodes[1]);
    assert!(matches!(
        blocker
            .call(Action::AcquireWriter {
                owner: 1,
                claim: claim(Mode::Reserved)
            })
            .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    let id = tx.id();
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(
        nodes[0].store.writer_claims.registry.lock().writers.len(),
        0
    );
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    blocker.call(Action::Abort).unwrap();
    assert_eq!(tx.id(), id);
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&alias, &target(owner), Mutation::Put, b"db/a", b"retry")
            .unwrap();
    }
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"retry"));
    clean(&nodes);
}

#[test]
fn late_scope_and_alias_capture_preserve_main_private_effects_and_see_later_auxiliary_commits() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scope().into()).unwrap();
    let main = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&main, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(
            &main,
            &target(owner),
            Mutation::Put,
            b"db/a",
            b"main-private",
        )
        .unwrap();
    }
    publish_key(&nodes, b"other/a", b"late-aux");
    assert_eq!(
        tx.extend_catalog_scopes(scopes()).unwrap(),
        CaptureAdmission::Admitted
    );
    let aux = captured(tx.capture_catalog_view(other()).unwrap());
    for owner in 0..2 {
        assert_value(&mut tx, &aux, owner, b"other/a", Some(b"late-aux"));
    }
    assert_eq!(
        tx.admit_catalog_writer(&aux, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(
            &aux,
            &target(owner),
            Mutation::Put,
            b"other/a",
            b"aux-private",
        )
        .unwrap();
        assert_value(&mut tx, &main, owner, b"db/a", Some(b"main-private"));
    }
    tx.commit().unwrap();
    published(&nodes, b"db/a", Some(b"main-private"));
    published(&nodes, b"other/a", Some(b"aux-private"));
    clean(&nodes);
}

#[test]
fn duplicate_alias_writer_refusal_preserves_private_scan_overlay_and_noop_dependencies() {
    let disk = Disk::new();
    let nodes = [open(&disk.0, 0)];
    let mut client = nodes[0].client(0, BTreeMap::new());
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    let second = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&first, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    assert!(!tx
        .mutate_catalog_view(&first, &target(0), Mutation::Insert, b"db/a", b"ignored")
        .unwrap());
    assert!(tx
        .mutate_catalog_view(&first, &target(0), Mutation::Remove, b"db/a", b"")
        .unwrap());
    assert!(!tx
        .mutate_catalog_view(&first, &target(0), Mutation::Remove, b"db/missing", b"")
        .unwrap());
    assert!(tx
        .mutate_catalog_view(&first, &target(0), Mutation::Insert, b"db/z", b"inserted")
        .unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&second, Mode::Shared).unwrap(),
        Admission::WriterBusy
    );
    assert_value(&mut tx, &second, 0, b"db/a", Some(b"base"));
    for reverse in [false, true] {
        let rows = tx
            .scan_catalog_view_page(
                &first,
                &schema(),
                access().table,
                Bound::Included(b"db/".to_vec()),
                Bound::Excluded(b"db0".to_vec()),
                reverse,
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (&rows[0].key, &rows[0].value),
            (&b"db/z".to_vec(), &b"inserted".to_vec())
        );
    }
    tx.commit().unwrap();
    published(&nodes, b"db/a", None);
    published(&nodes, b"db/z", Some(b"inserted"));
    clean(&nodes);
}

fn confirm_capture(actor: &mut Actor<'_>, view: &Descriptor) {
    actor.view(view, Operation::Capture).unwrap();
    let ViewReply::Check(facts) = actor.view(view, Operation::Check).unwrap() else {
        panic!("facts")
    };
    assert!(facts.is_current());
    actor.view(view, Operation::Confirm).unwrap();
}
fn admitted(attempt: u64, admission: WriterAdmission) -> ViewReply {
    ViewReply::Writer { attempt, admission }
}

#[test]
fn exact_writer_controls_require_check_and_preserve_cancellation_identity() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut actor = Actor::new(&node);
    let view = Descriptor::new(1, scope()).unwrap();
    confirm_capture(&mut actor, &view);
    for attempt in [1, 2] {
        for _ in 0..2 {
            assert_eq!(
                actor
                    .view(
                        &view,
                        Operation::StageWriter {
                            attempt,
                            mode: Mode::Shared
                        }
                    )
                    .unwrap(),
                admitted(attempt, WriterAdmission::Pending)
            );
        }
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
        assert_eq!(
            actor
                .view(&view, Operation::CancelWriter { attempt })
                .unwrap(),
            ViewReply::WriterDone { attempt }
        );
        assert_eq!(
            actor
                .view(&view, Operation::CancelWriter { attempt })
                .unwrap(),
            ViewReply::WriterDone { attempt }
        );
    }
    assert_eq!(
        actor
            .view(
                &view,
                Operation::StageWriter {
                    attempt: 3,
                    mode: Mode::Shared
                }
            )
            .unwrap(),
        admitted(3, WriterAdmission::Pending)
    );
    // A confirmation from another round must abort, never activate attempt 3.
    assert_eq!(
        actor
            .view(&view, Operation::ConfirmWriter { attempt: 2 })
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    clean(&[node]);
}

#[test]
fn pending_writer_cannot_mutate_or_confirm_without_certification() {
    for mutate in [false, true] {
        let disk = Disk::new();
        let node = open(&disk.0, 0);
        let mut actor = Actor::new(&node);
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
        let operation = if mutate {
            Operation::Mutate {
                access: access(),
                mutation: Mutation::Put,
                key: b"db/a".to_vec(),
                value: b"illegal".to_vec(),
            }
        } else {
            Operation::ConfirmWriter { attempt: 1 }
        };
        assert_eq!(
            actor.view(&view, operation).unwrap_err().code,
            ErrorCode::Invalid
        );
        published(std::slice::from_ref(&node), b"db/a", Some(b"base"));
        clean(&[node]);
    }
}

#[path = "catalog_alias_reader_tests.rs"]
mod readers;
