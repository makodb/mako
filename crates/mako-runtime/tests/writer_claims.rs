#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]
use mako_runtime::{
    client::Client,
    log::LocalLog,
    migration::{Kind, Schema, TableAccess, TableSpec},
    rpc::Network,
    storage::Store,
    wire::*,
};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use sto_core::protocol::{
    journal::Outcome,
    write_reservations::{Admission, Claim, Mode, Scope},
};

struct Fixture {
    root: PathBuf,
    log: Arc<LocalLog>,
    store: Arc<Store>,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap().keep();
        eprintln!("native writer claim fixture: {}", root.display());
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let store = Store::with_engine(
            0,
            false,
            log.clone(),
            mako_storage_rocksdb::database(root.join("data"), 0, true).unwrap(),
        )
        .unwrap();
        let schema = Schema::new(
            vec![TableSpec {
                access: TableAccess::Sql,
                id: 1,
                name: "sql".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            }],
            1,
            0,
        )
        .unwrap();
        {
            let mut worker = store.database.worker().unwrap();
            let table = store.open(&mut worker, target().access.table, 1).unwrap();
            let mut seed = worker.begin().unwrap();
            seed.put(&table.tree, b"db/a", b"base").unwrap();
            seed.commit().unwrap();
        }
        log.start_engine(
            raft_host::LocalConfig {
                initial_state: [0; 32],
                group: 77,
                directory: root.join("log"),
                create: true,
                sync_writes: true,
            },
            &store,
            schema,
            b"writer claims".to_vec(),
        )
        .unwrap();
        Self { root, log, store }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.store.shutdown();
        self.log.shutdown();
        if !std::thread::panicking() {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
fn target() -> Target {
    Target {
        owner: 0,
        log_id: 1,
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
    }
}
fn client(worker: u32) -> Client {
    Client::new(
        Arc::new(Network::default()),
        BTreeMap::new(),
        Stream { node: 0, worker },
        0,
        Duration::from_secs(5),
    )
    .unwrap()
}
fn claim(mode: Mode) -> Claim {
    Claim {
        scope: Scope::new(1, b"db/".to_vec()).unwrap(),
        mode,
    }
}

#[test]
fn a_shared_writer_preserves_private_effects_on_refused_promotion_then_can_reserve() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut right = client(1);
    let mut lw = fixture.store.database.worker().unwrap();
    let mut rw = fixture.store.database.worker().unwrap();
    let mut a = left.begin(fixture.store.clone(), &mut lw).unwrap();
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    a.capture_read_view().unwrap();
    b.capture_read_view().unwrap();
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    let id = a.id();
    a.mutate(&target(), Mutation::Put, b"db/a", b"own").unwrap();
    b.mutate(&target(), Mutation::Put, b"db/b", b"discard")
        .unwrap();
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(a.id(), id);
    assert_eq!(a.get(&target(), b"db/a").unwrap(), Some(b"own".to_vec()));
    assert_eq!(a.get(&target(), b"db/b").unwrap(), None);
    b.abort().unwrap();
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(a.id(), id);
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    b.capture_read_view().unwrap();
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(b.get(&target(), b"db/a").unwrap(), Some(b"base".to_vec()));
    b.abort().unwrap();
    a.commit().unwrap();
    let p = fixture
        .store
        .journal
        .lookup(id)
        .unwrap()
        .unwrap()
        .participant
        .unwrap();
    assert_eq!(p.writer, Some(claim(Mode::Reserved)));
    assert_eq!(p.rows.unwrap().len(), 1);
    let mut check = right.begin(fixture.store.clone(), &mut rw).unwrap();
    assert_eq!(
        check.get(&target(), b"db/a").unwrap(),
        Some(b"own".to_vec())
    );
    assert_eq!(check.get(&target(), b"db/b").unwrap(), None);
    check.abort().unwrap();
}

#[test]
fn repeated_reservation_admission_renews_participants_without_data_access() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut worker = fixture.store.database.worker().unwrap();
    let mut reserved = left.begin(fixture.store.clone(), &mut worker).unwrap();
    reserved.capture_read_view().unwrap();
    assert_eq!(
        reserved.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    // Cross the real 30-second native idle lease using reservation calls only.
    // No get, mutate, recapture or explicit heartbeat may hide missing upkeep.
    for _ in 0..7 {
        std::thread::sleep(Duration::from_secs(5));
        assert_eq!(
            reserved.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
    }
    let mut right = client(1);
    let mut other_worker = fixture.store.database.worker().unwrap();
    let mut other = right
        .begin(fixture.store.clone(), &mut other_worker)
        .unwrap();
    other.capture_read_view().unwrap();
    assert_eq!(
        other.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::WriterBusy
    );
    reserved.abort().unwrap();
    assert_eq!(
        other.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    other.abort().unwrap();
}

#[test]
fn reserved_writer_refuses_competitors_without_losing_their_original_reader() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut right = client(1);
    let mut lw = fixture.store.database.worker().unwrap();
    let mut rw = fixture.store.database.worker().unwrap();
    let mut a = left.begin(fixture.store.clone(), &mut lw).unwrap();
    a.capture_read_view().unwrap();
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    // An ordinary write request already has sufficient ownership. It must
    // preserve the reservation against both kinds of competing writer.
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    let id = b.id();
    b.capture_read_view().unwrap();
    assert_eq!(b.get(&target(), b"db/a").unwrap(), Some(b"base".to_vec()));
    for mode in [Mode::Shared, Mode::Reserved] {
        assert_eq!(
            b.admit_scoped_write(claim(mode)).unwrap(),
            Admission::WriterBusy
        );
        assert_eq!(b.get(&target(), b"db/a").unwrap(), Some(b"base".to_vec()));
    }
    a.abort().unwrap();
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    // The stronger mode must also survive in the durable participant record.
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(b.id(), id);
    b.commit().unwrap();
    let saved = fixture.store.journal.lookup(id).unwrap().unwrap();
    let participant = saved.participant.unwrap();
    assert_eq!(participant.rows, Some(vec![]));
    assert_eq!(participant.writer, Some(claim(Mode::Reserved)));
    assert_eq!(participant.outcome, Some(Outcome::Commit));
    let mut next = left.begin(fixture.store.clone(), &mut lw).unwrap();
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    next.abort().unwrap();
}

#[test]
fn shared_writers_remain_concurrent_and_their_claims_are_saved_with_rows() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut right = client(1);
    let mut lw = fixture.store.database.worker().unwrap();
    let mut rw = fixture.store.database.worker().unwrap();
    let mut a = left.begin(fixture.store.clone(), &mut lw).unwrap();
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    for tx in [&mut a, &mut b] {
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
            Admission::Admitted
        );
    }
    a.mutate(&target(), Mutation::Put, b"db/left", b"left")
        .unwrap();
    b.mutate(&target(), Mutation::Put, b"db/right", b"right")
        .unwrap();
    let id = b.id();
    a.commit().unwrap();
    // Shared admission remains sticky after an unrelated publication.
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    b.commit().unwrap();
    let p = fixture
        .store
        .journal
        .lookup(id)
        .unwrap()
        .unwrap()
        .participant
        .unwrap();
    assert_eq!(p.writer, Some(claim(Mode::Shared)));
    assert_eq!(p.rows.unwrap().len(), 1);
    let mut check = left.begin(fixture.store.clone(), &mut lw).unwrap();
    assert_eq!(
        check.get(&target(), b"db/left").unwrap(),
        Some(b"left".to_vec())
    );
    assert_eq!(
        check.get(&target(), b"db/right").unwrap(),
        Some(b"right".to_vec())
    );
    check.abort().unwrap();
}

