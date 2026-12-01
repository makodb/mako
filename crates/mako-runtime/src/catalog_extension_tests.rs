use super::*;
use sto_core::protocol::scope_set::{Admission as ExtensionAdmission, Extension};

fn initial() -> ScopeSet {
    Scope::new(1, b"db/".to_vec()).unwrap().into()
}
fn desired() -> ScopeSet {
    ScopeSet::new(vec![
        Scope::new(1, b"db/".to_vec()).unwrap(),
        Scope::new(1, b"other/".to_vec()).unwrap(),
    ])
    .unwrap()
}

fn block_new_catalog(node: &Node) -> (Stream, u64) {
    let stream = Stream {
        node: node.store.owner,
        worker: 7,
    };
    let lease = node.open_actor(stream, crate::receiver::fresh_lease().unwrap());
    let scope = Scope::new(1, b"other/".to_vec()).unwrap();
    node.op(
        stream,
        lease,
        1,
        Action::CaptureScopedReadView {
            owner: node.store.owner,
            scope: scope.clone(),
        },
    )
    .unwrap();
    assert!(matches!(
        node.op(
            stream,
            lease,
            2,
            Action::AcquireWriter {
                owner: node.store.owner,
                claim: Claim {
                    scope: scope.clone(),
                    mode: Mode::Reserved
                }
            }
        )
        .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    assert_eq!(
        node.op(
            stream,
            lease,
            3,
            Action::ExcludeReaders {
                owner: node.store.owner,
                scope,
                source: None
            }
        )
        .unwrap(),
        Value::ReaderExclusion(reader_exclusion::Admission::Granted)
    );
    (stream, lease)
}

#[path = "catalog_extension_fault_tests.rs"]
mod faults;

fn export_generations(publish_foreign: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    let id = tx.id();
    tx.capture_catalog_read_view(initial()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let old_view = tx.export_read_view().unwrap();
    let old_connection = tx.export_connection().unwrap();
    // Publish outside the original catalog after capture. Extension must not
    // silently replace the physical base or change a previously exported view.
    if publish_foreign {
        std::thread::scope(|threads| {
            threads
                .spawn(|| {
                    let mut foreign_client =
                        nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
                    let mut foreign_worker = nodes[0].store.database.worker().unwrap();
                    let mut foreign = foreign_client
                        .begin(nodes[0].store.clone(), &mut foreign_worker)
                        .unwrap();
                    for owner in 0..2 {
                        foreign
                            .mutate(&target(owner), Mutation::Put, b"other/later", b"later")
                            .unwrap();
                    }
                    foreign.commit().unwrap();
                })
                .join()
                .unwrap()
        });
    }
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Admitted
    );
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Admitted
    );
    assert_eq!(tx.id(), id);
    let new_view = tx.export_read_view().unwrap();
    let new_connection = tx.export_connection().unwrap();
    assert!(!Arc::ptr_eq(&old_view, &new_view));
    assert!(!Arc::ptr_eq(&old_connection, &new_connection));
    assert!(Arc::ptr_eq(&new_view, &tx.export_read_view().unwrap()));
    assert!(Arc::ptr_eq(
        &new_connection,
        &tx.export_connection().unwrap()
    ));
    for owner in 0..2 {
        assert_eq!(tx.get(&target(owner), b"other/later").unwrap(), None);
        assert_eq!(nodes[owner as usize].store.writer_claims.reader_count(), 2);
    }
    assert_eq!(
        tx.admit_scoped_write(Claim {
            scope: Scope::new(1, b"other/".to_vec()).unwrap(),
            mode: Mode::Shared
        })
        .unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate(&target(owner), Mutation::Put, b"db/a", b"own")
            .unwrap();
        tx.mutate(&target(owner), Mutation::Put, b"other/own", b"own")
            .unwrap();
    }
    let outcome = if publish_foreign {
        // Reading the old absence creates a real dependency. Extension must not
        // hide its conflict with the later publication when this attempt writes.
        assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Conflict);
        Outcome::Abort
    } else {
        tx.commit().unwrap();
        Outcome::Commit
    };
    assert_eq!(old_view.outcome().unwrap(), outcome);
    assert_eq!(new_view.outcome().unwrap(), outcome);
    assert_eq!(old_connection.outcome().unwrap(), outcome);
    assert_eq!(new_connection.outcome().unwrap(), outcome);
    old_view.check().unwrap();
    new_view.check().unwrap();
    old_connection.check().unwrap();
    new_connection.check().unwrap();
    assert_eq!(
        old_view
            .get_routed(&schema(), access().table, b"other/later")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        new_view
            .get_routed(&schema(), access().table, b"other/later")
            .unwrap(),
        None
    );
    assert_eq!(
        new_view
            .get_routed(&schema(), access().table, b"other/own")
            .unwrap(),
        None
    );
    assert_eq!(
        old_view
            .get_routed(&schema(), access().table, b"db/a")
            .unwrap()
            .unwrap(),
        b"base"
    );
    drop(new_view);
    drop(new_connection);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 1);
        assert_eq!(node.store.writer_claims.connection_count(), 1);
    }
    drop(old_view);
    drop(old_connection);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
        assert_eq!(node.store.writer_claims.connection_count(), 0);
    }
}

