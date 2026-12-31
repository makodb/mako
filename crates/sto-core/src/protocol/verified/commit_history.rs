//! Durable per-transaction composition over the Journal/Effects contracts.
//!
//! Index zero denotes the fixed coordinator; other indices denote the same
//! named participant throughout the trace. Original payloads are ghost history
//! for proving exact effects. Only the projection in stored survives on disk.
//! The adapter supplies deterministic hashing, atomic journal/effect persistence,
//! authoritative lookup, descriptor equality and Prepare-before-Yes. The real
//! coordinator's all-Yes rule supplies the Commit guard. A lost response or a
//! process crash preserves this durable projection, not volatile locks or votes.
use vstd::prelude::*;
use super::journal as j;

verus! {

pub struct Payload {
    pub rows: Seq<u8>,
    pub receipt: Option<Seq<u8>>,
}

pub enum Stored {
    Absent,
    Rows(Payload),
    Digest { hash: [u8; 32], receipt: Option<Seq<u8>> },
}

pub struct State {
    pub journals: Seq<j::State>,
    pub intents: Seq<Option<Payload>>,
    pub effects: Seq<Seq<Payload>>,
    pub digest: spec_fn(Seq<u8>) -> [u8; 32],
    pub acknowledged: bool,
}

pub enum Event {
    Journal { member: int, command: j::Command, payload: Option<Payload> },
    Acknowledge,
    CrashOrLostReply,
}

pub open spec fn stored(s: State, member: int) -> Stored {
    let payload = s.intents[member]->Some_0;
    if s.journals[member].has_rows { Stored::Rows(payload) }
    else if s.journals[member].has_digest {
        Stored::Digest { hash: (s.digest)(payload.rows), receipt: payload.receipt }
    } else { Stored::Absent }
}

pub open spec fn comparison(s: State, member: int, payload: Option<Payload>) -> j::PayloadMatch {
    match (stored(s, member), payload) {
        (Stored::Rows(old), Some(p)) if old == p => j::PayloadMatch::Exact,
        (Stored::Digest { hash, receipt }, Some(p)) if hash == (s.digest)(p.rows)
            && receipt == p.receipt => j::PayloadMatch::Digest,
        _ => j::PayloadMatch::Different,
    }
}

pub open spec fn shape(s: State) -> bool {
    0 < s.journals.len() <= 256
    && s.intents.len() == s.journals.len() && s.effects.len() == s.journals.len()
}

pub open spec fn all_prepared(s: State) -> bool {
    forall|i: int| 0 <= i < s.journals.len() ==> #[trigger] s.journals[i].intent
}

pub open spec fn all_finished(s: State) -> bool {
    s.journals[0].decision != super::two_phase::Decision::Pending
    && forall|i: int| 0 <= i < s.journals.len() ==>
        #[trigger] s.journals[i].outcome == s.journals[0].decision
}

/// The adapter fixes one slot per named participant for the invocation. Slots
/// may put the coordinator anywhere in driver order; the journal projection
/// uses coordinator slot zero. Coverage and Prepare-before-Yes connect the
/// executable driver's vote set to the durable Commit precondition.
pub proof fn driver_votes_establish_prepare_barrier(
    s: State, calls: super::driver::Context, slots: Seq<int>)
    requires shape(s), slots.len() == calls.count,
        calls.yes == super::driver::members(calls.count),
        forall|p: int| 0 <= p < s.journals.len() ==>
            #[trigger] slots.contains(p),
        forall|i: int| 0 <= i < slots.len() && calls.yes.contains(i as usize) ==>
            0 <= slots[i] < s.journals.len() && #[trigger] s.journals[slots[i]].intent,
    ensures all_prepared(s),
{
    assert forall|p: int| 0 <= p < s.journals.len() implies
        #[trigger] s.journals[p].intent by {
        assert(slots.contains(p));
        let i = choose|i: int| 0 <= i < slots.len() && slots[i] == p;
        assert(calls.yes.contains(i as usize));
        assert(s.journals[slots[i]].intent);
    }
}

