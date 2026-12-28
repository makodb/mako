//! Conditional eventual completion. Scheduling/storage assumptions are explicit;
//! 2PC can block forever without them. No timeout is evidence of Abort.
use vstd::prelude::*;

verus! {

pub open spec fn eventually_done<A>(done: spec_fn(nat) -> Set<A>, task: A, from: nat) -> bool {
    exists|at: nat| at >= from && #[trigger] done(at).contains(task)
}

pub proof fn finite_obligations_eventually_complete<A>(
    tasks: Set<A>, done: spec_fn(nat) -> Set<A>, start: nat) -> (at: nat)
    requires
        forall|a: nat, b: nat| a <= b ==> #[trigger] done(a).subset_of(done(b)),
        forall|task: A, from: nat| tasks.contains(task) ==>
            #[trigger] eventually_done(done, task, from),
    ensures at >= start, tasks.subset_of(done(at)),
    decreases tasks.len(),
{
    if tasks.is_empty() { return start; }
    let task = tasks.choose();
    let rest = tasks.remove(task);
    assert(rest.len() < tasks.len());
    assert forall|other: A, from: nat| rest.contains(other) implies
        #[trigger] eventually_done(done, other, from) by {
        assert(tasks.contains(other));
    }
    let previous = finite_obligations_eventually_complete(rest, done, start);
    assert(eventually_done(done, task, previous));
    let at = choose|at: nat| at >= previous && #[trigger] done(at).contains(task);
    assert(done(previous).subset_of(done(at)));
    assert(tasks.subset_of(done(at)));
    at
}

pub open spec fn execution(states: spec_fn(nat) -> super::commit_history::State, events: spec_fn(nat) -> super::commit_history::Event) -> bool {
    super::commit_history::inv(states(0))
    && forall|i: nat| super::commit_history::step(states(i), states(i + 1), #[trigger] events(i))
}

pub proof fn invariant_at(states: spec_fn(nat) -> super::commit_history::State, events: spec_fn(nat) -> super::commit_history::Event, at: nat)
    requires execution(states, events),
    ensures super::commit_history::inv(states(at)), states(at).journals.len() == states(0).journals.len(),
        states(0).journals[0].decision != super::two_phase::Decision::Pending ==>
            states(at).journals[0].decision == states(0).journals[0].decision,
    decreases at,
{
    if at > 0 {
        invariant_at(states, events, (at - 1) as nat);
        super::commit_history::preserves_invariant(states((at - 1) as nat), states(at), events((at - 1) as nat));
    }
}

pub open spec fn completed(s: super::commit_history::State) -> Set<int> {
    Set::range(0, s.journals.len() as int).filter(|p: int| s.journals[p].outcome != super::two_phase::Decision::Pending)
}

pub proof fn completed_never_reopens(
    states: spec_fn(nat) -> super::commit_history::State, events: spec_fn(nat) -> super::commit_history::Event, first: nat, later: nat)
    requires execution(states, events), first <= later,
    ensures completed(states(first)).subset_of(completed(states(later))),
    decreases later - first,
{
    if later > first {
        completed_never_reopens(states, events, first, (later - 1) as nat);
        invariant_at(states, events, (later - 1) as nat);
        let before = states((later - 1) as nat);
        let after = states(later);
        match events((later - 1) as nat) {
            super::commit_history::Event::Journal { member, command, payload } => {
                super::journal::preserves_terminal(before.journals[member], command, member == 0,
                    super::commit_history::comparison(before, member, payload));
            },
            _ => {},
        }
        assert(completed(before).subset_of(completed(after)));
    }
}

/// Once authority is stable, durable storage remains available, and completion
/// RPCs are retried fairly with eventual successful delivery, every fixed member
/// receives its saved decision. The caller supplies that delivery premise; it
/// is deliberately absent during permanent failures or a forever-pending vote.
pub open spec fn delivered_after(events: spec_fn(nat) -> super::commit_history::Event, decision: super::two_phase::Decision,
    member: int, from: nat) -> bool {
    exists|at: nat| at >= from && #[trigger] events(at) == super::commit_history::Event::Journal {
        member, command: super::journal::Command::Complete(decision), payload: None }
}

pub open spec fn fair_completion(states: spec_fn(nat) -> super::commit_history::State,
    events: spec_fn(nat) -> super::commit_history::Event) -> bool {
    forall|member: int, from: nat| 0 <= member < states(0).journals.len() ==>
        #[trigger] delivered_after(events, states(0).journals[0].decision, member, from)
}

pub proof fn saved_decision_eventually_finishes_every_member(
    states: spec_fn(nat) -> super::commit_history::State, events: spec_fn(nat) -> super::commit_history::Event) -> (at: nat)
    requires execution(states, events), states(0).journals[0].decision != super::two_phase::Decision::Pending,
        fair_completion(states, events),
    ensures super::commit_history::all_finished(states(at)),
{
    let tasks = Set::range(0, states(0).journals.len() as int);
    let done = |at: nat| completed(states(at));
    assert forall|a: nat, b: nat| a <= b implies #[trigger] done(a).subset_of(done(b)) by {
        completed_never_reopens(states, events, a, b);
    }
    assert forall|member: int, from: nat| tasks.contains(member) implies
        #[trigger] eventually_done(done, member, from) by {
        assert(delivered_after(events, states(0).journals[0].decision, member, from));
        let at = choose|at: nat| at >= from && #[trigger] events(at) == super::commit_history::Event::Journal {
            member, command: super::journal::Command::Complete(states(0).journals[0].decision), payload: None };
        invariant_at(states, events, at);
        super::commit_history::saved_decision_enables_completion(states(at), member);
        assert(super::commit_history::step(states(at), states(at + 1), events(at)));
        assert(states(at + 1).journals[member].outcome == states(0).journals[0].decision);
        assert(done(at + 1).contains(member));
    }
    let at = finite_obligations_eventually_complete(tasks, done, 0);
    invariant_at(states, events, at);
    assert forall|member: int| 0 <= member < states(at).journals.len() implies
        #[trigger] states(at).journals[member].outcome == states(at).journals[0].decision by {
        assert(tasks.contains(member));
        assert(done(at).contains(member));
    }
    at
}

} // verus!
