#![cfg(mtree_native_integration)]
use masstree::{Error, NativeStatus, Runtime, RuntimeConfig};
use sto_core::clock::distributed::CommitTime;
use sto_masstree::rows::{Budget, Row, Rows, Value};

fn setup() -> (Runtime, masstree::Worker, Budget, Rows) {
    let runtime = Runtime::new(RuntimeConfig::new()).unwrap();
    let worker = runtime.attach().unwrap();
    let budget = Budget::new(1 << 20).unwrap();
    let rows = Rows::with_budget(&runtime, &worker, 32, 4096, &budget).unwrap();
    (runtime, worker, budget, rows)
}
fn publish(row: &Row, bytes: Option<&[u8]>, version: u64) {
    let mut guard = row.lock(0).unwrap();
    let mut write = guard.prepare(&Value::new(bytes).unwrap()).unwrap();
    guard
        .install(&mut write, version, CommitTime::ZERO)
        .unwrap();
    guard.release(1).unwrap();
}

#[test]
fn native_catalog_facts_exclude_other_prefixes_and_physical_tables() {
    let (runtime, worker, budget, rows) = setup();
    let other = Rows::with_budget(&runtime, &worker, 32, 4096, &budget).unwrap();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    let (b, _) = rows.resolve(&worker, b"b/key").unwrap();
    let (c, _) = other.resolve(&worker, b"a/key").unwrap();
    publish(&a, Some(b"old"), 2);
    let pin = rows.capture_catalog_pin(b"a/").unwrap();
    let physical = budget.capture().unwrap();
    assert!(pin.belongs_to(&rows));
    assert!(!pin.belongs_to(&other));
    assert_eq!(pin.prefix(), b"a/");
    publish(&b, Some(b"unrelated prefix"), 2);
    publish(&c, Some(b"unrelated table"), 2);
    assert!(pin.facts().unwrap().is_current());
    assert_eq!(
        a.read_at(&physical).unwrap().value.bytes(),
        Some(b"old".as_slice())
    );
    publish(&a, Some(b"new"), 3);
    assert!(!pin.facts().unwrap().is_current());
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(
        a.read_at(&physical).unwrap().value.bytes(),
        Some(b"old".as_slice())
    );
}

