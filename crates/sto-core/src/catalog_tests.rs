use super::*;

#[test]
fn owner_facts_are_scoped_and_include_writers_predating_capture() {
    let registry = Registry::default();
    let own = crate::OwnerId::new(0).unwrap();
    let other = crate::OwnerId::new(1).unwrap();
    let mut writers = vec![
        registry.writer_for_owner(1, b"a/key", own).unwrap(),
        registry.writer_for_owner(1, b"a/deep/key", own).unwrap(),
        registry.writer_for_owner(1, b"a/foreign", other).unwrap(),
        registry.writer(1, b"a/untagged").unwrap(),
        registry.writer_for_owner(1, b"b/key", own).unwrap(),
        registry.writer_for_owner(2, b"a/key", own).unwrap(),
    ];
    let pin = registry.capture(1, b"a/").unwrap();
    let narrow = registry.capture(1, b"a/deep/").unwrap();
    let facts = pin.facts_for_owner(own).unwrap();
    assert_eq!(facts.publication, pin.facts().unwrap());
    assert_eq!((facts.publication.writers, facts.owned_writers), (4, 2));
    assert_eq!(pin.facts_for_owner(other).unwrap().owned_writers, 1);
    assert_eq!(narrow.facts_for_owner(own).unwrap().owned_writers, 1);
    assert_eq!(narrow.facts_for_owner(other).unwrap().owned_writers, 0);
    for writer in &mut writers {
        publish(writer);
    }
    let facts = pin.facts_for_owner(own).unwrap();
    assert_eq!(
        (
            facts.publication.current,
            facts.publication.writers,
            facts.owned_writers
        ),
        (4, 4, 2)
    );
    assert!(!facts.publication.is_current());
    for writer in writers {
        writer.complete().unwrap();
    }
    let facts = pin.facts_for_owner(own).unwrap();
    assert_eq!(
        (
            facts.publication.current,
            facts.publication.writers,
            facts.owned_writers
        ),
        (4, 0, 0)
    );
    assert!(!facts.publication.is_current());
}

#[test]
fn owner_facts_keep_untagged_and_external_writers_visible_through_cleanup() {
    let registry = Registry::default();
    let owner = crate::OwnerId::new(crate::OwnerId::MAX_VALUE).unwrap();
    let pin = registry.capture(1, b"").unwrap();
    let owned = registry
        .writer_for_owner(1, b"a", owner)
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    let untagged = registry
        .writer(1, b"b")
        .unwrap()
        .retain_for_atomic_batch()
        .unwrap();
    let facts = pin.facts_for_owner(owner).unwrap();
    assert_eq!((facts.publication.writers, facts.owned_writers), (2, 1));
    registry
        .publish_atomic(
            &[(1, b"a".as_slice()), (1, b"b".as_slice())],
            |(table, key)| (*table, *key),
            || Ok::<_, ()>(()),
        )
        .unwrap();
    let facts = pin.facts_for_owner(owner).unwrap();
    assert_eq!(
        (
            facts.publication.current,
            facts.publication.writers,
            facts.owned_writers
        ),
        (2, 2, 1)
    );
    owned.complete().unwrap();
    let facts = pin.facts_for_owner(owner).unwrap();
    assert_eq!((facts.publication.writers, facts.owned_writers), (1, 0));
    untagged.complete().unwrap();
    assert_eq!(pin.facts_for_owner(owner).unwrap().publication.writers, 0);
}

