use super::*;
use crate::catalog::{Facts, Limits};
use std::cell::Cell;
use std::sync::{Arc, Barrier};

type Row = (u64, Vec<u8>);
fn key(row: &Row) -> (u64, &[u8]) {
    (row.0, &row.1)
}
fn row(table: u64, key: &[u8]) -> Row {
    (table, key.to_vec())
}

#[test]
fn atomic_batches_count_exact_versions_and_keep_unrelated_scopes_current() {
    let registry = Registry::default();
    let all = registry.capture(1, b"").unwrap();
    let catalog = registry.capture(1, b"db/").unwrap();
    let table = registry.capture(2, b"db/").unwrap();
    let unrelated = registry.capture(1, b"db2/").unwrap();
    let versions = [
        row(1, b"db/a"),
        row(1, b"db/a"),
        row(1, b"other"),
        row(2, b"db/z"),
    ];
    let result = registry
        .publish_atomic(&versions, key, || Ok::<_, ()>(42))
        .unwrap();
    assert_eq!(result, 42);
    assert_eq!(all.facts().unwrap().current, 3);
    assert_eq!(catalog.facts().unwrap().current, 2);
    assert_eq!(table.facts().unwrap().current, 1);
    assert!(unrelated.facts().unwrap().is_current());
    assert!(registry
        .capture(1, b"db/")
        .unwrap()
        .facts()
        .unwrap()
        .is_current());
    // An empty effective plan represents an idempotent replay or metadata-only
    // write. The adapter still executes its batch but adds no row publication.
    let called = Cell::new(false);
    registry
        .publish_atomic(&[], key, || {
            called.set(true);
            Ok::<_, ()>(())
        })
        .unwrap();
    assert!(called.get());
    assert_eq!(catalog.facts().unwrap().current, 2);
}