#[test]
fn shared_writer_blocks_reserved_admission_and_a_later_publication_stales_the_reader() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut right = client(1);
    let mut lw = fixture.store.database.worker().unwrap();
    let mut rw = fixture.store.database.worker().unwrap();
    let mut a = left.begin(fixture.store.clone(), &mut lw).unwrap();
    a.capture_read_view().unwrap();
    assert_eq!(
        a.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::Admitted
    );
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    b.capture_read_view().unwrap();
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::WriterBusy
    );
    a.mutate(&target(), Mutation::Put, b"db/a", b"later")
        .unwrap();
    a.commit().unwrap();
    assert_eq!(
        b.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::SnapshotChanged
    );
    assert_eq!(b.get(&target(), b"db/a").unwrap(), Some(b"base".to_vec()));
    b.abort().unwrap();
}

#[test]
fn disjoint_prefixes_have_independent_reserved_writers_and_whole_table_overlaps_both() {
    let fixture = Fixture::new();
    let mut left = client(0);
    let mut right = client(1);
    let mut other = client(2);
    let mut lw = fixture.store.database.worker().unwrap();
    let mut rw = fixture.store.database.worker().unwrap();
    let mut ow = fixture.store.database.worker().unwrap();
    let mut a = left.begin(fixture.store.clone(), &mut lw).unwrap();
    let mut b = right.begin(fixture.store.clone(), &mut rw).unwrap();
    for (tx, prefix) in [(&mut a, b"alpha/".as_slice()), (&mut b, b"beta/")] {
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(Claim {
                scope: Scope::new(1, prefix.to_vec()).unwrap(),
                mode: Mode::Reserved
            })
            .unwrap(),
            Admission::Admitted
        );
    }
    let mut c = other.begin(fixture.store.clone(), &mut ow).unwrap();
    c.capture_read_view().unwrap();
    assert_eq!(
        c.admit_scoped_write(Claim {
            scope: Scope::new(1, vec![]).unwrap(),
            mode: Mode::Shared
        })
        .unwrap(),
        Admission::WriterBusy
    );
    c.abort().unwrap();
    a.mutate(&target(), Mutation::Put, b"alpha/key", b"a")
        .unwrap();
    b.mutate(&target(), Mutation::Put, b"beta/key", b"b")
        .unwrap();
    a.commit().unwrap();
    b.commit().unwrap();
}

