//! History composition over the production version policy and ordered-store contract.
use super::history_core::*;
use vstd::prelude::*;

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

/// At the latest timestamp the selected version is the head of the row.
pub proof fn visible_current_is_latest(s: State, at: Hlc, current: Hlc)
    requires wf(s), s.current == Some(current), le(current, at),
    ensures selected(s, at, Some(current)),
{}

/// Ordered-store contract. Point reads and both iterator directions select
/// the greatest suffix <= the read timestamp within each raw key. The
/// comparator orders suffixes in reverse. A tombstone participates normally.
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

/// Witness for the previous unrestricted insert policy. This pair of states
/// remains well formed, but no longer corresponds to a certified transition.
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

/// Per-key refinement. The adapter supplies the sealed observation under its
/// write lock. In each epoch one generation identifies one immutable head.
/// An unresolved vote keeps the reservation across retry and recovery.
pub type Txn = (u32, u32, u64, u64);
pub struct Vote {
    pub id: Txn, pub time: Hlc, pub payload: Payload,
    pub saved: bool, pub decided: bool,
}
pub struct Row { pub state: State, pub generation: u64, pub vote: Option<Vote> }

pub open spec fn head(s: State) -> Hlc {
    match s.current { None => (0, 0, 0), Some(t) => t }
}

pub open spec fn row_invariant(r: Row) -> bool {
    wf(r.state) && (r.generation == 0 <==> r.state.current is None)
        && match r.vote {
            None => true,
            Some(v) => r.generation < u64::MAX && !le(v.time, head(r.state))
                && (v.decided ==> v.saved),
        }
}

pub enum Event {
    Prepare(bool, u64, Txn, Hlc, Payload),
    Save(Txn, Hlc, Payload),
    Commit,
    Abort,
    Apply,
    Replay(Hlc, Payload),
}

pub open spec fn step(r: Row, e: Event, next: Row) -> bool {
    match e {
        Event::Prepare(locked, seen, id, t, value) =>
            r.vote is None && admissible(locked, r.generation, seen, head(r.state), t)
            && next == (Row { vote: Some(Vote { id, time: t, payload: value, saved: false, decided: false }), ..r }),
        Event::Save(id, t, value) => r.vote is Some
            && r.vote->Some_0.id == id
            && r.vote->Some_0.time == t
            && r.vote->Some_0.payload == value
            && next == (Row { vote: Some(Vote { saved: true, ..r.vote->Some_0 }), ..r }),
        Event::Commit => r.vote is Some && r.vote->Some_0.saved
            && next == (Row { vote: Some(Vote { decided: true, ..r.vote->Some_0 }), ..r }),
        Event::Abort => r.vote is Some && !r.vote->Some_0.decided
            && next == (Row { vote: None, ..r }),
        Event::Apply => r.vote is Some && r.vote->Some_0.decided
            && next == (Row {
                state: insert(r.state, r.vote->Some_0.time, r.vote->Some_0.payload),
                generation: (r.generation + 1) as u64, vote: None,
            }),
        Event::Replay(t, value) => r.state.versions.contains_key(t)
            && r.state.versions[t] == value && next == r,
    }
}

/// The adapter checks the complete row vector on the initial proposal.
/// This is its per-row projection. An existing receipt instead uses the
/// journal's authenticated retry transition.
pub proof fn saved_vote_matches_lock(r: Row, id: Txn, t: Hlc, p: Payload, next: Row)
    requires step(r, Event::Save(id, t, p), next),
    ensures r.vote is Some, r.vote->Some_0.id == id, r.vote->Some_0.time == t,
        r.vote->Some_0.payload == p, next.vote is Some, next.vote->Some_0.saved,
        r.vote->Some_0.saved ==> next == r,
{}

pub proof fn decision_requires_saved_vote(r: Row, next: Row)
    requires step(r, Event::Commit, next),
    ensures r.vote is Some, r.vote->Some_0.saved, next.vote is Some,
        next.vote->Some_0.decided, next.vote->Some_0.saved,
        next.vote->Some_0.id == r.vote->Some_0.id,
{}

/// Even when a later generation has superseded this version, replay must
/// match both the deletion/live payload and the independent protocol term.
pub proof fn replay_is_exact(r: Row, t: Hlc, p: Payload, next: Row)
    ensures step(r, Event::Replay(t, p), next) <==>
        r.state.versions.contains_key(t) && r.state.versions[t].term == p.term
        && r.state.versions[t].value == p.value && next == r,
{}