#[test]
fn atomic_application_uses_existing_plan_even_when_writer_capacity_is_full() {
    let registry = Registry::new(Limits {
        writers: 1,
        writer_bytes: 12,
        ..Limits::default()
    })
    .unwrap();
    let before = registry.capture(1, b"db/").unwrap();
    let held = registry
        .writer(1, b"db/a")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    assert!(matches!(registry.writer(1, b"db/b"), Err(Error::Capacity)));
    let rows = [row(1, b"db/a"), row(1, b"db/b")];
    registry
        .publish_atomic(&rows, key, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(
        before.facts().unwrap(),
        Facts {
            captured: 0,
            current: 2,
            writers: 1
        }
    );
    let during_cleanup = registry.capture(1, b"db/").unwrap();
    assert!(!during_cleanup.facts().unwrap().is_current());
    held.complete().unwrap();
    assert!(during_cleanup.facts().unwrap().is_current());
    assert_eq!(before.facts().unwrap().current, 2);
    assert_eq!(registry.0.cleanup().writer_bytes, 0);
}

#[test]
fn native_batch_budget_is_accepted_and_oversized_plans_never_apply() {
    let registry = Registry::default();
    let before = registry.capture(1, b"db/").unwrap();
    let rows = vec![row(1, b"db/key"); MAX_BATCH_ROWS];
    registry
        .publish_atomic(&rows, key, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(before.facts().unwrap().current, MAX_BATCH_ROWS as u64);
    let too_many = vec![row(1, b"db/key"); MAX_BATCH_ROWS + 1];
    assert_eq!(
        registry.publish_atomic(&too_many, key, || -> Result<(), ()> {
            panic!("oversized batch applied")
        }),
        Err(BatchError::Registry(Error::Capacity))
    );
    assert_eq!(before.facts().unwrap().current, MAX_BATCH_ROWS as u64);
    let oversized_key = [row(1, &vec![0; crate::limits::MAX_KEY + 1])];
    assert_eq!(
        registry.publish_atomic(&oversized_key, key, || -> Result<(), ()> {
            panic!("oversized key applied")
        }),
        Err(BatchError::Registry(Error::Capacity))
    );
    registry.check().unwrap();
}

#[test]
fn exhausted_counter_refuses_before_any_effect_and_keeps_prior_facts_usable() {
    let registry = Registry::default();
    let a = registry.capture(1, b"a/").unwrap();
    let b = registry.capture(1, b"b/").unwrap();
    let held = registry
        .writer(1, b"b/key")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    registry
        .0
        .cleanup()
        .scopes
        .get_mut(&b.0.scope.id)
        .unwrap()
        .generation = u64::MAX - 1;
    assert_eq!(
        registry.publish_atomic(
            &[row(1, b"a/key"), row(1, b"b/key")],
            key,
            || -> Result<(), ()> { panic!("counter overflow reached storage") }
        ),
        Err(BatchError::Registry(Error::Capacity))
    );
    assert!(a.facts().unwrap().is_current());
    assert_eq!(b.facts().unwrap().current, u64::MAX - 1);
    held.complete().unwrap();
    registry
        .publish_atomic(&[row(1, b"b/key")], key, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(b.facts().unwrap().current, u64::MAX);
    // An unrelated catalog can still publish at the exhausted scope's limit.
    registry
        .publish_atomic(&[row(1, b"a/key")], key, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(a.facts().unwrap().current, 1);
}

#[test]
fn uncertain_batch_permanently_fences_even_unrelated_aliases() {
    let registry = Registry::default();
    let old = registry.capture(1, b"db/").unwrap();
    let other = registry.capture(1, b"other/").unwrap();
    let held = registry
        .writer(1, b"db/key")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    assert_eq!(
        registry.publish_atomic(&[row(1, b"db/key")], key, || Err::<(), _>(
            "lost native result"
        )),
        Err(BatchError::Apply("lost native result"))
    );
    for pin in [&old, &other] {
        assert_eq!(pin.facts(), Err(Error::Fenced));
    }
    held.resolve().unwrap();
    assert!(registry.0.cleanup().writers.is_empty());
    assert_eq!(registry.check(), Err(Error::Fenced));
    assert_eq!(
        registry.publish_atomic(&[], key, || -> Result<(), ()> { panic!("fenced apply") }),
        Err(BatchError::Registry(Error::Fenced))
    );
}

#[test]
fn panicking_application_cannot_reopen_pins_during_cleanup() {
    let registry = Registry::default();
    let pin = registry.capture(1, b"db/").unwrap();
    let held = registry
        .writer(1, b"db/key")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    let result = std::panic::catch_unwind(|| {
        let _ = registry.publish_atomic(&[row(1, b"db/key")], key, || -> Result<(), ()> {
            panic!("unknown native installation")
        });
    });
    assert!(result.is_err());
    assert_eq!(pin.facts(), Err(Error::Fenced));
    held.resolve().unwrap();
    assert_eq!(pin.facts(), Err(Error::Fenced));
    assert!(registry.0.cleanup().writers.is_empty());
}

#[test]
fn late_scopes_see_external_locks_until_confirmed_release() {
    let registry = Registry::default();
    let held = registry
        .writer(1, b"db/a")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    registry
        .publish_atomic(&[row(1, b"db/a")], key, || Ok::<_, ()>(()))
        .unwrap();
    // No scope existed during publication, but the original lock still owns
    // cleanup. A new capture must observe it even though its counter starts at 0.
    let pin = registry.capture(1, b"db/").unwrap();
    assert_eq!(pin.facts().unwrap().writers, 1);
    held.complete().unwrap();
    assert!(pin.facts().unwrap().is_current());
    let held = registry
        .writer(1, b"db/b")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    // An abort releases a lock without installing any row version.
    held.complete().unwrap();
    assert!(pin.facts().unwrap().is_current());
    let held = registry
        .writer(1, b"db/c")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    drop(held);
    assert_eq!(pin.facts(), Err(Error::Fenced));
}

#[test]
fn individual_writers_keep_reserved_counter_credit_across_atomic_batches() {
    let registry = Registry::default();
    let pin = registry.capture(1, b"db/").unwrap();
    let mut writer = registry.writer(1, b"db/a").unwrap();
    writer.start_install().unwrap();
    registry
        .publish_atomic(&[row(1, b"db/b")], key, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(pin.facts().unwrap().current, 1);
    writer.published().unwrap();
    writer.complete().unwrap();
    assert_eq!(
        pin.facts().unwrap(),
        Facts {
            captured: 0,
            current: 2,
            writers: 0
        }
    );
}

#[test]
fn capture_and_fact_checks_wait_for_complete_atomic_publication() {
    let registry = Registry::default();
    let before = registry.capture(1, b"db/").unwrap();
    let physical = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let start = Arc::new(Barrier::new(3));
    let capture_registry = registry.clone();
    let capture_start = start.clone();
    let capture_physical = physical.clone();
    let check_pin = before.clone();
    let check_start = start.clone();
    let check_physical = physical.clone();
    let mut children = None;
    registry
        .publish_atomic(&[row(1, b"db/key")], key, || {
            physical.store(1, std::sync::atomic::Ordering::SeqCst);
            let capture = std::thread::spawn(move || {
                capture_start.wait();
                let pin = capture_registry.capture(1, b"db/").unwrap();
                let value = capture_physical.load(std::sync::atomic::Ordering::SeqCst);
                (pin.facts().unwrap(), value)
            });
            let check = std::thread::spawn(move || {
                check_start.wait();
                (
                    check_pin.facts().unwrap(),
                    check_physical.load(std::sync::atomic::Ordering::SeqCst),
                )
            });
            start.wait();
            // Storage has changed while its catalog counter has not. Neither a new
            // pin nor an old pin check may cross this boundary yet.
            assert!(matches!(
                registry.0.state.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            children = Some((capture, check));
            Ok::<_, ()>(())
        })
        .unwrap();
    let (capture, check) = children.unwrap();
    let (facts, value) = capture.join().unwrap();
    assert!(facts.is_current());
    assert_eq!(facts.current, value);
    let (facts, value) = check.join().unwrap();
    assert!(!facts.is_current());
    assert_eq!(facts.current, value);
}