#[test]
fn cancelled_owner_reservations_return_capacity_without_publishing() {
    let registry = small();
    let own = crate::OwnerId::new(0).unwrap();
    let pin = registry.capture(1, b"a/").unwrap();
    for _ in 0..100 {
        let a = registry.writer_for_owner(1, b"a/a", own).unwrap();
        let b = registry.writer_for_owner(1, b"a/b", own).unwrap();
        let c = registry.writer(1, b"a/c").unwrap();
        assert!(matches!(
            registry.writer_for_owner(1, b"a/d", own),
            Err(Error::Capacity)
        ));
        assert_eq!(pin.facts_for_owner(own).unwrap().owned_writers, 2);
        drop(a);
        b.cancel().unwrap();
        drop(c);
        assert_eq!(
            pin.facts_for_owner(own).unwrap(),
            OwnerFacts {
                publication: Facts {
                    captured: 0,
                    current: 0,
                    writers: 0
                },
                owned_writers: 0,
            }
        );
    }
}

#[test]
fn uncertain_owned_installation_fences_all_fact_readers() {
    let registry = Registry::default();
    let owner = crate::OwnerId::new(7).unwrap();
    let pin = registry.capture(1, b"a/").unwrap();
    let other = registry.capture(1, b"b/").unwrap();
    let mut writer = registry.writer_for_owner(1, b"a/key", owner).unwrap();
    writer.start_install().unwrap();
    drop(writer);
    for view in [pin, other] {
        assert_eq!(view.facts(), Err(Error::Fenced));
        assert_eq!(view.facts_for_owner(owner), Err(Error::Fenced));
    }
}

#[test]
fn prefix_ranges_enforce_authority_even_for_empty_requests() {
    use Bound::*;
    assert!(contains_range(b"", Unbounded, Unbounded));
    assert!(contains_range(b"db/", Included(b"db/"), Excluded(b"db0")));
    assert!(contains_range(b"db/", Excluded(b"db/z"), Included(b"db/a")));
    for (lower, upper) in [
        (Unbounded, Excluded(b"db0".as_slice())),
        (Included(b"db/".as_slice()), Unbounded),
        (Included(b"db/".as_slice()), Included(b"db0".as_slice())),
        (Included(b"db/".as_slice()), Excluded(b"db0\0".as_slice())),
        (Excluded(b"db0".as_slice()), Excluded(b"db0".as_slice())),
    ] {
        assert!(!contains_range(b"db/", lower, upper));
    }
    assert!(contains_range(
        b"\0\xff",
        Included(b"\0\xff"),
        Excluded(b"\x01")
    ));
    assert!(!contains_range(b"\0\xff", Included(b"\0\xff"), Unbounded));
    assert!(contains_range(
        b"\xff\xff",
        Included(b"\xff\xff"),
        Unbounded
    ));
    assert!(!contains_range(b"\xff\xff", Included(b"\xff"), Unbounded));
}

#[test]
fn accepted_prefix_ranges_never_include_a_key_outside_the_scope() {
    use Bound::*;
    let mut keys = vec![Vec::new()];
    for a in [0, 1, 2, 254, 255] {
        keys.push(vec![a]);
        for b in [0, 1, 2, 254, 255] {
            keys.push(vec![a, b]);
        }
    }
    let mut bounds = vec![Unbounded];
    for key in &keys {
        bounds.extend([Included(key.as_slice()), Excluded(key.as_slice())]);
    }
    for prefix in &keys {
        for &lower in &bounds {
            for &upper in &bounds {
                if !contains_range(prefix, lower, upper) {
                    continue;
                }
                for key in &keys {
                    let in_lower = match lower {
                        Unbounded => true,
                        Included(value) => key.as_slice() >= value,
                        Excluded(value) => key.as_slice() > value,
                    };
                    let in_upper = match upper {
                        Unbounded => true,
                        Included(value) => key.as_slice() <= value,
                        Excluded(value) => key.as_slice() < value,
                    };
                    assert!(!in_lower || !in_upper || key.starts_with(prefix));
                }
            }
        }
    }
}

fn publish(writer: &mut Writer) {
    writer.start_install().unwrap();
    writer.published().unwrap();
}
fn small() -> Registry {
    Registry::new(Limits {
        scopes: 2,
        pins: MAX_PINS,
        scope_bytes: 64,
        writers: 3,
        writer_bytes: 64,
    })
    .unwrap()
}

