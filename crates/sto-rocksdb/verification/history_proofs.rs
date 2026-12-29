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

/// The native chain can retain a deletion as an internal visibility
/// boundary. Keep its predecessor hidden even when cut falls in a gap.
pub open spec fn native_chain(s: State, cut: Hlc, anchor: Option<Hlc>) -> State {
    State { versions: s.versions.filter_keys(|t: Hlc|
        !le(t, cut) || anchor == Some(t)), current: s.current }
}

pub proof fn native_selection(s: State, cut: Hlc, anchor: Option<Hlc>, at: Hlc, seen: Option<Hlc>)
    requires le(cut, at), selected(s, cut, anchor), selected(s, at, seen),
    ensures selected(native_chain(s, cut, anchor), at, seen),
        seen is Some ==> native_chain(s, cut, anchor).versions[seen->Some_0]
            == s.versions[seen->Some_0],
        forall|t: Hlc| #[trigger] native_chain(s, cut, anchor).versions.contains_key(t)
            && le(t, cut) ==> anchor == Some(t),
{
    hlc_total_order();
    let after = native_chain(s, cut, anchor);
    if let Some(t) = seen {
        if le(t, cut) {
            assert forall|u: Hlc| #[trigger] s.versions.contains_key(u) && le(u, cut)
                implies le(u, t) by { assert(le(u, at)); }
            selection_unique(s, cut, anchor, Some(t));
        }
        assert(after.versions.contains_key(t));
        assert forall|u: Hlc| #[trigger] after.versions.contains_key(u) && le(u, at)
            implies le(u, t) by { assert(s.versions.contains_key(u)); }
    } else {
        assert forall|u: Hlc| #[trigger] after.versions.contains_key(u)
            implies !le(u, at) by { assert(s.versions.contains_key(u)); }
    }
}

/// Model the durable prefix plus an arbitrary ordered batch of committed
/// effects. A snapshot can use the backing row only after the whole batch
/// through its chosen prefix has been materialized.
pub open spec fn flushed(rows: Seq<Row>) -> State {
    rows.last().state
}