pub proof fn admitted_is_strictly_newest(s: State, t: Hlc)
    requires wf(s), !le(t, head(s)),
    ensures !s.versions.contains_key(t),
        forall|prior: Hlc| #[trigger] s.versions.contains_key(prior) ==> !le(t, prior),
{
    hlc_total_order();
    assert forall|prior: Hlc| #[trigger] s.versions.contains_key(prior) implies !le(t, prior) by {
        assert(s.current is Some);
        assert(le(prior, head(s)));
    }
}

/// A decided vote always has an enabled application. No second admission
/// test (or advancing clock) is needed to install this exact intent.
pub proof fn decided_can_always_install(r: Row, v: Vote)
    requires row_invariant(r), r.vote == Some(v), v.decided,
    ensures exists|next: Row| #[trigger] step(r, Event::Apply, next) && row_invariant(next)
        && next.state.current == Some(v.time)
        && next.state.versions[v.time] == v.payload && next.generation == r.generation + 1,
{
    admitted_is_strictly_newest(r.state, v.time);
    insert_preserves_current_maximum(r.state, v.time, v.payload);
    let next = Row { state: insert(r.state, v.time, v.payload),
        generation: (r.generation + 1) as u64, vote: None };
    assert(step(r, Event::Apply, next));
    assert(row_invariant(next));
}

pub proof fn reservation_survives_decision(r: Row, e: Event, next: Row)
    requires row_invariant(r), step(r, e, next),
    ensures row_invariant(next),
        (r.vote is Some && r.vote->Some_0.decided && e != Event::Apply) ==> next == r,
        (r.vote is Some && e != Event::Abort && e != Event::Apply) ==>
            next.vote is Some && next.vote->Some_0.id == r.vote->Some_0.id
            && next.vote->Some_0.time == r.vote->Some_0.time
            && (r.vote->Some_0.saved ==> next.vote->Some_0.saved)
            && next.vote->Some_0.payload == r.vote->Some_0.payload,
        e != Event::Apply ==> next.state == r.state && next.generation == r.generation,
        e == Event::Apply ==> !le(head(next.state), head(r.state))
            && next.generation == r.generation + 1,
        forall|t: Hlc| #[trigger] r.state.versions.contains_key(t) ==>
            next.state.versions.contains_key(t) && next.state.versions[t] == r.state.versions[t],
{
    if e == Event::Apply {
        let v = r.vote->Some_0;
        admitted_is_strictly_newest(r.state, v.time);
        insert_preserves_current_maximum(r.state, v.time, v.payload);
    }
}