#[test]
fn exact_scopes_share_counters_but_preserve_independent_capture_times() {
    let registry = Registry::default();
    let old = registry.capture(1, b"db/").unwrap();
    let alias = registry.capture(1, b"db/").unwrap();
    let subtree = registry.capture(1, b"db/tree/").unwrap();
    let other = registry.capture(1, b"other/").unwrap();
    let table = registry.capture(2, b"db/").unwrap();
    assert!(old.same_scope(&alias));
    assert!(!old.same_scope(&subtree));
    assert!(old.belongs_to(&registry));
    assert!(!old.belongs_to(&Registry::default()));
    assert_eq!(old.table(), 1);
    assert_eq!(old.prefix(), b"db/");
    let mut writer = registry.writer(1, b"db/tree/a").unwrap();
    for pin in [&old, &alias, &subtree] {
        assert_eq!(pin.facts().unwrap().writers, 1);
    }
    publish(&mut writer);
    let pending = registry.capture(1, b"db/").unwrap();
    assert_eq!(
        pending.facts().unwrap(),
        Facts {
            captured: 1,
            current: 1,
            writers: 1
        }
    );
    writer.complete().unwrap();
    for pin in [&old, &alias, &subtree] {
        assert_eq!(
            pin.facts().unwrap(),
            Facts {
                captured: 0,
                current: 1,
                writers: 0
            }
        );
    }
    assert!(pending.facts().unwrap().is_current());
    assert!(other.facts().unwrap().is_current());
    assert!(table.facts().unwrap().is_current());
}

#[test]
fn registration_accounts_for_writers_that_predate_the_scope() {
    for installed in [false, true] {
        let registry = Registry::default();
        let mut writer = registry.writer(7, b"a\0\xff").unwrap();
        writer.start_install().unwrap();
        if installed {
            writer.published().unwrap();
        }
        let pin = registry.capture(7, b"a\0").unwrap();
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert!(!pin.facts().unwrap().is_current());
        if !installed {
            writer.published().unwrap();
        }
        writer.complete().unwrap();
        assert_eq!(pin.facts().unwrap().is_current(), installed);
    }
}

#[test]
fn every_prefix_and_table_boundary_excludes_unrelated_publications() {
    let registry = Registry::default();
    let all = registry.capture(1, b"").unwrap();
    let binary = registry.capture(1, &[255, 255]).unwrap();
    let other_table = registry.capture(2, b"").unwrap();
    for (table, key, expected_all, expected_binary) in [
        (1, vec![], 1, 0),
        (1, vec![255], 2, 0),
        (1, vec![255, 255], 3, 1),
        (1, vec![255, 255, 0], 4, 2),
        (1, vec![255, 254, 255], 5, 2),
        (2, vec![255, 255], 5, 2),
    ] {
        let mut writer = registry.writer(table, &key).unwrap();
        publish(&mut writer);
        writer.complete().unwrap();
        assert_eq!(all.facts().unwrap().current, expected_all);
        assert_eq!(binary.facts().unwrap().current, expected_binary);
    }
    assert_eq!(other_table.facts().unwrap().current, 1);
}

#[test]
fn canceled_locks_do_not_publish_or_leave_a_writer_behind() {
    let registry = Registry::default();
    let before = registry.capture(1, b"db/").unwrap();
    let a = registry.writer(1, b"db/a").unwrap();
    let b = registry.writer(1, b"db/b").unwrap();
    assert_eq!(before.facts().unwrap().writers, 2);
    a.cancel().unwrap();
    drop(b);
    assert_eq!(
        before.facts().unwrap(),
        Facts {
            captured: 0,
            current: 0,
            writers: 0
        }
    );
    assert_eq!(registry.0.cleanup().writer_bytes, 0);
}

