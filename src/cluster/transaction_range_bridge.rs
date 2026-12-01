//! Connect canonical transaction pins/range guards to migration's existing
//! selected-key exclusion and source-certified transfer histories. Only proof
//! code imports the transaction core; executable sharding retains RangeLocks.
use vstd::prelude::*;
use crate::{sharding_placement as p, transaction_core::range_history as r};

verus! {

/// Every retained selected logical hold belongs to a live affine transaction
/// pin with an overlapping access. This includes predicates over absent rows;
/// enumerating stored rows alone does not establish this provider obligation.
pub open spec fn holds_covered(s: p::State, keys: Set<int>, range: r::State,
    pins: Map<int, u64>) -> bool {
    forall|t: int, key: int| s.sessions.contains_key(t) && keys.contains(key)
        && #[trigger] s.sessions[t].held.contains_key(key) ==>
        pins.contains_key(t) && range.pins.contains_key(pins[t]) && range.pins[pins[t]].holding
}

pub proof fn selected_hold_has_pin(s: p::State, keys: Set<int>, range: r::State,
    pins: Map<int, u64>, t: int, key: int)
    requires holds_covered(s, keys, range, pins), s.sessions.contains_key(t),
        keys.contains(key), s.sessions[t].held.contains_key(key),
    ensures pins.contains_key(t), range.pins.contains_key(pins[t]), range.pins[pins[t]].holding,
{}

/// The exact drained predicate consumed by capture/final/retire proofs follows
/// from the production range guard's history invariant and pin coverage.
pub proof fn io_guard_establishes_migration_exclusion(
    states: Seq<r::State>, events: Seq<r::Event>, at: int,
    s: p::State, keys: Set<int>, pins: Map<int, u64>)
    requires r::history(states, events), 0 <= at < states.len(), states[at].io,
        holds_covered(s, keys, states[at], pins),
    ensures p::drained(s, keys),
{
    r::migration_io_excludes_transaction_holds(states, events, at);
    assert forall|t: int, key: int| s.sessions.contains_key(t) && keys.contains(key)
        implies !s.sessions[t].held.contains_key(key) by {
        if s.sessions[t].held.contains_key(key) {
            selected_hold_has_pin(s, keys, states[at], pins, t, key);
            assert(states[at].pins.contains_key(pins[t]));
            assert(!states[at].pins[pins[t]].holding);
        }
    }
}

pub proof fn epoch_query_establishes_migration_exclusion(
    range: r::State, counters: Map<u64, usize>, s: p::State,
    keys: Set<int>, pins: Map<int, u64>)
    requires r::inv(range), range.active, holds_covered(s, keys, range, pins),
        forall|id: u64| #[trigger] range.pins.contains_key(id) ==>
            counters.contains_key(range.pins[id].epoch),
        forall|epoch: u64| #[trigger] counters.contains_key(epoch) ==> epoch > range.cut,
    ensures p::drained(s, keys),
{
    r::epoch_query_establishes_range_drain(range, counters);
    assert forall|t: int, key: int| s.sessions.contains_key(t) && keys.contains(key)
        implies !s.sessions[t].held.contains_key(key) by {
        if s.sessions[t].held.contains_key(key) {
            selected_hold_has_pin(s, keys, range, pins, t, key);
            assert(range.pins.contains_key(pins[t]));
            assert(range.pins[pins[t]].epoch <= range.cut);
            assert(range.pins[pins[t]].epoch > range.cut);
        }
    }
}

/// Migration is a logical stutter even when the physical owner, placement,
/// copied rows or tombstones change. Application Resolve is the only action
/// that changes writer provenance or logical payloads.
pub proof fn migration_step_preserves_application_image(c: p::Constants, s: p::State, a: p::Action)
    requires !(a is Resolve),
    ensures p::dispatch(c, s, a).logical == s.logical,
{
    match a {
        p::Action::Deliver { generation, command, owner } => {
            reveal(p::delivered);
        },
        _ => {},
    }
}

pub proof fn migration_path_preserves_application_image(
    c: p::Constants, states: Seq<p::State>, actions: Seq<p::Action>, at: int)
    requires crate::ghost_log::path(c, states, actions), 0 <= at < states.len(),
        forall|i: int| 0 <= i < actions.len() ==> !(#[trigger] actions[i] is Resolve),
    ensures states[at].logical == states[0].logical,
    decreases at,
{
    if at > 0 {
        migration_path_preserves_application_image(c, states, actions, at - 1);
        migration_step_preserves_application_image(c, states[at - 1], actions[at - 1]);
    }
}

pub proof fn certified_migration_preserves_application_image(
    c: p::Constants, before: p::State, segment: crate::ghost_log::Segment)
    requires crate::ghost_log::certificate(c, before, segment),
        forall|i: int| 0 <= i < segment.actions.len() ==> !(#[trigger] segment.actions[i] is Resolve),
    ensures crate::ghost_log::apply_writes(before, segment.writes).logical == before.logical,
{
    migration_path_preserves_application_image(c, segment.states, segment.actions,
        segment.states.len() - 1);
}

/// After publication, the existing placement invariant supplies both the exact
/// value and writer provenance at the current serving owner. No new OCC write
/// is introduced by moving that row. Old leases cannot name an active old copy.
pub proof fn admitted_read_keeps_writer_and_value(c: p::Constants, s: p::State, txn: int, key: int)
    requires p::inv(c, s), p::read(s, txn, key) is Some,
    ensures p::read(s, txn, key) == Some(s.logical[key]),
        p::read(s, txn, key)->Some_0.writer == s.logical[key].writer,
        p::read(s, txn, key)->Some_0.value == s.logical[key].value,
{
    p::lemma_read_matches_logical(c, s, txn, key);
}

} // verus!
