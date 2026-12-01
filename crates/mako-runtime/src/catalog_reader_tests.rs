use super::*;
use sto_core::protocol::{scope_set::ScopeSet, write_reservations::Scope};
#[path = "catalog_extension_tests.rs"]
mod extension;
#[path = "catalog_view_tests.rs"]
mod views;

fn open(path: &Path, owner: u32) -> Node {
    let engine = std::env::var("MAKO_CATALOG_RECOVERY_ENGINE").unwrap_or_else(|_| "rocksdb".into());
    let expected = match engine.as_str() {
        "rocksdb" => mako_storage_api::EngineKind::RocksDb,
        "masstree" => mako_storage_api::EngineKind::Masstree,
        _ => panic!("unknown catalog reader engine {engine}"),
    };
    let node = Node::open_with_engine(path, owner, true, engine == "masstree");
    assert_eq!(node.store.database.kind(), expected);
    node
}
fn scopes() -> ScopeSet {
    ScopeSet::new(
        [b"db/".as_slice(), b"other/", &[255, 255]]
            .into_iter()
            .map(|prefix| Scope::new(1, prefix.to_vec()).unwrap())
            .collect(),
    )
    .unwrap()
}
fn target(owner: u32) -> Target {
    Target {
        owner,
        access: access(),
        log_id: 1,
    }
}
fn schema() -> Arc<Schema> {
    Schema::new(
        vec![TableSpec {
            access: TableAccess::Sql,
            id: 1,
            name: "sql".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        2,
        0,
    )
    .unwrap()
}

#[test]
fn catalog_capture_retains_one_base_and_exact_exports_on_every_owner() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    let original = tx.id();
    tx.capture_catalog_read_view(scopes()).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(tx.id(), original);
    for owner in 0..2 {
        assert_eq!(
            tx.get(&target(owner), b"db/a").unwrap(),
            Some(b"base".to_vec())
        );
    }
    let view = tx.export_read_view().unwrap();
    let connection = tx.export_connection().unwrap();
    tx.abort().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 3);
        assert_eq!(node.store.writer_claims.connection_count(), 3);
    }
    let mut update = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    for owner in 0..2 {
        update
            .mutate(&target(owner), Mutation::Put, b"db/a", b"new")
            .unwrap();
        update
            .mutate(&target(owner), Mutation::Put, b"other/a", b"new")
            .unwrap();
    }
    update.commit().unwrap();
    assert_eq!(
        view.get_routed(&schema(), access().table, b"db/a").unwrap(),
        Some(b"base".to_vec())
    );
    assert_eq!(
        view.get_routed(&schema(), access().table, b"other/a")
            .unwrap(),
        None
    );
    assert_eq!(
        view.get_routed(&schema(), access().table, b"middle/a")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        view.scan_routed(
            &schema(),
            access().table,
            Bound::Included(b"db/".to_vec()),
            Bound::Excluded(b"other0".to_vec()),
            false,
            8
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    assert!(view
        .scan_routed(
            &schema(),
            access().table,
            Bound::Included(vec![255, 255]),
            Bound::Unbounded,
            false,
            8
        )
        .unwrap()
        .is_empty());
    view.check().unwrap();
    connection.check().unwrap();
    drop(view);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
    drop(connection);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.connection_count(), 0);
    }
}

#[test]
fn catalog_sources_select_the_exact_reader_and_connection_exemption() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let reader = tx.export_read_view().unwrap();
    let connection = tx.export_connection().unwrap();
    tx.abort().unwrap();
    for prefix in [b"db/".as_slice(), b"other/"] {
        let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
        tx.capture_catalog_read_view(scopes()).unwrap();
        tx.bind_exclusion_source(reader.clone()).unwrap();
        tx.bind_connection_source(connection.clone()).unwrap();
        assert_eq!(
            tx.admit_scoped_write(Claim {
                scope: Scope::new(1, prefix.to_vec()).unwrap(),
                mode: Mode::Reserved
            })
            .unwrap(),
            Admission::Admitted
        );
        assert_eq!(
            tx.exclude_connections().unwrap(),
            reader_exclusion::Admission::Granted
        );
        tx.abort().unwrap();
        assert_eq!(node.store.writer_claims.reader_count(), 3);
        assert_eq!(node.store.writer_claims.connection_count(), 3);
    }
    drop(reader);
    drop(connection);
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    assert_eq!(node.store.writer_claims.connection_count(), 0);
}