#[test]
fn scope_capacity_keeps_prior_pins_and_late_writers_owned() {
    let registry = small();
    let first = registry.capture(1, b"a/").unwrap();
    let alias = first.clone();
    let independent = registry.capture(1, b"a/").unwrap();
    let second = registry.capture(1, b"b/").unwrap();
    assert!(matches!(registry.capture(1, b"c/"), Err(Error::Capacity)));
    let mut writer = registry.writer(1, b"a/key").unwrap();
    drop(first);
    drop(independent);
    assert!(matches!(registry.capture(1, b"c/"), Err(Error::Capacity)));
    drop(alias);
    // Removing the last pin must not erase the still-active physical writer.
    let recaptured = registry.capture(1, b"a/").unwrap();
    assert_eq!(recaptured.facts().unwrap().writers, 1);
    publish(&mut writer);
    writer.complete().unwrap();
    assert!(!recaptured.facts().unwrap().is_current());
    assert!(second.facts().unwrap().is_current());
    drop(recaptured);
    drop(second);
    let state = registry.0.cleanup();
    assert!(state.scopes.is_empty());
    assert!(state.writers.is_empty());
    assert_eq!(state.scope_bytes, 0);
    assert_eq!(state.writer_bytes, 0);
}

#[test]
fn byte_and_entry_budgets_refuse_atomically_and_recover_after_cleanup() {
    let registry = Registry::new(Limits {
        scopes: 2,
        pins: MAX_PINS,
        scope_bytes: 12,
        writers: 1,
        writer_bytes: 12,
    })
    .unwrap();
    let pin = registry.capture(1, b"four").unwrap();
    assert!(matches!(registry.capture(2, b""), Err(Error::Capacity)));
    let writer = registry.writer(1, b"four").unwrap();
    assert!(matches!(registry.writer(1, b""), Err(Error::Capacity)));
    assert_eq!(pin.facts().unwrap().writers, 1);
    writer.cancel().unwrap();
    assert!(matches!(
        registry.writer(1, b"longer"),
        Err(Error::Capacity)
    ));
    assert!(pin.facts().unwrap().is_current());
    drop(pin);
    let replacement = registry.capture(2, b"").unwrap();
    assert!(replacement.facts().unwrap().is_current());
    assert!(matches!(
        Registry::new(Limits {
            scopes: 0,
            ..Limits::default()
        }),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Registry::new(Limits {
            writers: MAX_WRITERS + 1,
            ..Limits::default()
        }),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        registry.capture(1, &vec![0; crate::limits::MAX_KEY + 1]),
        Err(Error::Capacity)
    ));
    assert!(matches!(
        registry.writer(1, &vec![0; crate::limits::MAX_KEY + 1]),
        Err(Error::Capacity)
    ));
    assert!(replacement.facts().unwrap().is_current());
}

#[test]
fn installation_or_cleanup_uncertainty_permanently_fences_every_pin() {
    for published in [false, true] {
        let registry = Registry::default();
        let old = registry.capture(1, b"db/").unwrap();
        let unrelated = registry.capture(2, b"").unwrap();
        let mut writer = registry.writer(1, b"db/a").unwrap();
        writer.start_install().unwrap();
        if published {
            writer.published().unwrap();
        }
        drop(writer);
        assert_eq!(old.facts(), Err(Error::Fenced));
        assert_eq!(unrelated.facts(), Err(Error::Fenced));
        assert_eq!(registry.check(), Err(Error::Fenced));
        assert!(matches!(registry.capture(1, b"db/"), Err(Error::Fenced)));
        assert!(matches!(registry.writer(2, b"next"), Err(Error::Fenced)));
        assert_eq!(registry.0.cleanup().writers.len(), 1);
        drop(old);
        drop(unrelated);
        assert_eq!(registry.check(), Err(Error::Fenced));
    }
}