/// A successful Complete reply follows durable installation of that exact
/// authoritative decision. Full reply coverage therefore justifies the
/// driver's acknowledgement; losing a reply cannot justify it.
pub proof fn driver_replies_establish_acknowledgement(
    s: State, calls: super::driver::Context, slots: Seq<int>)
    requires shape(s), slots.len() == calls.count,
        calls.saved == s.journals[0].decision,
        calls.saved != super::two_phase::Decision::Pending,
        calls.completed == super::driver::members(calls.count),
        forall|p: int| 0 <= p < s.journals.len() ==>
            #[trigger] slots.contains(p),
        forall|i: int| 0 <= i < slots.len() && calls.completed.contains(i as usize) ==>
            0 <= slots[i] < s.journals.len()
                && #[trigger] s.journals[slots[i]].outcome == calls.saved,
    ensures all_finished(s),
{
    assert forall|p: int| 0 <= p < s.journals.len() implies
        #[trigger] s.journals[p].outcome == s.journals[0].decision by {
        assert(slots.contains(p));
        let i = choose|i: int| 0 <= i < slots.len() && slots[i] == p;
        assert(calls.completed.contains(i as usize));
        assert(s.journals[slots[i]].outcome == calls.saved);
    }
}

pub open spec fn inv(s: State) -> bool {
    shape(s)
    && (s.journals[0].decision == super::two_phase::Decision::Commit ==> all_prepared(s))
    && (s.acknowledged ==> all_finished(s))
    && forall|i: int| 0 <= i < s.journals.len() ==> {
        &&& j::wf(#[trigger] s.journals[i])
        &&& (s.journals[i].intent <==> s.intents[i] is Some)
        &&& (i != 0 ==> s.journals[i].decision == super::two_phase::Decision::Pending)
        &&& (s.journals[i].outcome != super::two_phase::Decision::Pending ==>
            s.journals[i].outcome == s.journals[0].decision)
        &&& if s.journals[i].outcome == super::two_phase::Decision::Commit {
            s.effects[i] == seq![s.intents[i]->Some_0]
        } else { s.effects[i] == Seq::<Payload>::empty() }
    }
}

pub open spec fn initial(s: State) -> bool {
    shape(s) && !s.acknowledged
    && forall|i: int| 0 <= i < s.journals.len() ==> {
        &&& #[trigger] s.journals[i] == j::State {
            begun: false, intent: false, has_rows: false, has_digest: false,
            decision: super::two_phase::Decision::Pending, outcome: super::two_phase::Decision::Pending }
        &&& s.intents[i] is None
        &&& s.effects[i] == Seq::<Payload>::empty()
    }
}

/// This relation calls the same next/enabled/emits policy specified by the
/// executable journal::transition. It does not assume the invariant or desired
/// outcome of the step. Atomic storage applies the selected record and effects
/// together; an error may occur before or after this step.
pub open spec fn step(s: State, after: State, event: Event) -> bool {
    after.digest == s.digest && match event {
        Event::Journal { member, command, payload } => {
            &&& 0 <= member < s.journals.len()
            &&& j::enabled(s.journals[member], command, member == 0,
                comparison(s, member, payload))
            &&& (command == j::Command::Prepare ==> payload is Some)
            &&& (command == j::Command::Decide(super::two_phase::Decision::Commit) ==> all_prepared(s))
            &&& match command {
                j::Command::Complete(d) => s.journals[0].decision == d,
                _ => true,
            }
            &&& after.journals == s.journals.update(member, j::next(s.journals[member], command))
            &&& after.intents == if command == j::Command::Prepare && !s.journals[member].intent {
                s.intents.update(member, payload)
            } else { s.intents }
            &&& after.effects == if j::emits(s.journals[member], command) {
                s.effects.update(member, s.effects[member].push(s.intents[member]->Some_0))
            } else { s.effects }
            &&& after.acknowledged == s.acknowledged
        },
        Event::Acknowledge => all_finished(s)
            && after.journals == s.journals && after.intents == s.intents
            && after.effects == s.effects && after.acknowledged,
        Event::CrashOrLostReply => after == s,
    }
}

