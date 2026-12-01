use super::*;
use crate::client::{CatalogCapture, CatalogReadView};
use sto_core::protocol::catalog_view::{Descriptor, Operation, Reply as ViewReply, MAX_VIEWS};
use sto_core::protocol::scope_set::Admission as CaptureAdmission;
#[path = "catalog_view_fault_tests.rs"]
mod faults;

fn scope() -> Scope {
    Scope::new(1, b"db/".to_vec()).unwrap()
}

#[test]
fn alias_capture_binds_the_native_table_behind_the_logical_scope() {
    let disks = [Disk::new(), Disk::new()];
    let key = TableKey {
        table: 51,
        warehouse: 0,
    };
    let engine = std::env::var("MAKO_CATALOG_RECOVERY_ENGINE").unwrap_or_else(|_| "rocksdb".into());
    let expected = match engine.as_str() {
        "rocksdb" => mako_storage_api::EngineKind::RocksDb,
        "masstree" => mako_storage_api::EngineKind::Masstree,
        _ => panic!("unknown catalog engine"),
    };
    let nodes = [
        Node::open_with_table(&disks[0].0, 0, true, engine == "masstree", key, 1),
        Node::open_with_table(&disks[1].0, 1, true, engine == "masstree", key, 1),
    ];
    for node in &nodes {
        assert_eq!(node.store.database.kind(), expected);
        assert_eq!(node.store.table(key).unwrap().log_id, 1);
    }
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    let scope = Scope::new(key.table, b"db/".to_vec()).unwrap();
    tx.capture_catalog_read_view(scope.clone().into()).unwrap();
    let id = tx.id();
    let alias = captured(tx.capture_catalog_view(scope).unwrap());
    for owner in 0..2 {
        let target = Target {
            owner,
            access: Access {
                table: key,
                route: None,
            },
            log_id: 1,
        };
        assert_eq!(
            tx.get_catalog_view(&alias, &target, b"db/a").unwrap(),
            Some(b"base".to_vec())
        );
    }
    let schema = Schema::new(
        vec![TableSpec {
            access: TableAccess::Sql,
            id: key.table,
            name: "mapped-sql".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        2,
        0,
    )
    .unwrap();
    for reverse in [false, true] {
        let rows = tx
            .scan_catalog_view_page(
                &alias,
                &schema,
                key,
                Bound::Included(b"db/".to_vec()),
                Bound::Excluded(b"db0".to_vec()),
                reverse,
            )
            .unwrap();
        assert!(!rows.is_empty());
        assert!(rows
            .iter()
            .all(|row| row.key == b"db/a" && row.value == b"base"));
    }
    assert_eq!(tx.id(), id);
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}
fn captured(result: CatalogCapture) -> CatalogReadView {
    let CatalogCapture::Ready(view) = result else {
        panic!("capture refused: {result:?}")
    };
    view
}
fn publish(nodes: &[Node], value: &[u8]) {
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
                    tx.mutate(&target(node.store.owner), Mutation::Put, b"db/a", value)
                        .unwrap();
                    for i in 0u8..70 {
                        tx.mutate(
                            &target(node.store.owner),
                            Mutation::Put,
                            &[b'd', b'b', b'/', 0, i],
                            &[i],
                        )
                        .unwrap();
                    }
                }
                tx.commit().unwrap();
            })
            .join()
            .unwrap()
    });
}