#[test]
fn extension_preserves_original_snapshots_and_every_exported_scope_generation() {
    export_generations(true);
}
#[test]
fn extended_exports_activate_after_one_atomic_commit() {
    export_generations(false);
}

#[test]
fn extension_selects_completed_source_exemptions_only_for_original_catalogs() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut source = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    source.capture_catalog_read_view(initial()).unwrap();
    let view = source.export_read_view().unwrap();
    let connection = source.export_connection().unwrap();
    source.abort().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(initial()).unwrap();
    tx.bind_connection_source(connection.clone()).unwrap();
    tx.bind_exclusion_source(view.clone()).unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Admitted
    );
    let requests = sto_core::protocol::write_reservations::ClaimSet::new(
        desired()
            .as_slice()
            .iter()
            .map(|scope| Claim {
                scope: scope.clone(),
                mode: Mode::Reserved,
            })
            .collect(),
    )
    .unwrap();
    assert_eq!(
        tx.admit_catalog_writes(requests).unwrap(),
        Admission::Admitted
    );
    for scope in desired().as_slice() {
        assert_eq!(
            tx.exclude_catalog_connections(scope.clone()).unwrap(),
            reader_exclusion::Admission::Granted
        );
    }
    for owner in 0..2 {
        tx.mutate(&target(owner), Mutation::Put, b"db/a", b"own")
            .unwrap();
        tx.mutate(&target(owner), Mutation::Put, b"other/new", b"own")
            .unwrap();
    }
    tx.commit().unwrap();
    view.check().unwrap();
    connection.check().unwrap();
    assert_eq!(
        view.get_routed(&schema(), access().table, b"db/a")
            .unwrap()
            .unwrap(),
        b"base"
    );
    drop(view);
    drop(connection);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
        assert_eq!(node.store.writer_claims.connection_count(), 0);
    }
}

#[test]
fn later_owner_extension_capacity_restores_prior_claims_and_cached_exports() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    nodes[1].store.writer_claims.registry.lock().readers =
        reader_exclusion::Registry::new(1, crate::receiver::fresh_lease().unwrap(), 2, 8).unwrap();
    nodes[1].service.recover().unwrap();
    let origin = Origin {
        transaction: TransactionId {
            coordinator: 1,
            worker: 7,
            incarnation: 81,
            attempt: 1,
        },
        participant_lease: 91,
        term: 0,
    };
    let protection = nodes[1].store.protect().unwrap();
    let foreign = nodes[1]
        .store
        .writer_claims
        .capture_reader(
            origin,
            &Scope::new(1, b"foreign/".to_vec()).unwrap(),
            &protection,
        )
        .unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(initial()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    let view = tx.export_read_view().unwrap();
    let connection = tx.export_connection().unwrap();
    for _ in 0..3 {
        assert_eq!(
            tx.extend_catalog_scopes(desired()).unwrap(),
            ExtensionAdmission::Capacity
        );
        assert_eq!(tx.id(), id);
        assert!(Arc::ptr_eq(&view, &tx.export_read_view().unwrap()));
        assert!(Arc::ptr_eq(&connection, &tx.export_connection().unwrap()));
        assert_eq!(tx.get(&target(0), b"db/a").unwrap().unwrap(), b"base");
        assert_eq!(nodes[0].store.writer_claims.reader_count(), 1);
        assert_eq!(nodes[1].store.writer_claims.reader_count(), 2);
        for node in &nodes {
            assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
        }
    }
    drop(foreign);
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Admitted
    );
    tx.abort().unwrap();
    view.check().unwrap();
    connection.check().unwrap();
    drop(view);
    drop(connection);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}