pub proof fn initial_invariant(s: State)
    requires initial(s),
    ensures inv(s),
{
    assert forall|i: int| 0 <= i < s.journals.len() implies j::wf(#[trigger] s.journals[i]) by {}
}

pub proof fn preserves_invariant(s: State, after: State, event: Event)
    requires inv(s), step(s, after, event),
    ensures inv(after),
        s.journals[0].decision != super::two_phase::Decision::Pending ==>
            after.journals[0].decision == s.journals[0].decision,
        forall|i: int| 0 <= i < s.journals.len() && s.intents[i] is Some ==>
            #[trigger] after.intents[i] == s.intents[i],
{
    match event {
        Event::Journal { member, command, payload } => {
            j::preserves_terminal(s.journals[member], command, member == 0,
                comparison(s, member, payload));
            assert forall|i: int| 0 <= i < s.journals.len() && s.intents[i] is Some implies
                #[trigger] after.intents[i] == s.intents[i] by {
                assert(s.journals[i].intent);
            }
            assert forall|i: int| 0 <= i < after.journals.len() implies {
                &&& j::wf(#[trigger] after.journals[i])
                &&& (after.journals[i].intent <==> after.intents[i] is Some)
                &&& (i != 0 ==> after.journals[i].decision == super::two_phase::Decision::Pending)
                &&& (after.journals[i].outcome != super::two_phase::Decision::Pending ==>
                    after.journals[i].outcome == after.journals[0].decision)
                &&& if after.journals[i].outcome == super::two_phase::Decision::Commit {
                    after.effects[i] == seq![after.intents[i]->Some_0]
                } else { after.effects[i] == Seq::<Payload>::empty() }
            } by {
                assert(j::wf(s.journals[i]));
                if i == member {
                    if j::emits(s.journals[member], command) {
                        assert(s.effects[member] == Seq::<Payload>::empty());
                        assert(s.effects[member].push(s.intents[member]->Some_0)
                            =~= seq![s.intents[member]->Some_0]);
                    }
                } else {
                    assert(after.journals[i] == s.journals[i]);
                }
            }
            if after.journals[0].decision == super::two_phase::Decision::Commit {
                assert forall|i: int| 0 <= i < after.journals.len() implies
                    #[trigger] after.journals[i].intent by {
                    assert(s.journals[i].intent);
                }
            }
            if s.acknowledged {
                assert forall|i: int| 0 <= i < after.journals.len() implies
                    #[trigger] after.journals[i].outcome == after.journals[0].decision by {
                    assert(s.journals[i].outcome == s.journals[0].decision);
                }
            }
        },
        _ => {},
    }
}