pub proof fn accelerated_snapshot(rows: Seq<Row>, events: Seq<Event>,
    cut: Hlc, anchor: Option<Hlc>, at: Hlc, seen: Option<Hlc>)
    requires rows.len() == events.len() + 1, row_invariant(rows[0]),
        forall|i: int| 0 <= i < events.len() ==> step(rows[i], #[trigger] events[i], rows[i+1]),
        le(cut, at), selected(rows.last().state, cut, anchor), selected(rows.last().state, at, seen),
    ensures wf(compact(flushed(rows), cut, anchor)),
        seen is None ==> selected(compact(flushed(rows), cut, anchor), at, None),
        seen is Some && (rows.last().state.versions[seen->Some_0].value is Some
            || !le(seen->Some_0, cut)) ==> selected(compact(flushed(rows), cut, anchor), at, seen)
            && compact(flushed(rows), cut, anchor).versions[seen->Some_0]
                == rows.last().state.versions[seen->Some_0],
        seen is Some && rows.last().state.versions[seen->Some_0].value is None
            && le(seen->Some_0, cut) ==> selected(compact(flushed(rows), cut, anchor), at, None),
{
    certified_trace(rows[0], events, rows);
    compact_preserves_wf(rows.last().state, cut, anchor);
    permitted_selection(rows.last().state, cut, anchor, at, seen);
}

/// Apply one ordered command to a catalog. A member can be idle for
/// arbitrarily many other commands. Its cutoff and protections stay local.
pub struct Member {
    pub cutoff: Hlc,
    pub pin: Option<Hlc>,
    pub unfinished: Option<Hlc>,
}

pub open spec fn group_safe(group: Map<u64, Member>) -> bool {
    forall|id: u64| #[trigger] group.contains_key(id) ==>
        safe_cut(group[id].cutoff, group[id].pin, group[id].unfinished)
}

pub open spec fn route(group: Map<u64, Member>, id: u64, cut: Hlc) -> Map<u64, Member> {
    group.insert(id, Member { cutoff: cut, ..group[id] })
}

pub proof fn member_advance(group: Map<u64, Member>, id: u64, cut: Hlc)
    requires group_safe(group), group.contains_key(id), le(group[id].cutoff, cut),
        safe_cut(cut, group[id].pin, group[id].unfinished),
    ensures group_safe(route(group, id, cut)),
        route(group, id, cut)[id].cutoff == cut,
        route(group, id, cut).dom() == group.dom(),
        forall|other: u64| #[trigger] group.contains_key(other) && other != id ==>
            route(group, id, cut)[other] == group[other],
{
    let after = route(group, id, cut);
    assert(after.dom() =~= group.dom());
    assert forall|other: u64| #[trigger] after.contains_key(other) implies
        safe_cut(after[other].cutoff, after[other].pin, after[other].unfinished) by {
        assert(group.contains_key(other));
    }
}

/// Participant clocks issue origin 1 with a strictly later physical/logical
/// pair than the observed floor. The coordinator only changes the origin on
/// the maximum proposal. Include read-only members of a write transaction.
pub proof fn commit_above_all_shards(cuts: Map<u32, Hlc>, proposals: Map<u32, Hlc>,
    high: Hlc, origin: u32)
    requires
        cuts.dom() == proposals.dom(), origin != 0, high.2 == 1,
        forall|i: u32| #[trigger] cuts.contains_key(i) ==>
            !le(proposals[i], cuts[i]) && le(proposals[i], high),
    ensures
        forall|i: u32| #[trigger] cuts.contains_key(i) ==>
            !le((high.0, high.1, origin), cuts[i]),
{
    hlc_total_order();
    assert(le(high, (high.0, high.1, origin)));
}

/// Consider any one transaction that ultimately commits at t. Its first
/// vote is either after the read barrier, pending at the barrier, in the
/// unfinished set, or already completed. An abort has no visible payload.
pub enum AtBarrier { Later, Pending, Unfinished, Complete }
pub struct ShardRead {
    pub cutoff: Hlc,
    pub pending: Option<Hlc>,
    pub unfinished: Option<Hlc>,
    pub closed: Hlc,
    pub phase: AtBarrier,
}

pub open spec fn commit_order(s: ShardRead, t: Hlc) -> bool {
    match s.phase {
        AtBarrier::Later => !le(t, s.closed),
        AtBarrier::Pending => s.pending is Some && le(s.pending->Some_0, t),
        AtBarrier::Unfinished => s.unfinished is Some && le(s.unfinished->Some_0, t),
        AtBarrier::Complete => true,
    }
}

pub open spec fn pinned(s: ShardRead, at: Hlc) -> bool {
    closable(s.cutoff, at, s.pending, s.unfinished) && le(at, s.closed)
}

/// Every touched participant sees the same side of every committed
/// transaction. The barriers may be taken at different real times. This
/// concerns inclusion in the prefix, before subsequent overwrites.
pub proof fn complete_sharded_read(shards: Map<u32, ShardRead>, at: Hlc, t: Hlc)
    requires
        forall|i: u32| #[trigger] shards.contains_key(i) ==>
            pinned(shards[i], at) && commit_order(shards[i], t),
    ensures
        forall|i: u32| #[trigger] shards.contains_key(i) ==> le(shards[i].cutoff, at)
            && ((shards[i].phase is Complete && le(t, at)) <==> le(t, at)),
{
    hlc_total_order();
    assert forall|i: u32| #[trigger] shards.contains_key(i) && le(t, at)
        implies shards[i].phase is Complete by {
        let s = shards[i];
        assert(commit_order(s, t));
        assert(pinned(s, at));
        match s.phase {
            AtBarrier::Later => { assert(le(t, s.closed)); }
            AtBarrier::Pending => { assert(le(s.pending->Some_0, at)); }
            AtBarrier::Unfinished => { assert(le(s.unfinished->Some_0, at)); }
            AtBarrier::Complete => {}
        }
    }
}

/// Expiry or losing any one required registration prevents returning even
/// a successful prefix of a batch. Leases name a registration in one term.
pub struct Registration { pub time: Hlc, pub term: u64, pub lease: u64 }
pub open spec fn whole_batch(request: Map<u32, Registration>, active: Map<u32, Registration>,
    at: Hlc) -> bool {
    forall|i: u32| #[trigger] request.contains_key(i) ==>
        active.contains_key(i) && active[i].time == at && request[i].time == at
            && active[i].term == request[i].term && active[i].lease == request[i].lease
}

pub proof fn missing_shard_discards_batch(request: Map<u32, Registration>,
    active: Map<u32, Registration>, i: u32, at: Hlc)
    requires request.contains_key(i),
        !active.contains_key(i) || active[i] != request[i] || request[i].time != at,
    ensures !whole_batch(request, active, at),
{}

/// Every checked grant returns its current limit in whole seconds. Only
/// the coordinator can measure the full interval from capture to delivery,
/// including time in flight before the first registration reached a shard.
pub open spec fn timely(caps: Seq<u64>, ceiling: u64, elapsed: u64) -> bool
    decreases caps.len(),
{
    if caps.len() == 0 { elapsed < ceiling } else {
        timely(caps.drop_first(), if caps[0] < ceiling { caps[0] } else { ceiling }, elapsed)
    }
}

pub proof fn every_age_limit(caps: Seq<u64>, ceiling: u64, elapsed: u64)
    ensures timely(caps, ceiling, elapsed) <==> elapsed < ceiling
        && forall|i: int| 0 <= i < caps.len() ==> elapsed < #[trigger] caps[i],
    decreases caps.len(),
{
    if caps.len() > 0 {
        let next = if caps[0] < ceiling { caps[0] } else { ceiling };
        every_age_limit(caps.drop_first(), next, elapsed);
        if timely(caps, ceiling, elapsed) {
            assert forall|i: int| 0 <= i < caps.len() implies elapsed < #[trigger] caps[i] by {
                if i > 0 { assert(caps.drop_first()[i-1] == caps[i]); }
            }
        } else if elapsed < ceiling
            && forall|i: int| 0 <= i < caps.len() ==> elapsed < #[trigger] caps[i] {
            assert(elapsed < caps[0]);
            assert forall|i: int| 0 <= i < caps.drop_first().len()
                implies elapsed < #[trigger] caps.drop_first()[i] by {
                assert(caps[i+1] == caps.drop_first()[i]);
            }
        }
    }
}