#[test]
fn explicit_resolution_releases_metadata_without_reactivating_fenced_views() {
    for installing in [false, true] {
        let registry = Registry::default();
        let pin = registry.capture(1, b"a").unwrap();
        let mut writer = registry.writer(1, b"a").unwrap();
        if installing {
            writer.start_install().unwrap();
        }
        registry.fence();
        assert_eq!(writer.published(), Err(Error::Fenced));
        writer.resolve().unwrap();
        assert_eq!(pin.facts(), Err(Error::Fenced));
        let state = registry.0.cleanup();
        assert!(state.writers.is_empty());
        assert_eq!(state.writer_bytes, 0);
    }
}

#[test]
fn phase_misuse_cannot_erase_an_unconfirmed_installation_or_double_publish() {
    let registry = Registry::default();
    let pin = registry.capture(1, b"").unwrap();
    let mut writer = registry.writer(1, b"a").unwrap();
    assert_eq!(writer.published(), Err(Error::Invalid));
    writer.start_install().unwrap();
    writer.start_install().unwrap();
    writer.published().unwrap();
    assert_eq!(writer.published(), Err(Error::Invalid));
    assert_eq!(writer.start_install(), Err(Error::Invalid));
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(writer.cancel(), Err(Error::Invalid));
    assert_eq!(pin.facts(), Err(Error::Fenced));
    let registry = Registry::default();
    let mut writer = registry.writer(1, b"a").unwrap();
    writer.start_install().unwrap();
    assert_eq!(writer.complete(), Err(Error::Invalid));
    assert_eq!(registry.check(), Err(Error::Fenced));
}

#[test]
fn counter_and_identity_exhaustion_cannot_wrap_or_partially_register() {
    let registry = Registry::default();
    let pin = registry.capture(1, b"a").unwrap();
    registry
        .0
        .cleanup()
        .scopes
        .get_mut(&pin.0.scope.id)
        .unwrap()
        .generation = u64::MAX - 1;
    let mut first = registry.writer(1, b"a").unwrap();
    assert!(matches!(registry.writer(1, b"a2"), Err(Error::Capacity)));
    assert_eq!(pin.facts().unwrap().writers, 1);
    publish(&mut first);
    first.complete().unwrap();
    assert_eq!(pin.facts().unwrap().current, u64::MAX);
    assert!(matches!(registry.writer(1, b"a"), Err(Error::Capacity)));
    let current = registry.capture(1, b"a").unwrap();
    assert!(current.facts().unwrap().is_current());
    registry.0.cleanup().serial = u64::MAX;
    assert!(matches!(registry.capture(1, b"b"), Err(Error::Capacity)));
    assert!(matches!(registry.writer(1, b"b"), Err(Error::Capacity)));
    assert!(registry.capture(1, b"a").unwrap().same_scope(&pin));
    assert_eq!(registry.0.cleanup().writer_bytes, 0);
}

#[test]
fn cross_thread_capture_sees_a_preexisting_writer_until_physical_completion() {
    use std::sync::mpsc;
    let registry = Registry::default();
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel();
    std::thread::scope(|threads| {
        let shared = registry.clone();
        let writer = threads.spawn(move || {
            let mut writer = shared.writer(3, b"db/a").unwrap();
            writer.start_install().unwrap();
            started.send(()).unwrap();
            wait_release.recv().unwrap();
            publish(&mut writer);
            writer.complete().unwrap();
        });
        wait_started.recv().unwrap();
        let pin = registry.capture(3, b"db/").unwrap();
        let unrelated = registry.capture(3, b"other/").unwrap();
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert!(unrelated.facts().unwrap().is_current());
        release.send(()).unwrap();
        writer.join().unwrap();
        assert_eq!(
            pin.facts().unwrap(),
            Facts {
                captured: 0,
                current: 1,
                writers: 0
            }
        );
        assert!(unrelated.facts().unwrap().is_current());
    });
}