pub open spec fn history(states: Seq<State>, events: Seq<Event>) -> bool {
    states.len() == events.len() + 1 && initial(states[0])
    && forall|i: int| 0 <= i < events.len() ==>
        step(#[trigger] states[i], states[i + 1], events[i])
}

pub proof fn history_invariant(states: Seq<State>, events: Seq<Event>, at: int)
    requires history(states, events), 0 <= at < states.len(),
    ensures inv(states[at]),
    decreases at,
{
    if at == 0 { initial_invariant(states[0]); }
    else {
        history_invariant(states, events, at - 1);
        preserves_invariant(states[at - 1], states[at], events[at - 1]);
    }
}

pub proof fn atomic_outcomes_and_exact_effects(states: Seq<State>, events: Seq<Event>, at: int, a: int, b: int)
    requires history(states, events), 0 <= at < states.len(),
        0 <= a < states[at].journals.len(), 0 <= b < states[at].journals.len(),
    ensures
        states[at].journals[a].outcome != super::two_phase::Decision::Pending
            && states[at].journals[b].outcome != super::two_phase::Decision::Pending ==>
                states[at].journals[a].outcome == states[at].journals[b].outcome,
        states[at].effects[a].len() <= 1,
        states[at].effects[a].len() == 1 ==> states[at].journals[0].decision == super::two_phase::Decision::Commit
            && states[at].intents[a] is Some
            && states[at].effects[a][0] == states[at].intents[a]->Some_0,
        states[at].acknowledged ==> all_finished(states[at]),
{
    history_invariant(states, events, at);
    assert(j::wf(states[at].journals[a]));
    assert(j::wf(states[at].journals[b]));
}

pub proof fn step_deterministic(s: State, a: State, b: State, event: Event)
    requires step(s, a, event), step(s, b, event),
    ensures a == b,
{
    match event {
        Event::Journal { .. } => {},
        Event::Acknowledge => {},
        Event::CrashOrLostReply => {},
    }
}

/// No injectivity premise on the digest is needed for publication safety.
/// Even two histories with different ghost rows and the same durable evidence
/// enable the same commands and produce identical future row effects.
pub proof fn stored_evidence_suffices(a: State, b: State, member: int, c: j::Command,
    payload: Option<Payload>)
    requires inv(a), inv(b), a.journals == b.journals, a.digest == b.digest,
        0 <= member < a.journals.len(), stored(a, member) == stored(b, member),
    ensures
        j::enabled(a.journals[member], c, member == 0, comparison(a, member, payload))
            == j::enabled(b.journals[member], c, member == 0, comparison(b, member, payload)),
        j::enabled(a.journals[member], c, member == 0, comparison(a, member, payload))
            && j::emits(a.journals[member], c) ==>
            a.intents[member] is Some && a.intents[member] == b.intents[member]
            && stored(a, member) == Stored::Rows(a.intents[member]->Some_0),
{
    assert(j::wf(a.journals[member]));
    assert(j::wf(b.journals[member]));
}

/// Relate checkpoints using only persisted journal evidence and the fixed
/// digest function. No equality of completed rows, past effects or replies.
pub open spec fn same_image(a: State, b: State) -> bool {
    a.journals == b.journals && a.digest == b.digest
    && forall|i: int| 0 <= i < a.journals.len() ==>
        #[trigger] stored(a, i) == stored(b, i)
}

pub proof fn same_image_step(a: State, b: State, x: State, y: State, event: Event)
    requires inv(a), inv(b), same_image(a, b), step(a, x, event), step(b, y, event),
    ensures same_image(x, y),
        forall|i: int| 0 <= i < x.journals.len() ==>
            (#[trigger] x.effects[i] == a.effects[i] && y.effects[i] == b.effects[i])
            || (x.effects[i] == y.effects[i] && a.effects[i] == b.effects[i]),
{
    match event {
        Event::Journal { member, command, payload } => {
            stored_evidence_suffices(a, b, member, command, payload);
            assert forall|i: int| 0 <= i < x.journals.len() implies
                #[trigger] stored(x, i) == stored(y, i) by {
                assert(stored(a, i) == stored(b, i));
                if i == member {
                    assert(j::wf(a.journals[i]));
                    assert(j::wf(b.journals[i]));
                }
            }
            if j::emits(a.journals[member], command) {
                assert(j::wf(a.journals[member]));
                assert(j::wf(b.journals[member]));
                assert(a.effects[member] == b.effects[member]);
            }
        },
        Event::Acknowledge => {
            assert forall|i: int| 0 <= i < x.journals.len() implies
                #[trigger] stored(x, i) == stored(y, i) by {
                assert(stored(a, i) == stored(b, i));
            }
        },
        Event::CrashOrLostReply => {},
    }
}