#[test]
fn scoped_writer_cannot_publish_an_outside_mutation_or_add_an_overlapping_claim() {
    let fixture = Fixture::new();
    let mut caller = client(0);
    let mut worker = fixture.store.database.worker().unwrap();
    for invalid in 0..3 {
        let mut tx = caller.begin(fixture.store.clone(), &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        let error = match invalid {
            0 => tx
                .mutate(&target(), Mutation::Put, b"outside", b"bad")
                .unwrap_err(),
            1 => {
                let mut wrong = target();
                wrong.access.table.warehouse = 1;
                tx.mutate(&wrong, Mutation::Put, b"db/a", b"bad")
                    .unwrap_err()
            }
            _ => tx
                .admit_scoped_write(Claim {
                    scope: Scope::new(1, b"db/nested/".to_vec()).unwrap(),
                    mode: Mode::Reserved,
                })
                .unwrap_err(),
        };
        assert_eq!(error.code, ErrorCode::Invalid);
        tx.abort().unwrap();
    }
    let mut check = caller.begin(fixture.store.clone(), &mut worker).unwrap();
    check.capture_read_view().unwrap();
    assert_eq!(
        check.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(check.get(&target(), b"outside").unwrap(), None);
    assert_eq!(
        check.get(&target(), b"db/a").unwrap(),
        Some(b"base".to_vec())
    );
    check.abort().unwrap();
}

#[test]
fn scoped_writer_cannot_claim_another_table_outside_its_captured_view() {
    let fixture = Fixture::new();
    let mut caller = client(0);
    let mut worker = fixture.store.database.worker().unwrap();
    let mut tx = caller.begin(fixture.store.clone(), &mut worker).unwrap();
    let reserved = claim(Mode::Reserved);
    tx.capture_scoped_read_view(reserved.scope.clone()).unwrap();
    assert_eq!(
        tx.admit_scoped_write(reserved).unwrap(),
        Admission::Admitted
    );
    let other = Claim {
        scope: Scope::new(2, b"db/".to_vec()).unwrap(),
        mode: Mode::Reserved,
    };
    assert_eq!(
        tx.admit_scoped_write(other).unwrap_err().code,
        ErrorCode::Invalid
    );
    tx.abort().unwrap();
}