#[test]
fn alias_captures_keep_distinct_bases_under_one_original_transaction() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let id = tx.id();
    let old = captured(tx.capture_catalog_view(scope()).unwrap());
    publish(&nodes, b"later");
    let new = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_ne!(old, new);
    for owner in 0..2 {
        assert_eq!(
            tx.get(&target(owner), b"db/a").unwrap().as_deref(),
            Some(b"base".as_slice())
        );
        assert_eq!(
            tx.get_catalog_view(&old, &target(owner), b"db/a")
                .unwrap()
                .as_deref(),
            Some(b"base".as_slice())
        );
        assert_eq!(
            tx.get_catalog_view(&new, &target(owner), b"db/a")
                .unwrap()
                .as_deref(),
            Some(b"later".as_slice())
        );
    }
    let lo = Bound::Included(b"db/".to_vec());
    let hi = Bound::Excluded(b"db0".to_vec());
    for reverse in [false, true] {
        let mut lower = lo.clone();
        let mut upper = hi.clone();
        let mut rows = Vec::new();
        loop {
            let page = tx
                .scan_catalog_view_page(
                    &new,
                    &schema(),
                    access().table,
                    lower.clone(),
                    upper.clone(),
                    reverse,
                )
                .unwrap();
            if page.is_empty() {
                break;
            }
            assert!(page.len() <= 64);
            let key = page.last().unwrap().key.clone();
            rows.extend(page);
            if reverse {
                upper = Bound::Excluded(key);
            } else {
                lower = Bound::Excluded(key);
            }
        }
        assert_eq!(rows.len(), 71);
        let keys: Vec<_> = rows.iter().map(|row| row.key.clone()).collect();
        let mut expected = keys.clone();
        expected.sort();
        if reverse {
            expected.reverse();
        }
        assert_eq!(keys, expected);
    }
    assert_eq!(
        tx.scan_catalog_view_page(&old, &schema(), access().table, lo, hi, false)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(tx.id(), id);
    // Alias read dependencies must not accidentally turn this into a writer.
    assert_eq!(
        tx.mutate(&target(0), Mutation::Put, b"db/a", b"illegal")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}

#[test]
fn alias_capacity_refusal_preserves_earlier_views_modes_and_original_identity() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let old = captured(tx.capture_catalog_view(scope()).unwrap());
    let id = tx.id();
    let mut pins = Vec::new();
    loop {
        match node.store.database.capture_read_view() {
            Ok(view) => {
                pins.push(view);
                assert!(pins.len() <= MAX_VIEWS);
            }
            Err(error) => {
                assert_eq!(error.kind, mako_storage_api::ErrorKind::Capacity);
                break;
            }
        }
    }
    assert!(!pins.is_empty());
    assert_eq!(
        tx.capture_catalog_view(scope()).unwrap(),
        CatalogCapture::Capacity
    );
    assert_eq!(tx.id(), id);
    assert_eq!(
        tx.get_catalog_view(&old, &target(0), b"db/a")
            .unwrap()
            .as_deref(),
        Some(b"base".as_slice())
    );
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    pins.pop();
    captured(tx.capture_catalog_view(scope()).unwrap());
    tx.abort().unwrap();
    drop(pins);
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 0);
}

struct Actor<'a> {
    node: &'a Node,
    stream: Stream,
    lease: u64,
    sequence: u64,
}
impl<'a> Actor<'a> {
    fn new(node: &'a Node) -> Self {
        let stream = Stream {
            node: node.store.owner,
            worker: 7,
        };
        let lease = node.open_actor(stream, crate::receiver::fresh_lease().unwrap());
        let mut actor = Self {
            node,
            stream,
            lease,
            sequence: 0,
        };
        actor
            .call(Action::CaptureCatalogReadView {
                owner: node.store.owner,
                scopes: scopes(),
            })
            .unwrap();
        actor
    }
    fn call(&mut self, action: Action) -> Result<Value> {
        self.sequence += 1;
        self.node.op(self.stream, self.lease, self.sequence, action)
    }
    fn view(&mut self, view: &Descriptor, operation: Operation) -> Result<ViewReply> {
        let Value::CatalogView {
            view: actual,
            reply,
        } = self.call(Action::CatalogView {
            owner: self.node.store.owner,
            view: view.clone(),
            operation,
        })?
        else {
            panic!("view reply")
        };
        assert_eq!(actual, *view);
        Ok(reply)
    }
}