/// Induction over an arbitrary finite certified trace. The legacy 10,30,20
/// counterexample is impossible even when 30 is a tombstone. A different
/// key can still receive 20 because it has its own head and reservation.
pub proof fn certified_trace(r: Row, events: Seq<Event>, rows: Seq<Row>)
    requires row_invariant(r), rows.len() == events.len() + 1, rows[0] == r,
        forall|i: int| 0 <= i < events.len() ==> step(rows[i], #[trigger] events[i], rows[i+1]),
    ensures row_invariant(rows.last()), le(head(r.state), head(rows.last().state)),
        rows.last().generation >= r.generation,
        rows.last().generation == r.generation ==> rows.last().state == r.state,
        forall|t: Hlc| #[trigger] r.state.versions.contains_key(t) ==>
            rows.last().state.versions.contains_key(t) && rows.last().state.versions[t] == r.state.versions[t],
        forall|t: Hlc| #[trigger] rows.last().state.versions.contains_key(t) && le(t, head(r.state))
            ==> r.state.versions.contains_key(t) && rows.last().state.versions[t] == r.state.versions[t],
    decreases events.len(),
{
    hlc_total_order();
    if events.len() > 0 {
        assert(step(rows[0], events[0], rows[1]));
        reservation_survives_decision(rows[0], events[0], rows[1]);
        assert forall|i: int| 0 <= i < events.drop_first().len() implies
            step(rows.drop_first()[i], #[trigger] events.drop_first()[i], rows.drop_first()[i+1]) by {
            assert(step(rows[i+1], events[i+1], rows[i+2]));
        }
        certified_trace(rows[1], events.drop_first(), rows.drop_first());
        assert(rows.drop_first().last() == rows.last());
        assert forall|t: Hlc| #[trigger] r.state.versions.contains_key(t) implies
            rows.last().state.versions.contains_key(t) && rows.last().state.versions[t] == r.state.versions[t] by {
            assert(rows[1].state.versions.contains_key(t));
        }
        assert forall|t: Hlc| #[trigger] rows.last().state.versions.contains_key(t) && le(t, head(r.state))
            implies r.state.versions.contains_key(t) && rows.last().state.versions[t] == r.state.versions[t] by {
            assert(le(t, head(rows[1].state)));
            assert(rows[1].state.versions.contains_key(t));
        }
    }
}

/// Once one key's head has reached a query time, subsequent certified writes
/// to this key cannot change either the selection or its deletion/live payload.
/// Other keys may still receive their first version before this query time.
pub proof fn certified_selection(r: Row, events: Seq<Event>, rows: Seq<Row>, at: Hlc, out: Option<Hlc>)
    requires row_invariant(r), rows.len() == events.len() + 1, rows[0] == r,
        forall|i: int| 0 <= i < events.len() ==> step(rows[i], #[trigger] events[i], rows[i+1]),
        le(at, head(r.state)),
    ensures selected(r.state, at, out) <==> selected(rows.last().state, at, out),
        selected(r.state, at, out) && out is Some ==>
            rows.last().state.versions[out->Some_0] == r.state.versions[out->Some_0],
{
    hlc_total_order();
    certified_trace(r, events, rows);
    let end = rows.last().state;
    assert forall|t: Hlc| #[trigger] end.versions.contains_key(t) && le(t, at) implies
        r.state.versions.contains_key(t) && end.versions[t] == r.state.versions[t] by {
        assert(le(t, head(r.state)));
    }
}

pub proof fn origin_orders_same_tick(p: u64, l: u32, a: u32, b: u32)
    requires a < b,
    ensures admissible(true, 7, 7, (p, l, a), (p, l, b)),
        !admissible(true, 7, 7, (p, l, b), (p, l, a)),
        !admissible(true, 7, 7, (p, l, a), (p, l, a)),
{}


/// The leader only needs the least registration and least unfinished vote.
/// This lifts the concrete decision to every member of either set.
pub proof fn protected_readers_and_votes(c: Hlc, pin: Option<Hlc>, vote: Option<Hlc>,
    readers: Set<Hlc>, unfinished: Set<Hlc>)
    requires safe_cut(c, pin, vote),
        forall|t: Hlc| readers.contains(t) ==> pin is Some && le(pin->Some_0, t),
        forall|t: Hlc| unfinished.contains(t) ==> vote is Some && le(vote->Some_0, t),
    ensures
        forall|t: Hlc| readers.contains(t) ==> le(c, t),
        forall|t: Hlc| unfinished.contains(t) ==> !le(t, c),
{
    hlc_total_order();
}

/// One compaction keeps all newer versions and at most one live anchor.
/// An absent anchor covers both an empty prefix and a retired tombstone.
pub open spec fn compact(s: State, cut: Hlc, anchor: Option<Hlc>) -> State {
    let versions = s.versions.filter_keys(|t: Hlc|
        !le(t, cut) || (anchor == Some(t) && s.versions[t].value is Some));
    State { versions, current: match s.current {
        Some(t) => if versions.contains_key(t) { Some(t) } else { None },
        None => None,
    } }
}

/// For any permitted cut and arbitrary lookup boundary, the identical payload
/// (including term) survives, or the selected delete becomes absence. In
/// particular no version hidden by a retired delete may be exposed again.
pub proof fn permitted_selection(s: State, cut: Hlc, anchor: Option<Hlc>, at: Hlc, seen: Option<Hlc>)
    requires le(cut, at), selected(s, cut, anchor), selected(s, at, seen),
    ensures
        seen is None ==> selected(compact(s, cut, anchor), at, None),
        seen is Some && (s.versions[seen->Some_0].value is Some || !le(seen->Some_0, cut)) ==>
            selected(compact(s, cut, anchor), at, seen)
            && compact(s, cut, anchor).versions[seen->Some_0] == s.versions[seen->Some_0],
        seen is Some && s.versions[seen->Some_0].value is None && le(seen->Some_0, cut)
            ==> selected(compact(s, cut, anchor), at, None),
{
    hlc_total_order();
    let after = compact(s, cut, anchor);
    if let Some(t) = seen {
        if le(t, cut) {
            assert forall|u: Hlc| #[trigger] s.versions.contains_key(u) && le(u, cut)
                implies le(u, t) by { assert(le(u, at)); }
            assert(selected(s, cut, Some(t)));
            selection_unique(s, cut, anchor, Some(t));
        }
        if s.versions[t].value is None && le(t, cut) {
            assert forall|u: Hlc| #[trigger] after.versions.contains_key(u)
                implies !le(u, at) by {
                assert(s.versions.contains_key(u));
                if le(u, at) { assert(le(u, t)); }
            }
        } else {
            assert(after.versions.contains_key(t));
            assert forall|u: Hlc| #[trigger] after.versions.contains_key(u) && le(u, at)
                implies le(u, t) by { assert(s.versions.contains_key(u)); }
        }
    } else {
        assert forall|u: Hlc| #[trigger] after.versions.contains_key(u)
            implies !le(u, at) by { assert(s.versions.contains_key(u)); }
    }
}

/// A tombstone at or before the cut may erase the current head. This is
/// also the only case where a nonempty map can become empty.
pub proof fn compact_preserves_wf(s: State, cut: Hlc, anchor: Option<Hlc>)
    requires wf(s), selected(s, cut, anchor),
    ensures wf(compact(s, cut, anchor)),
        compact(s, cut, anchor).current is Some ==> compact(s, cut, anchor).current == s.current,
        compact(s, cut, anchor).current is None && s.current is Some ==>
            le(s.current->Some_0, cut) && s.versions[s.current->Some_0].value is None,
{
    let next = compact(s, cut, anchor);
    if let Some(t) = s.current {
        if next.versions.contains_key(t) {
            assert forall|u: Hlc| #[trigger] next.versions.contains_key(u)
                implies le(u, t) by { assert(s.versions.contains_key(u)); }
        } else {
            assert(le(t, cut));
            visible_current_is_latest(s, cut, t);
            selection_unique(s, cut, anchor, Some(t));
            assert forall|u: Hlc| !#[trigger] next.versions.contains_key(u)
                by { if s.versions.contains_key(u) { assert(le(u, t)); hlc_total_order(); } }
            assert(next.versions =~= Map::<Hlc, Payload>::empty());
        }
    } else {
        assert(next.versions =~= Map::<Hlc, Payload>::empty());
    }
}

pub open spec fn recovered_row(r: Row, cut: Hlc, anchor: Option<Hlc>) -> Row {
    let state = compact(r.state, cut, anchor);
    Row { state, generation: if state.current is None { 0 } else { r.generation }, ..r }
}

/// Recovery can reconstruct locks in a new epoch. A pending decision can
/// still install after any allowed compaction. If it has already installed,
/// its exact version is retained, including a delete and even behind a head.
pub proof fn compact_protects_completion(r: Row, cut: Hlc, anchor: Option<Hlc>, v: Vote)
    requires row_invariant(r), r.vote == Some(v), v.decided,
        selected(r.state, cut, anchor), !le(v.time, cut),
    ensures ({
        let after = recovered_row(r, cut, anchor);
        row_invariant(after) && exists|next: Row| #[trigger] step(after, Event::Apply, next)
            && row_invariant(next) && next.state.current == Some(v.time)
            && next.state.versions[v.time] == v.payload && next.generation == after.generation + 1
    }),
{
    compact_preserves_wf(r.state, cut, anchor);
    let state = compact(r.state, cut, anchor);
    let after = recovered_row(r, cut, anchor);
    if state.current is None { assert(le(head(state), cut)); hlc_total_order(); }
    assert(row_invariant(after));
    decided_can_always_install(after, v);

}

pub proof fn installed_vote_survives(s: State, cut: Hlc, anchor: Option<Hlc>, t: Hlc)
    requires s.versions.contains_key(t), selected(s, cut, anchor), !le(t, cut),
    ensures compact(s, cut, anchor).versions.contains_key(t),
        compact(s, cut, anchor).versions[t] == s.versions[t],
{}

} // verus!