#[test]
fn late_catalog_pin_sees_preexisting_native_lock_and_installation_until_release() {
    let (_, worker, budget, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    let mut guard = a.lock(3).unwrap();
    let pin = rows.capture_catalog_pin(b"a/").unwrap();
    let physical = budget.capture().unwrap();
    assert_eq!(pin.facts().unwrap().writers, 1);
    assert!(!pin.facts().unwrap().is_current());
    // An unrelated contender must not leak its failed lock reservation.
    assert!(a.lock(4).is_err());
    assert_eq!(pin.facts().unwrap().writers, 1);
    let mut write = guard.prepare(&Value::new(Some(b"new")).unwrap()).unwrap();
    guard.install(&mut write, 2, CommitTime::ZERO).unwrap();
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(pin.facts().unwrap().writers, 1);
    assert!(matches!(
        budget.capture(),
        Err(Error::Native(NativeStatus::Busy))
    ));
    assert_eq!(a.read_at(&physical).unwrap().value.bytes(), None);
    guard.release(1).unwrap();
    assert_eq!(pin.facts().unwrap().writers, 0);
    assert!(!pin.facts().unwrap().is_current());
    assert!(rows
        .capture_catalog_pin(b"a/")
        .unwrap()
        .facts()
        .unwrap()
        .is_current());
}

#[test]
fn protocol_tickets_publish_tombstones_once_and_abort_without_generation_changes() {
    let (_, worker, budget, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a\0\xff").unwrap();
    publish(&a, Some(b"old"), 2);
    let pin = rows.capture_catalog_pin(b"a\0").unwrap();
    let physical = budget.capture().unwrap();
    let mut write = a.prepare(&Value::new(None).unwrap()).unwrap();
    let mut ticket = rows.lock_ticket(a.token(), 4).unwrap();
    rows.install_ticket(&mut ticket, &mut write, 3, CommitTime::ZERO)
        .unwrap();
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(pin.facts().unwrap().writers, 1);
    rows.release_ticket(&mut ticket, 1).unwrap();
    let after = rows.capture_catalog_pin(b"a\0").unwrap();
    let mut aborted = rows.lock_ticket(a.token(), 5).unwrap();
    rows.release_ticket(&mut aborted, 0).unwrap();
    assert!(after.facts().unwrap().is_current());
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(
        a.read_at(&physical).unwrap().value.bytes(),
        Some(b"old".as_slice())
    );
}

#[test]
fn native_installation_poisoning_invalidates_catalog_pins_even_after_lock_release() {
    let (_, worker, _, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    publish(&a, Some(b"old"), 2);
    let pin = rows.capture_catalog_pin(b"a/").unwrap();
    let mut guard = a.lock(3).unwrap();
    let mut write = guard
        .prepare(&Value::new(Some(b"rejected")).unwrap())
        .unwrap();
    assert!(guard.install(&mut write, 2, CommitTime::ZERO).is_err());
    assert!(matches!(
        pin.facts(),
        Err(Error::Native(NativeStatus::Poisoned))
    ));
    // Unlock can still succeed on a poisoned native table. It must not reopen
    // catalog markers or erase the installation failure.
    guard.release(0).unwrap();
    assert!(matches!(
        pin.facts(),
        Err(Error::Native(NativeStatus::Poisoned))
    ));
    assert!(matches!(
        a.read(None, None, false),
        Err(Error::Native(NativeStatus::Poisoned))
    ));
}

#[test]
fn abandoned_ticket_fences_all_catalogs_in_the_budget() {
    let (_, worker, budget, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    let old = rows.capture_catalog_pin(b"a/").unwrap();
    let unrelated = rows.capture_catalog_pin(b"b/").unwrap();
    let ticket = rows.lock_ticket(a.token(), 3).unwrap();
    drop(ticket);
    for pin in [&old, &unrelated] {
        assert!(matches!(
            pin.facts(),
            Err(Error::Native(NativeStatus::Poisoned))
        ));
    }
    assert!(rows.capture_catalog_pin(b"b/").is_err());
    assert!(budget.capture().is_err());
}

#[test]
fn global_publication_abandonment_also_invalidates_catalog_markers() {
    let (_, _, budget, rows) = setup();
    let pin = rows.capture_catalog_pin(b"a/").unwrap();
    let mut publication = budget.writer().unwrap();
    publication.start_install().unwrap();
    drop(publication);
    assert!(matches!(
        pin.facts(),
        Err(Error::Native(NativeStatus::Poisoned))
    ));
    assert!(rows.capture_catalog_pin(b"a/").is_err());
}

#[test]
fn catalog_pin_capacity_does_not_prevent_existing_rows_from_publishing() {
    let (_, worker, _, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    let mut pins: Vec<_> = (0..sto_core::catalog::MAX_PINS)
        .map(|_| rows.capture_catalog_pin(b"a/").unwrap())
        .collect();
    assert!(matches!(
        rows.capture_catalog_pin(b"a/"),
        Err(Error::Native(NativeStatus::OutOfMemory))
    ));
    let clone = pins[0].clone();
    publish(&a, Some(b"new"), 2);
    for pin in &pins {
        assert_eq!(pin.facts().unwrap().current, 1);
    }
    pins.pop();
    assert!(rows
        .capture_catalog_pin(b"a/")
        .unwrap()
        .facts()
        .unwrap()
        .is_current());
    assert!(!clone.facts().unwrap().is_current());
}

#[test]
fn cross_thread_publication_keeps_native_lock_facts_through_cleanup() {
    let (runtime, worker, budget, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    publish(&a, Some(b"old"), 2);
    let unrelated = rows.capture_catalog_pin(b"b/").unwrap();
    let (ready, status) = std::sync::mpsc::sync_channel(0);
    let (resume, command) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let runtime = &runtime;
        let rows = &rows;
        let writer = scope.spawn(move || {
            let worker = runtime.attach().unwrap();
            let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
            let mut guard = a.lock(7).unwrap();
            let mut write = guard.prepare(&Value::new(Some(b"new")).unwrap()).unwrap();
            ready.send(()).unwrap();
            command.recv().unwrap();
            guard.install(&mut write, 3, CommitTime::ZERO).unwrap();
            ready.send(()).unwrap();
            command.recv().unwrap();
            guard.release(1).unwrap();
        });
        status.recv().unwrap();
        let pin = rows.capture_catalog_pin(b"a/").unwrap();
        let physical = budget.capture().unwrap();
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert!(unrelated.facts().unwrap().is_current());
        resume.send(()).unwrap();
        status.recv().unwrap();
        assert_eq!(pin.facts().unwrap().current, 1);
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert!(unrelated.facts().unwrap().is_current());
        assert_eq!(
            a.read_at(&physical).unwrap().value.bytes(),
            Some(b"old".as_slice())
        );
        resume.send(()).unwrap();
        writer.join().unwrap();
        assert_eq!(pin.facts().unwrap().writers, 0);
        assert!(!pin.facts().unwrap().is_current());
    });
}

#[test]
fn dropping_an_installed_guard_never_certifies_its_catalog_or_an_unrelated_one() {
    let (_, worker, _, rows) = setup();
    let (a, _) = rows.resolve(&worker, b"a/key").unwrap();
    let pin = rows.capture_catalog_pin(b"a/").unwrap();
    let other = rows.capture_catalog_pin(b"b/").unwrap();
    let mut guard = a.lock(1).unwrap();
    let mut write = guard
        .prepare(&Value::new(Some(b"unknown")).unwrap())
        .unwrap();
    guard.install(&mut write, 2, CommitTime::ZERO).unwrap();
    assert_eq!(pin.facts().unwrap().current, 1);
    drop(guard);
    for pin in [&pin, &other] {
        assert!(matches!(
            pin.facts(),
            Err(Error::Native(NativeStatus::Poisoned))
        ));
    }
}