#[test]
fn late_catalog_reader_gate_refuses_only_the_extension_and_same_attempt_can_retry() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let extra = Scope::new(1, b"other/".to_vec()).unwrap();
    let (stream, lease) = block_new_catalog(&nodes[1]);
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(initial()).unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Blocked
    );
    assert_eq!(tx.get(&target(0), b"db/a").unwrap().unwrap(), b"base");
    assert_eq!(nodes[0].store.writer_claims.reader_count(), 1);
    assert_eq!(nodes[1].store.writer_claims.reader_count(), 2);
    nodes[1].op(stream, lease, 4, Action::Abort).unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        ExtensionAdmission::Admitted
    );
    assert_eq!(
        tx.admit_scoped_write(Claim {
            scope: extra,
            mode: Mode::Shared
        })
        .unwrap(),
        Admission::Admitted
    );
    tx.mutate(&target(1), Mutation::Put, b"other/new", b"saved")
        .unwrap();
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}

#[test]
fn tentative_extension_cannot_export_or_expose_data_and_cancel_keeps_exact_old_readers() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let extension = Extension::new(initial(), desired()).unwrap();
    let stream = Stream { node: 0, worker: 2 };
    let lease = node.open_actor(stream, crate::receiver::fresh_lease().unwrap());
    node.op(
        stream,
        lease,
        1,
        Action::CaptureCatalogReadView {
            owner: 0,
            scopes: initial(),
        },
    )
    .unwrap();
    let Value::OwnedReadView(old) = node
        .op(stream, lease, 2, Action::ExportReadView { owner: 0 })
        .unwrap()
    else {
        panic!("old export")
    };
    assert_eq!(
        node.op(
            stream,
            lease,
            3,
            Action::PrepareCatalogExtension {
                owner: 0,
                extension: extension.clone()
            }
        )
        .unwrap(),
        Value::CatalogExtension(ExtensionAdmission::Admitted)
    );
    assert_eq!(node.store.writer_claims.reader_count(), 2);
    node.op(
        stream,
        lease,
        4,
        Action::CancelCatalogExtension {
            owner: 0,
            extension: extension.clone(),
        },
    )
    .unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), 1);
    assert_eq!(
        node.op(stream, lease, 5, Action::ExportReadView { owner: 0 })
            .unwrap(),
        Value::OwnedReadView(old)
    );
    node.op(
        stream,
        lease,
        6,
        Action::PrepareCatalogExtension {
            owner: 0,
            extension: extension.clone(),
        },
    )
    .unwrap();
    node.op(
        stream,
        lease,
        7,
        Action::ConfirmCatalogExtension {
            owner: 0,
            extension: extension.clone(),
        },
    )
    .unwrap();
    node.op(
        stream,
        lease,
        8,
        Action::ConfirmCatalogExtension {
            owner: 0,
            extension: extension.clone(),
        },
    )
    .unwrap();
    let Value::OwnedReadView(new) = node
        .op(stream, lease, 9, Action::ExportReadView { owner: 0 })
        .unwrap()
    else {
        panic!("new export")
    };
    assert_ne!(old, new);
    node.op(stream, lease, 10, Action::Abort).unwrap();
    let old_view = node.store.read_views.get(old).unwrap();
    let new_view = node.store.read_views.get(new).unwrap();
    let prior_scope = initial().as_slice()[0].clone();
    assert_eq!(
        old_view.completed_reader(&prior_scope).unwrap().id,
        new_view.completed_reader(&prior_scope).unwrap().id
    );
    node.store.read_views.close(old).unwrap();
    node.store.read_views.close(new).unwrap();
    drop(old_view);
    drop(new_view);
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    for action in [
        Action::ExportReadView { owner: 0 },
        Action::ExportConnectionLease { owner: 0 },
        Action::Get {
            access: access(),
            key: b"other/a".to_vec(),
        },
    ] {
        let stream = Stream { node: 0, worker: 3 };
        let lease = node.open_actor(stream, crate::receiver::fresh_lease().unwrap());
        node.op(
            stream,
            lease,
            1,
            Action::CaptureCatalogReadView {
                owner: 0,
                scopes: initial(),
            },
        )
        .unwrap();
        node.op(
            stream,
            lease,
            2,
            Action::PrepareCatalogExtension {
                owner: 0,
                extension: extension.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            node.op(stream, lease, 3, action).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}