/// Resume with only the compact checkpoint. Every suffix cut has identical
/// journal bytes under the adapter encoding, and any newly emitted effect
/// is identical, even if forgotten completed payloads differ.
pub proof fn replay_from_compact_checkpoint(
    states: Seq<State>, events: Seq<Event>, cut: int, replayed: Seq<State>, at: int)
    requires history(states, events), 0 <= cut < states.len(),
        0 < replayed.len() <= states.len() - cut, 0 <= at < replayed.len(),
        inv(replayed[0]), same_image(states[cut], replayed[0]),
        forall|i: int| 0 <= i < replayed.len() - 1 ==>
            step(#[trigger] replayed[i], replayed[i + 1], events[cut + i]),
    ensures same_image(states[cut + at], replayed[at]), inv(replayed[at]),
        forall|i: int| 0 <= i < replayed[at].journals.len() && at > 0 ==>
            (#[trigger] replayed[at].effects[i] == replayed[at - 1].effects[i]
                && states[cut + at].effects[i] == states[cut + at - 1].effects[i])
            || (replayed[at].effects[i] == states[cut + at].effects[i]
                && replayed[at - 1].effects[i] == states[cut + at - 1].effects[i]),
    decreases at,
{
    if at > 0 {
        replay_from_compact_checkpoint(states, events, cut, replayed, at - 1);
        history_invariant(states, events, cut + at - 1);
        same_image_step(states[cut + at - 1], replayed[at - 1],
            states[cut + at], replayed[at], events[cut + at - 1]);
        preserves_invariant(replayed[at - 1], replayed[at], events[cut + at - 1]);
    }
}

/// A valid checkpoint contains the durable projection at its cut. The ghost
/// history tracks previously emitted effects through the entire suffix.
/// The byte store, decoder and authoritative log establish these premises.
pub proof fn replay_matches_committed_history(
    states: Seq<State>, events: Seq<Event>, cut: int, replayed: Seq<State>, at: int)
    requires history(states, events), 0 <= cut < states.len(),
        0 < replayed.len() <= states.len() - cut,
        replayed[0] == states[cut], 0 <= at < replayed.len(),
        forall|i: int| 0 <= i < replayed.len() - 1 ==>
            step(#[trigger] replayed[i], replayed[i + 1], events[cut + i]),
    ensures replayed[at] == states[cut + at], inv(replayed[at]),
    decreases at,
{
    if at > 0 {
        replay_matches_committed_history(states, events, cut, replayed, at - 1);
        step_deterministic(states[cut + at - 1], states[cut + at],
            replayed[at], events[cut + at - 1]);
    }
    history_invariant(states, events, cut + at);
}

pub proof fn terminal_decision_survives(states: Seq<State>, events: Seq<Event>, saved: int, later: int)
    requires history(states, events), 0 <= saved <= later < states.len(),
        states[saved].journals[0].decision != super::two_phase::Decision::Pending,
    ensures states[later].journals[0].decision == states[saved].journals[0].decision,
    decreases later - saved,
{
    if later > saved {
        terminal_decision_survives(states, events, saved, later - 1);
        history_invariant(states, events, later - 1);
        preserves_invariant(states[later - 1], states[later], events[later - 1]);
    }
}

/// The OS preserves every append across a process stop. At a machine
/// stop every replicated or explicitly forced acknowledgement is covered
/// by a completed disk barrier, including all its predecessors.
pub proof fn retained_ack(
    prior: int, ack: int, forced: int, surviving: int, written: int,
    always_force: bool, sync: bool, process_stop: bool,
)
    requires
        0 <= prior <= ack <= written, 0 <= forced <= surviving <= written,
        always_force ==> ack <= forced,
        sync ==> ack <= forced,
        process_stop ==> surviving == written,
    ensures
        (always_force || sync || process_stop || ack <= forced) ==> ack <= surviving,
        (always_force || sync || process_stop) ==> prior <= surviving,
{}

/// A local machine loss selects a prefix of complete journal events,
/// possibly between Prepare, Decide and Complete. A barrier covers the
/// entire earlier history. A process stop or replicated journal preserves
/// every acknowledged event. Here recovery starts at the actual row cut,
/// never at the previous in-memory application watermark.
pub proof fn recover_acknowledged_prefix(
    states: Seq<State>, events: Seq<Event>, replayed: Seq<State>,
    rows: int, forced: int, surviving: int, ack: int, always_force: bool, sync: bool, process_stop: bool,
)
    requires
        history(states, events),
        0 <= rows <= forced <= surviving < states.len(),
        0 <= ack < states.len(), states[ack].acknowledged,
        (always_force || sync) ==> ack <= forced,
        process_stop ==> surviving == states.len() - 1,
        replayed.len() == surviving - rows + 1,
        replayed[0] == states[rows],
        forall|i: int| 0 <= i < replayed.len() - 1 ==>
            step(#[trigger] replayed[i], replayed[i + 1], events[rows + i]),
    ensures ({
        let end = replayed[surviving - rows];
        end == states[surviving] && inv(end)
        && ((always_force || sync || process_stop || ack <= forced) ==>
            (ack <= surviving && end.journals[0].decision == states[ack].journals[0].decision))
        && (end.effects[0].len() == 1 ==>
            (end.journals[0].decision == super::two_phase::Decision::Commit
                && end.effects[0][0] == end.intents[0]->Some_0))
    }),
{
    retained_ack(0, ack, forced, surviving, states.len() - 1, always_force, sync, process_stop);
    replay_matches_committed_history(states, events, rows, replayed, surviving - rows);
    history_invariant(states, events, ack);
    atomic_outcomes_and_exact_effects(states, events, surviving, 0, 0);
    if ack <= surviving {
        terminal_decision_survives(states, events, ack, surviving);
    }
}

/// Independent shard journals force every decision before participants
/// install it. The two durable row images can lag the forced history by
/// different amounts. Neither can disagree with its terminal decision.
pub proof fn independent_row_cuts(
    states: Seq<State>, events: Seq<Event>, through: int,
    a: int, a_cut: int, b: int, b_cut: int,
)
    requires
        history(states, events), 0 <= through < states.len(),
        0 <= a_cut <= through, 0 <= b_cut <= through,
        0 <= a < states[a_cut].journals.len(), 0 <= b < states[b_cut].journals.len(),
    ensures ({
        let decision = states[through].journals[0].decision;
        let left = states[a_cut].journals[a].outcome;
        let right = states[b_cut].journals[b].outcome;
        let pending = super::two_phase::Decision::Pending;
        (left != pending ==> left == decision)
        && (right != pending ==> right == decision)
        && (left != pending && right != pending ==> left == right)
        && (states[a_cut].effects[a].len() > 0 || states[b_cut].effects[b].len() > 0
            ==> decision == super::two_phase::Decision::Commit && all_prepared(states[through]))
    }),
{
    assert(a_cut <= through && b_cut <= through);
    history_invariant(states, events, through);
    history_invariant(states, events, a_cut);
    history_invariant(states, events, b_cut);
    assert(j::wf(states[a_cut].journals[a]));
    assert(j::wf(states[b_cut].journals[b]));
    if states[a_cut].journals[0].decision != super::two_phase::Decision::Pending {
        terminal_decision_survives(states, events, a_cut, through);
    }
    if states[b_cut].journals[0].decision != super::two_phase::Decision::Pending {
        terminal_decision_survives(states, events, b_cut, through);
    }
}

/// Trimming any prefix through the published checkpoint is safe for this
/// transaction if the complete suffix remains. Publication atomicity must leave
/// either the old checkpoint with its suffix or this new checkpoint with its
/// suffix. RAM progress and an unpublished image never establish this premise.
pub proof fn checkpoint_suffix_preserves_saved_decision(
    states: Seq<State>, events: Seq<Event>, cut: int, trimmed: int,
    replayed: Seq<State>, saved: int)
    requires history(states, events), 0 <= trimmed <= cut < states.len(),
        replayed.len() == states.len() - cut, replayed[0] == states[cut],
        0 <= saved < states.len(), states[saved].journals[0].decision != super::two_phase::Decision::Pending,
        forall|i: int| 0 <= i < replayed.len() - 1 ==>
            step(#[trigger] replayed[i], replayed[i + 1], events[cut + i]),
    ensures
        replayed.last() == states.last(), inv(replayed.last()),
        replayed.last().journals[0].decision == states[saved].journals[0].decision,
{
    replay_matches_committed_history(states, events, cut, replayed, replayed.len() - 1);
    terminal_decision_survives(states, events, saved, states.len() - 1);
}

/// Saved decisions always permit pending participants to complete under the
/// journal contract. This is enabledness, not an unconditional delivery theorem.
pub proof fn saved_decision_enables_completion(s: State, member: int)
    requires inv(s), 0 <= member < s.journals.len(),
        s.journals[0].decision != super::two_phase::Decision::Pending,
    ensures j::enabled(s.journals[member],
        j::Command::Complete(s.journals[0].decision), member == 0, j::PayloadMatch::Different),
{
    assert(j::wf(s.journals[member]));
    if s.journals[0].decision == super::two_phase::Decision::Commit { assert(s.journals[member].intent); }
}

} // verus!
