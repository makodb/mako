use super::*;
use sto_core::protocol::{
    scope_set::ScopeSet,
    write_reservations::{ClaimSet, Scope},
};

#[path = "catalog_writer_fault_tests.rs"]
mod faults;

fn open(path: &Path, owner: u32) -> Node {
    let engine = std::env::var("MAKO_CATALOG_RECOVERY_ENGINE").unwrap_or_else(|_| "rocksdb".into());
    let expected = match engine.as_str() {
        "rocksdb" => mako_storage_api::EngineKind::RocksDb,
        "masstree" => mako_storage_api::EngineKind::Masstree,
        _ => panic!("unknown catalog writer engine {engine}"),
    };
    let node = Node::open_with_engine(path, owner, true, engine == "masstree");
    assert_eq!(node.store.database.kind(), expected);
    node
}
fn catalog(prefix: &[u8], mode: Mode) -> Claim {
    Claim {
        scope: Scope::new(1, prefix.to_vec()).unwrap(),
        mode,
    }
}
fn scopes() -> ScopeSet {
    ScopeSet::new(
        [b"a-new/".as_slice(), b"db/", b"keep/", b"z/"]
            .into_iter()
            .map(|prefix| catalog(prefix, Mode::Shared).scope)
            .collect(),
    )
    .unwrap()
}
fn requested(entries: &[(&[u8], Mode)]) -> ClaimSet {
    ClaimSet::new(
        entries
            .iter()
            .map(|(prefix, mode)| catalog(prefix, *mode))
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
fn actor(node: &Node, worker: u32, claim: Claim) -> (Stream, u64, Acquisition) {
    let stream = Stream {
        node: node.store.owner,
        worker,
    };
    let lease = node.open_actor(stream, crate::receiver::fresh_lease().unwrap());
    node.op(
        stream,
        lease,
        1,
        Action::CaptureReadView {
            owner: node.store.owner,
        },
    )
    .unwrap();
    let Value::WriterClaim(admission) = node
        .op(
            stream,
            lease,
            2,
            Action::AcquireWriter {
                owner: node.store.owner,
                claim,
            },
        )
        .unwrap()
    else {
        panic!("claim reply")
    };
    (stream, lease, admission)
}
fn probe(node: &Node, prefix: &[u8], mode: Mode, allowed: bool) {
    let (stream, lease, admission) = actor(node, 6, catalog(prefix, mode));
    assert_eq!(
        matches!(admission, Acquisition::Granted(_)),
        allowed,
        "{prefix:?} {mode:?}"
    );
    node.op(stream, lease, 3, Action::Abort).unwrap();
}
fn saved_modes(node: &Node, id: TransactionId) -> Vec<Claim> {
    node.store
        .journal
        .lookup(id)
        .unwrap()
        .unwrap()
        .participant
        .unwrap()
        .saved_writers()
        .unwrap()
        .unwrap()
        .as_slice()
        .iter()
        .map(|writer| writer.claim().clone())
        .collect()
}

#[test]
fn mixed_catalog_modes_commit_one_prepare_per_owner() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let modes = requested(&[
        (b"db/", Mode::Shared),
        (b"keep/", Mode::Reserved),
        (b"z/", Mode::Shared),
    ]);
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(
        tx.admit_catalog_writes(modes.clone()).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    assert_eq!(
        tx.admit_catalog_writes(requested(&[(b"keep/", Mode::Shared)]))
            .unwrap(),
        Admission::Admitted
    );
    for node in &nodes {
        probe(node, b"keep/", Mode::Shared, false);
    }
    for owner in 0..2 {
        for key in [b"db/a".as_slice(), b"keep/a", b"z/a"] {
            tx.mutate(&target(owner), Mutation::Put, key, b"committed")
                .unwrap();
        }
    }
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(saved_modes(node, id), modes.as_slice());
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        let participant = node
            .store
            .journal
            .lookup(id)
            .unwrap()
            .unwrap()
            .participant
            .unwrap();
        assert_eq!(participant.rows.unwrap().len(), 3);
    }
    let mut check = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    for owner in 0..2 {
        for key in [b"db/a".as_slice(), b"keep/a", b"z/a"] {
            assert_eq!(
                check.get(&target(owner), key).unwrap(),
                Some(b"committed".to_vec())
            );
        }
    }
    check.abort().unwrap();
}

#[test]
fn late_catalog_refusal_undoes_new_acquisitions_and_promotions_only() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let (blocker, lease, admission) = actor(&nodes[1], 7, catalog(b"z/", Mode::Shared));
    assert!(matches!(admission, Acquisition::Granted(_)));
    let prior = requested(&[(b"db/", Mode::Shared), (b"keep/", Mode::Reserved)]);
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(
        tx.admit_catalog_writes(prior.clone()).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    assert_eq!(
        tx.admit_catalog_writes(requested(&[
            (b"a-new/", Mode::Reserved),
            (b"db/", Mode::Reserved),
            (b"keep/", Mode::Shared),
            (b"z/", Mode::Reserved)
        ]))
        .unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(tx.id(), id);
    for (index, node) in nodes.iter().enumerate() {
        assert_eq!(
            node.store.writer_claims.registry.lock().writers.len(),
            2 + index
        );
        probe(node, b"db/", Mode::Shared, true);
        probe(node, b"db/", Mode::Reserved, false);
        probe(node, b"keep/", Mode::Shared, false);
        probe(node, b"a-new/", Mode::Reserved, true);
    }
    probe(&nodes[0], b"z/", Mode::Reserved, true);
    for owner in 0..2 {
        assert_eq!(
            tx.get(&target(owner), b"db/a").unwrap(),
            Some(b"base".to_vec())
        );
        tx.mutate(&target(owner), Mutation::Put, b"db/a", b"later")
            .unwrap();
    }
    nodes[1].op(blocker, lease, 3, Action::Abort).unwrap();
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(saved_modes(node, id), prior.as_slice());
    }
}

fn multi_promotion(retry: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let (blocker, lease, admission) = actor(&nodes[1], 7, catalog(b"z/", Mode::Shared));
    assert!(matches!(admission, Acquisition::Granted(_)));
    let prior = requested(&[
        (b"db/", Mode::Shared),
        (b"keep/", Mode::Reserved),
        (b"z/", Mode::Shared),
    ]);
    let stronger = requested(&[
        (b"db/", Mode::Reserved),
        (b"keep/", Mode::Reserved),
        (b"z/", Mode::Reserved),
    ]);
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(
        tx.admit_catalog_writes(prior.clone()).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    for owner in 0..2 {
        for key in [b"db/a".as_slice(), b"z/a"] {
            tx.mutate(&target(owner), Mutation::Put, key, b"private")
                .unwrap();
        }
    }
    assert_eq!(
        tx.admit_catalog_writes(stronger.clone()).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(tx.id(), id);
    for node in &nodes {
        probe(node, b"db/", Mode::Shared, true);
        probe(node, b"z/", Mode::Shared, true);
        probe(node, b"keep/", Mode::Shared, false);
    }
    for owner in 0..2 {
        for key in [b"db/a".as_slice(), b"z/a"] {
            assert_eq!(
                tx.get(&target(owner), key).unwrap(),
                Some(b"private".to_vec())
            );
        }
    }
    nodes[1].op(blocker, lease, 3, Action::Abort).unwrap();
    if retry {
        assert_eq!(
            tx.admit_catalog_writes(stronger.clone()).unwrap(),
            Admission::Admitted
        );
    }
    assert_eq!(tx.id(), id);
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(
            saved_modes(node, id),
            if retry {
                stronger.as_slice()
            } else {
                prior.as_slice()
            }
        );
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    let mut check = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    for owner in 0..2 {
        for key in [b"db/a".as_slice(), b"z/a"] {
            assert_eq!(
                check.get(&target(owner), key).unwrap(),
                Some(b"private".to_vec())
            );
        }
    }
    check.abort().unwrap();
}
#[test]
fn multi_promotion_refusal_can_commit_original_modes_and_private_rows() {
    multi_promotion(false);
}
#[test]
fn multi_promotion_refusal_can_retry_without_replacing_private_rows() {
    multi_promotion(true);
}

#[test]
fn later_catalog_capacity_preserves_the_preexisting_reserved_writer() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    nodes[1].store.writer_claims.registry.lock().writers =
        Registry::new(1, crate::receiver::fresh_lease().unwrap(), 2).unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let prior = catalog(b"keep/", Mode::Reserved);
    assert_eq!(
        tx.admit_scoped_write(prior.clone()).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    assert_eq!(
        tx.admit_catalog_writes(requested(&[
            (b"a-new/", Mode::Reserved),
            (b"z/", Mode::Reserved)
        ]))
        .unwrap(),
        Admission::Capacity
    );
    assert_eq!(tx.id(), id);
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
        probe(node, b"keep/", Mode::Shared, false);
        probe(node, b"a-new/", Mode::Reserved, true);
    }
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(saved_modes(node, id), vec![prior.clone()]);
    }
}

#[test]
fn mixed_catalog_exclusion_flags_are_selected_and_prepared_independently() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut source = client.begin(node.store.clone(), &mut worker).unwrap();
    source.capture_catalog_read_view(scopes()).unwrap();
    let reader = source.export_read_view().unwrap();
    let connection = source.export_connection().unwrap();
    source.abort().unwrap();
    let modes = requested(&[
        (b"db/", Mode::Shared),
        (b"keep/", Mode::Reserved),
        (b"z/", Mode::Reserved),
    ]);
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    tx.bind_exclusion_source(reader.clone()).unwrap();
    tx.bind_connection_source(connection.clone()).unwrap();
    assert_eq!(
        tx.admit_catalog_writes(modes.clone()).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    assert_eq!(
        tx.exclude_catalog_readers(catalog(b"keep/", Mode::Reserved).scope)
            .unwrap(),
        reader_exclusion::Admission::Granted
    );
    assert_eq!(
        tx.exclude_catalog_connections(catalog(b"z/", Mode::Reserved).scope)
            .unwrap(),
        reader_exclusion::Admission::Granted
    );
    assert_eq!(
        tx.exclude_catalog_readers(catalog(b"keep/", Mode::Reserved).scope)
            .unwrap(),
        reader_exclusion::Admission::Granted
    );
    for key in [b"db/a".as_slice(), b"keep/a", b"z/a"] {
        tx.mutate(&target(0), Mutation::Put, key, b"saved").unwrap();
    }
    tx.commit().unwrap();
    let participant = node
        .store
        .journal
        .lookup(id)
        .unwrap()
        .unwrap()
        .participant
        .unwrap();
    let writers = participant.saved_writers().unwrap().unwrap();
    assert_eq!(saved_modes(&node, id), modes.as_slice());
    for writer in writers.as_slice() {
        let prefix = writer.claim().scope.prefix();
        assert_eq!(writer.excludes_readers(), prefix != b"db/");
        assert_eq!(writer.excludes_connections(), prefix == b"z/");
    }
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    assert_eq!(
        node.store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        0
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
    assert_eq!(node.store.writer_claims.reader_count(), 4);
    assert_eq!(node.store.writer_claims.connection_count(), 4);
    reader.check().unwrap();
    connection.check().unwrap();
    drop(reader);
    drop(connection);
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    assert_eq!(node.store.writer_claims.connection_count(), 0);
}