#[test]
fn catalog_capture_cannot_shrink_or_relabel_an_existing_export() {
    for changed in [
        Action::CaptureReadView { owner: 0 },
        Action::CaptureScopedReadView {
            owner: 0,
            scope: claim(Mode::Shared).scope,
        },
        Action::CaptureCatalogReadView {
            owner: 0,
            scopes: Scope::new(1, b"else/".to_vec()).unwrap().into(),
        },
    ] {
        let disk = Disk::new();
        let node = open(&disk.0, 0);
        let stream = Stream { node: 0, worker: 7 };
        let lease = node.open_actor(stream, 91);
        node.op(
            stream,
            lease,
            1,
            Action::CaptureCatalogReadView {
                owner: 0,
                scopes: scopes(),
            },
        )
        .unwrap();
        let Value::OwnedReadView(id) = node
            .op(stream, lease, 2, Action::ExportReadView { owner: 0 })
            .unwrap()
        else {
            panic!("export")
        };
        assert_eq!(
            node.op(stream, lease, 3, changed).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(node.store.writer_claims.reader_count(), 3);
        let borrowed = node.store.read_views.get(id).unwrap();
        assert!(borrowed
            .completed_reader(&Scope::new(1, b"other/".to_vec()).unwrap())
            .is_ok());
        assert!(borrowed
            .completed_reader(&Scope::new(1, b"else/".to_vec()).unwrap())
            .is_err());
        node.store.read_views.close(id).unwrap();
        assert_eq!(node.store.writer_claims.reader_count(), 3);
        drop(borrowed);
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}

#[test]
fn later_owner_catalog_capacity_failure_cleans_only_the_failed_capture() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    nodes[1].store.writer_claims.registry.lock().readers =
        reader_exclusion::Registry::new(1, crate::receiver::fresh_lease().unwrap(), 3, 8).unwrap();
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
    let old = nodes[1]
        .store
        .writer_claims
        .capture_reader(
            origin,
            &Scope::new(1, b"old/".to_vec()).unwrap(),
            &protection,
        )
        .unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    let id = tx.id();
    assert_eq!(
        tx.capture_catalog_read_view(scopes()).unwrap_err().code,
        ErrorCode::Capacity
    );
    assert_eq!(tx.id(), id);
    tx.abort().unwrap();
    assert_eq!(nodes[0].store.writer_claims.reader_count(), 0);
    assert_eq!(nodes[1].store.writer_claims.reader_count(), 1);
    old.check(&protection).unwrap();
    drop(old);
    assert_eq!(nodes[1].store.writer_claims.reader_count(), 0);
}

#[test]
fn finishing_guard_refusal_preserves_prior_readers_and_memberships() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let origin = Origin {
        transaction: TransactionId {
            coordinator: 0,
            worker: 7,
            incarnation: 81,
            attempt: 1,
        },
        participant_lease: 91,
        term: 0,
    };
    let original = ScopeSet::new(vec![
        scopes().as_slice()[0].clone(),
        scopes().as_slice()[2].clone(),
    ])
    .unwrap();
    let readers = claims
        .capture_readers(origin, &original, &protection)
        .unwrap();
    let connections = claims
        .capture_connections(origin, &readers, &protection)
        .unwrap();
    let serial = readers.guards[1].id.serial;
    let old = claims
        .registry
        .lock()
        .guards
        .insert(serial, Weak::new())
        .unwrap();
    assert_eq!(
        claims
            .capture_readers(origin, &scopes(), &protection)
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(claims.reader_count(), 2);
    claims.registry.lock().guards.insert(serial, old);
    readers.check(&protection).unwrap();
    let added = claims
        .capture_readers(origin, &scopes(), &protection)
        .unwrap();
    assert!(Arc::ptr_eq(&readers.guards[0], &added.guards[0]));
    let serial = connections[1].id.serial;
    let old = claims
        .registry
        .lock()
        .connection_guards
        .insert(serial, Weak::new())
        .unwrap();
    assert_eq!(
        claims
            .capture_connections(origin, &added, &protection)
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(claims.connection_count(), 2);
    claims.registry.lock().connection_guards.insert(serial, old);
    for connection in &connections {
        connection.check().unwrap();
    }
    drop(added);
    assert_eq!(claims.reader_count(), 2);
    drop(readers);
    drop(connections);
    assert_eq!(claims.reader_count(), 0);
    assert_eq!(claims.connection_count(), 0);
}

fn lost_capture(remote: usize) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let service = nodes[remote].service.clone();
    let once = Arc::new(AtomicBool::new(true));
    let fault = once.clone();
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let mut proxy = RpcServer::start(&nodes[remote].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) { respond(Reply::Error(Error::new(ErrorCode::Transport, "catalog cleanup unavailable"))); return; }
        let lose = matches!(&message, Message::Participant(r) if matches!(r.action, Action::CaptureCatalogReadView { .. })) && fault.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost catalog capture reply")));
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
    let id = tx.id();
    assert_eq!(
        tx.capture_catalog_read_view(scopes()).unwrap_err().code,
        ErrorCode::Transport
    );
    assert_eq!(tx.id(), id);
    assert_eq!(nodes[remote].store.writer_claims.reader_count(), 3);
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    assert!(!once.load(Ordering::Acquire));
    assert_eq!(nodes[remote].store.writer_claims.reader_count(), 3);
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
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
    proxy.shutdown();
}
#[test]
fn lost_first_catalog_capture_retains_all_claims_until_original_resolution() {
    lost_capture(0);
}
#[test]
fn lost_last_catalog_capture_retains_all_claims_until_original_resolution() {
    lost_capture(1);
}