#[test]
fn repeated_alias_capture_does_not_refresh_and_canceled_serials_cannot_recur() {
    let disk = Disk::new();
    let nodes = [open(&disk.0, 0)];
    let mut actor = Actor::new(&nodes[0]);
    let view = Descriptor::new(1, scope()).unwrap();
    assert_eq!(
        actor.view(&view, Operation::Capture).unwrap(),
        ViewReply::Admission(CaptureAdmission::Admitted)
    );
    publish(&nodes, b"later");
    assert_eq!(
        actor.view(&view, Operation::Capture).unwrap(),
        ViewReply::Admission(CaptureAdmission::Admitted)
    );
    let ViewReply::Check(facts) = actor.view(&view, Operation::Check).unwrap() else {
        panic!("check")
    };
    assert!(!facts.is_current());
    assert_eq!(
        actor.view(&view, Operation::Cancel).unwrap(),
        ViewReply::Done
    );
    assert_eq!(
        actor.view(&view, Operation::Cancel).unwrap(),
        ViewReply::Done
    );
    assert_eq!(
        actor.view(&view, Operation::Capture).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(nodes[0].store.writer_claims.reader_count(), 0);
}

#[test]
fn uncertified_or_relabeled_aliases_cannot_read_confirm_or_stage() {
    for action in 0..4 {
        let disk = Disk::new();
        let node = open(&disk.0, 0);
        let mut actor = Actor::new(&node);
        let view = Descriptor::new(1, scope()).unwrap();
        actor.view(&view, Operation::Capture).unwrap();
        let result = match action {
            0 => actor
                .view(
                    &view,
                    Operation::Get {
                        access: access(),
                        key: b"db/a".to_vec(),
                    },
                )
                .map(|_| ()),
            1 => actor.view(&view, Operation::Confirm).map(|_| ()),
            2 => actor
                .view(
                    &Descriptor::new(1, Scope::new(1, b"other/".to_vec()).unwrap()).unwrap(),
                    Operation::Capture,
                )
                .map(|_| ()),
            _ => actor
                .call(Action::Stage {
                    writes: vec![Write {
                        access: access(),
                        mutation: Mutation::Put,
                        key: b"db/a".to_vec(),
                        value: b"bad".to_vec(),
                    }],
                })
                .map(|_| ()),
        };
        assert_eq!(result.unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
}

#[test]
fn confirmed_alias_authorizes_only_its_exact_catalog() {
    for scan in [false, true] {
        let disk = Disk::new();
        let node = open(&disk.0, 0);
        let mut client = node.client(0, BTreeMap::new());
        let mut worker = node.store.database.worker().unwrap();
        let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
        tx.capture_catalog_read_view(scopes()).unwrap();
        let view = captured(tx.capture_catalog_view(scope()).unwrap());
        let error = if scan {
            tx.scan_catalog_view_page(
                &view,
                &schema(),
                access().table,
                Bound::Included(b"db/".to_vec()),
                Bound::Excluded(b"other0".to_vec()),
                false,
            )
            .unwrap_err()
        } else {
            tx.get_catalog_view(&view, &target(0), b"other/a")
                .unwrap_err()
        };
        assert_eq!(error.code, ErrorCode::Invalid);
        tx.abort().unwrap();
    }
}

#[test]
fn alias_handles_cannot_cross_original_transaction_identities() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let old = captured(tx.capture_catalog_view(scope()).unwrap());
    tx.abort().unwrap();
    let mut next = client.begin(node.store.clone(), &mut worker).unwrap();
    next.capture_catalog_read_view(scopes()).unwrap();
    captured(next.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        next.get_catalog_view(&old, &target(0), b"db/a")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    next.abort().unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), 0);
}

#[path = "catalog_view_interleaving_tests.rs"]
mod interleaving;

#[path = "catalog_view_binding_tests.rs"]
mod binding;
#[path = "catalog_alias_writer_tests.rs"]
mod writers;