pub open spec fn value(s: State, selected: Option<Hlc>) -> Option<Seq<u8>> {
    match selected { Some(t) => s.versions[t].value, None => None }
}

/// Project a successful sharded barrier onto one row. A reservation that
/// has not voted may predate the barrier. A saved vote, even one with a
/// decision that has yet to install, must be strictly above the read.
pub open spec fn closed_row(r: Row, at: Hlc) -> bool {
    match r.vote { Some(v) => !v.saved || !le(v.time, at), None => true }
}

pub enum PinnedAction { Journal(Event), Collect(Hlc, Option<Hlc>) }

/// The first Save is serialized with closure by the log gate. A submitted
/// vote still awaiting apply was already checked as pending at the barrier.
pub open spec fn pinned_step(r: Row, action: PinnedAction, next: Row, at: Hlc) -> bool {
    match action {
        PinnedAction::Journal(e) => step(r, e, next) && match e {
            Event::Save(_, t, _) => (r.vote is Some && r.vote->Some_0.saved) || !le(t, at),
            _ => true,
        },
        PinnedAction::Collect(cut, anchor) => le(cut, at)
            && selected(r.state, cut, anchor) && next == recovered_row(r, cut, anchor),
    }
}

pub proof fn pinned_selection_step(r: Row, action: PinnedAction, next: Row, at: Hlc, seen: Option<Hlc>)
    requires row_invariant(r), closed_row(r, at), pinned_step(r, action, next, at),
        selected(r.state, at, seen),
    ensures row_invariant(next), closed_row(next, at),
        exists|out: Option<Hlc>| #[trigger] selected(next.state, at, out)
            && value(next.state, out) == value(r.state, seen),
{
    hlc_total_order();
    match action {
        PinnedAction::Journal(e) => {
            reservation_survives_decision(r, e, next);
            if e == Event::Apply {
                let v = r.vote->Some_0;
                assert(v.saved && !le(v.time, at));
                assert forall|t: Hlc| #[trigger] next.state.versions.contains_key(t) && le(t, at)
                    implies r.state.versions.contains_key(t) by { assert(t != v.time); }
                if let Some(t) = seen {
                    assert(next.state.versions.contains_key(t));
                    assert forall|u: Hlc| #[trigger] next.state.versions.contains_key(u) && le(u, at)
                        implies le(u, t) by { assert(r.state.versions.contains_key(u)); }
                }
            }
            assert(selected(next.state, at, seen));
            assert(value(next.state, seen) == value(r.state, seen));
        },
        PinnedAction::Collect(cut, anchor) => {
            compact_preserves_wf(r.state, cut, anchor);
            assert(le(head(next.state), head(r.state)));
            assert(row_invariant(next));
            permitted_selection(r.state, cut, anchor, at, seen);
            if seen is Some && r.state.versions[seen->Some_0].value is None && le(seen->Some_0, cut) {
                assert(selected(next.state, at, None));
                assert(value(next.state, None) == value(r.state, seen));
            } else {
                assert(selected(next.state, at, seen));
                assert(value(next.state, seen) == value(r.state, seen));
            }
        },
    }
}

