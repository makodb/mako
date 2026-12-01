//! History composition over the production version policy and ordered-store contract.
use vstd::prelude::*;
use super::history_core::*;

verus! {

pub struct Payload { pub term: u32, pub value: Option<Seq<u8>> }
pub struct State { pub versions: Map<Hlc, Payload>, pub current: Option<Hlc> }

pub open spec fn wf(s: State) -> bool {
    match s.current {
        None => s.versions == Map::<Hlc, Payload>::empty(),
        Some(c) => s.versions.contains_key(c)
            && forall|t: Hlc| #[trigger] s.versions.contains_key(t) ==> le(t, c),
    }
}

pub open spec fn insert_enabled(s: State, time: Hlc, payload: Payload) -> bool {
    !s.versions.contains_key(time) || s.versions[time] == payload
}

pub open spec fn insert(s: State, time: Hlc, payload: Payload) -> State {
    State { versions: s.versions.insert(time, payload), current: match s.current {
        None => Some(time),
        Some(c) => if le(time, c) { Some(c) } else { Some(time) },
    } }
}

pub proof fn insert_preserves_current_maximum(s: State, time: Hlc, payload: Payload)
    requires wf(s), insert_enabled(s, time, payload),
    ensures wf(insert(s, time, payload)),
        forall|prior: Hlc| #[trigger] s.versions.contains_key(prior) ==>
            insert(s, time, payload).versions[prior] == s.versions[prior],
        insert(s, time, payload).versions[time] == payload,
{
    hlc_total_order();
    assert forall|prior: Hlc| #[trigger] s.versions.contains_key(prior) implies
        insert(s, time, payload).versions[prior] == s.versions[prior] by {}
    if let Some(c) = s.current {
        assert forall|t: Hlc| #[trigger] insert(s, time, payload).versions.contains_key(t)
            implies le(t, insert(s, time, payload).current->Some_0) by {
            if t != time { assert(s.versions.contains_key(t)); }
        }
    }
}

pub open spec fn selected(s: State, at: Hlc, out: Option<Hlc>) -> bool {
    match out {
        None => forall|t: Hlc| #[trigger] s.versions.contains_key(t) ==> !le(t, at),
        Some(t) => s.versions.contains_key(t) && le(t, at)
            && forall|other: Hlc| #[trigger] s.versions.contains_key(other) && le(other, at) ==> le(other, t),
    }
}

/// Fast current-row path is valid because all late inserts preserve the maximum.
pub proof fn visible_current_is_latest(s: State, at: Hlc, current: Hlc)
    requires wf(s), s.current == Some(current), le(current, at),
    ensures selected(s, at, Some(current)),
{}

/// Ordered-store contract: the reverse iterator returns the largest encoded
/// key in the prefix/bound interval, or reports that interval empty. The codec
/// adapter supplies key/payload equality and order-preserving 16-byte HLCs.
pub open spec fn reverse_first(s: State, at: Hlc, out: Option<Hlc>) -> bool {
    match out {
        None => forall|t: Hlc| #[trigger] s.versions.contains_key(t) ==> !le(t, at),
        Some(t) => s.versions.contains_key(t) && le(t, at)
            && forall|other: Hlc| #[trigger] s.versions.contains_key(other) && le(other, at)
                && other != t ==> !le(t, other),
    }
}

pub proof fn reverse_scan_is_latest(s: State, at: Hlc, out: Option<Hlc>)
    requires reverse_first(s, at, out),
    ensures selected(s, at, out),
{
    hlc_total_order();
    if let Some(t) = out {
        assert forall|other: Hlc| #[trigger] s.versions.contains_key(other) && le(other, at)
            implies le(other, t) by {}
    }
}

pub proof fn selection_unique(s: State, at: Hlc, a: Option<Hlc>, b: Option<Hlc>)
    requires selected(s, at, a), selected(s, at, b),
    ensures a == b,
{
    hlc_total_order();
    if let Some(a) = a { if let Some(b) = b {
        assert(le(a, b)); assert(le(b, a));
    } }
}

/// A tombstone is selected like any other version. It suppresses older values;
/// it is not filtered out before choosing the maximum version.
pub proof fn tombstone_suppresses_older_value(s: State, at: Hlc, deletion: Hlc, older: Hlc)
    requires selected(s, at, Some(deletion)), s.versions[deletion].value is None,
        s.versions.contains_key(older), older != deletion, le(older, deletion),
    ensures !selected(s, at, Some(older)),
{
    if selected(s, at, Some(older)) { selection_unique(s, at, Some(deletion), Some(older)); }
}

pub proof fn duplicate_replay_is_stutter(s: State, time: Hlc, payload: Payload)
    requires wf(s), s.versions.contains_key(time), s.versions[time] == payload,
    ensures insert(s, time, payload) == s,
{
    assert(s.versions.insert(time, payload) =~= s.versions);
    assert(s.current is Some);
    assert(le(time, s.current->Some_0));
}

pub proof fn late_completion_can_change_a_historical_read() -> (out: (State, State))
    ensures wf(out.0), wf(out.1),
        out.0.current == out.1.current,
        selected(out.0, (1, 25, 1), Some((1, 10, 1))),
        selected(out.1, (1, 25, 1), Some((1, 20, 1))),
{
    let old = Payload { term: 1, value: Some(seq![10u8]) };
    let new = Payload { term: 1, value: Some(seq![30u8]) };
    let late = Payload { term: 2, value: Some(seq![20u8]) };
    let before = State { versions: Map::empty().insert((1, 10, 1), old).insert((1, 30, 1), new),
        current: Some((1, 30, 1)) };
    let after = insert(before, (1, 20, 1), late);
    (before, after)
}

} // verus!