#[test]
fn mutex_poisoning_never_reopens_authority_during_cleanup() {
    let registry = Registry::default();
    let pin = registry.capture(1, b"").unwrap();
    let writer = registry.writer(1, b"a").unwrap();
    let shared = registry.clone();
    assert!(std::thread::spawn(move || {
        let _held = shared.0.state.lock().unwrap();
        panic!("poison catalog metadata");
    })
    .join()
    .is_err());
    assert_eq!(pin.facts(), Err(Error::Fenced));
    writer.resolve().unwrap();
    drop(pin);
    assert!(registry.0.cleanup().scopes.is_empty());
    assert_eq!(registry.check(), Err(Error::Fenced));
}

// Enumerate native registration/start/apply/publish/cleanup against separately
// timed logical-pin and physical-snapshot capture. A successful certification
// must never expose an omitted insertion, a deleted row or a mixed prefix.
#[test]
fn exhaustive_capture_and_publication_interleavings_certify_only_matching_physical_cuts() {
    fn visit(order: &mut Vec<usize>, remaining: [usize; 3], run: &mut impl FnMut(&[usize])) {
        if remaining == [0, 0, 0] {
            run(order);
            return;
        }
        for actor in 0..3 {
            if remaining[actor] == 0 {
                continue;
            }
            let mut rest = remaining;
            rest[actor] -= 1;
            order.push(actor);
            visit(order, rest, run);
            order.pop();
        }
    }
    let mut schedules = 0;
    for (other_table, other_key) in [(1, b"db/b".as_slice()), (1, b"other/b"), (2, b"db/b")] {
        visit(&mut Vec::new(), [5, 5, 3], &mut |order| {
            let registry = Registry::default();
            let keys = [(1, b"db/a".as_slice()), (other_table, other_key)];
            let matching = [true, other_table == 1 && other_key.starts_with(b"db/")];
            let mut physical = [false, true]; // insertion and tombstone publication
            let mut writers: [Option<Writer>; 2] = [None, None];
            let mut pin = None;
            let mut cut = None;
            let mut step = [0; 3];
            for &actor in order {
                let operation = step[actor];
                step[actor] += 1;
                if actor < 2 {
                    match operation {
                        0 => {
                            writers[actor] =
                                Some(registry.writer(keys[actor].0, keys[actor].1).unwrap())
                        }
                        1 => writers[actor].as_mut().unwrap().start_install().unwrap(),
                        2 => physical[actor] = actor == 0,
                        3 => writers[actor].as_mut().unwrap().published().unwrap(),
                        4 => writers[actor].take().unwrap().complete().unwrap(),
                        _ => unreachable!(),
                    }
                } else {
                    match operation {
                        0 => pin = Some(registry.capture(1, b"db/").unwrap()),
                        1 => cut = Some(physical),
                        2 => {
                            if pin.as_ref().unwrap().facts().unwrap().is_current() {
                                for row in 0..2 {
                                    if matching[row] {
                                        assert_eq!(
                                            cut.unwrap()[row],
                                            physical[row],
                                            "order {order:?}"
                                        );
                                    }
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            schedules += 1;
        });
    }
    assert_eq!(schedules, 216_216);
}

#[test]
fn independent_captures_spend_pin_capacity_while_clones_share_their_marker() {
    let registry = Registry::new(Limits {
        scopes: 1,
        pins: 2,
        ..Limits::default()
    })
    .unwrap();
    let first = registry.capture(1, b"db/").unwrap();
    let clone = first.clone();
    let second = registry.capture(1, b"db/").unwrap();
    assert!(matches!(registry.capture(1, b"db/"), Err(Error::Capacity)));
    assert_eq!(registry.0.cleanup().pins, 2);
    drop(first);
    assert!(matches!(registry.capture(1, b"db/"), Err(Error::Capacity)));
    drop(second);
    let next = registry.capture(1, b"db/").unwrap();
    assert!(next.same_scope(&clone));
    drop(next);
    drop(clone);
    let state = registry.0.cleanup();
    assert_eq!(state.pins, 0);
    assert!(state.scopes.is_empty());
}