/// Between two pages, arbitrary new writes, replays and repeated compactions
/// may interleave. The physical version of an absence may disappear, but the
/// selected bytes of every registered row stay fixed for the whole read.
pub proof fn pinned_selection_trace(rows: Seq<Row>, actions: Seq<PinnedAction>,
    at: Hlc, first: Option<Hlc>, last: Option<Hlc>)
    requires rows.len() == actions.len() + 1, row_invariant(rows[0]), closed_row(rows[0], at),
        selected(rows[0].state, at, first), selected(rows.last().state, at, last),
        forall|i: int| 0 <= i < actions.len() ==> pinned_step(rows[i], #[trigger] actions[i], rows[i+1], at),
    ensures value(rows[0].state, first) == value(rows.last().state, last),
    decreases actions.len(),
{
    if actions.len() == 0 {
        selection_unique(rows[0].state, at, first, last);
    } else {
        pinned_selection_step(rows[0], actions[0], rows[1], at, first);
        let seen = choose|out: Option<Hlc>| #[trigger] selected(rows[1].state, at, out)
            && value(rows[1].state, out) == value(rows[0].state, first);
        assert forall|i: int| 0 <= i < actions.drop_first().len() implies
            pinned_step(rows.drop_first()[i], #[trigger] actions.drop_first()[i], rows.drop_first()[i+1], at) by {
            assert(pinned_step(rows[i+1], actions[i+1], rows[i+2], at));
        }
        assert(rows.drop_first().last() == rows.last());
        pinned_selection_trace(rows.drop_first(), actions.drop_first(), at, seen, last);
    }
}

/// A successful frozen copy transfers the latest value or absence, including
/// destination-only deletes. Its durable receipt follows the source clock
/// and every installation. Show that a later eligible read agrees up to the
/// first new write, even after independent destination compaction.
pub proof fn moved_grant_selection(generation: u64, source: State, dest: State,
    frozen: Hlc, ready: Hlc, at: Hlc, cut: Hlc, anchor: Option<Hlc>,
    last: Option<Hlc>, copied: Option<Hlc>, seen: Option<Hlc>)
    requires
        generation != 0, grant_visible(generation, Some(ready), at),
        le(frozen, ready), le(cut, at), selected(source, frozen, last),
        selected(dest, ready, copied), value(source, last) == value(dest, copied),
        forall|t: Hlc| #[trigger] dest.versions.contains_key(t) && le(t, at) ==> le(t, ready),
        selected(dest, cut, anchor), selected(compact(dest, cut, anchor), at, seen),
    ensures le(frozen, at), value(compact(dest, cut, anchor), seen) == value(source, last),
{
    hlc_total_order();
    assert(le(ready, at));
    assert(selected(dest, at, copied));
    permitted_selection(dest, cut, anchor, at, copied);
    if selected(compact(dest, cut, anchor), at, copied) {
        selection_unique(compact(dest, cut, anchor), at, copied, seen);
    } else {
        selection_unique(compact(dest, cut, anchor), at, None, seen);
    }
}

} // verus!
