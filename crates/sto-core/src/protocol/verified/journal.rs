//! Executable journal transition policy shared by volatile, local and Raft logs.
//! Payload validation/equality and atomic persistence belong to the caller.
//! A successful completion emits an intent only once; Prepare emits nothing.
use vstd::prelude::*;
use super::two_phase::{Decision, same_decision};

verus! {

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    pub begun: bool,
    /// Historical Prepare fact. Only pending intents retain executable rows.
    pub intent: bool,
    pub has_rows: bool,
    pub has_digest: bool,
    pub decision: Decision,
    pub outcome: Decision,
}

/// Both successful comparisons also require exact gateway receipt equality.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PayloadMatch { Different, Exact, Digest }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command { Begin, Prepare, Decide(Decision), Complete(Decision) }

pub struct Change {
    pub next: State,
    pub publish: bool,
}

pub open spec fn wf(s: State) -> bool {
    (s.decision != Decision::Pending ==> s.begun)
    && (s.has_rows == (s.intent && s.outcome == Decision::Pending))
    && (s.has_digest == (s.intent && s.outcome != Decision::Pending))
    && (s.outcome == Decision::Commit ==> s.intent)
    && (s.decision != Decision::Pending && s.outcome != Decision::Pending
        ==> s.decision == s.outcome)
}

pub fn valid(s: State) -> (yes: bool)
    ensures yes == wf(s),
{
    (matches!(s.decision, Decision::Pending) || s.begun)
    && (s.has_rows == (s.intent && matches!(s.outcome, Decision::Pending)))
    && (s.has_digest == (s.intent && !matches!(s.outcome, Decision::Pending)))
    && (!matches!(s.outcome, Decision::Commit) || s.intent)
    && (matches!(s.decision, Decision::Pending) || matches!(s.outcome, Decision::Pending)
        || same_decision(s.decision, s.outcome))
}

pub fn empty() -> (s: State)
    ensures wf(s), !s.begun, !s.intent,
        s.decision == Decision::Pending, s.outcome == Decision::Pending,
{
    State { begun: false, intent: false, has_rows: false, has_digest: false,
        decision: Decision::Pending, outcome: Decision::Pending }
}

pub open spec fn compatible(old: Decision, requested: Decision) -> bool {
    old == Decision::Pending || old == requested
}

pub fn agrees(old: Decision, requested: Decision) -> (yes: bool)
    ensures yes == compatible(old, requested),
{
    matches!(old, Decision::Pending) || same_decision(old, requested)
}

pub open spec fn repeat_prepare(s: State, comparison: PayloadMatch) -> bool {
    wf(s) && s.outcome != Decision::Abort && (
        (s.has_rows && comparison == PayloadMatch::Exact)
        || (s.has_digest && comparison == PayloadMatch::Digest))
}

/// A digest match can acknowledge a completed transaction only. A live Yes
/// vote still requires comparison of the complete original intent.
pub fn matches_prepare(s: State, comparison: PayloadMatch) -> (yes: bool)
    ensures yes == repeat_prepare(s, comparison),
        yes && s.outcome == Decision::Pending ==> s.has_rows && comparison == PayloadMatch::Exact,
        yes && comparison == PayloadMatch::Digest ==> s.outcome == Decision::Commit,
{
    valid(s) && !matches!(s.outcome, Decision::Abort) && (
        (s.has_rows && matches!(comparison, PayloadMatch::Exact))
        || (s.has_digest && matches!(comparison, PayloadMatch::Digest)))
}

pub open spec fn enabled(s: State, c: Command, coordinator: bool, comparison: PayloadMatch) -> bool {
    wf(s) && match c {
        Command::Begin => coordinator,
        Command::Prepare =>
            if s.intent { repeat_prepare(s, comparison) }
            else { s.outcome == Decision::Pending && s.decision != Decision::Abort },
        Command::Decide(d) => coordinator && s.begun && d != Decision::Pending
            && compatible(s.decision, d) && compatible(s.outcome, d),
        Command::Complete(d) => d != Decision::Pending
            && (!coordinator || s.decision == d) && compatible(s.outcome, d)
            && compatible(s.decision, d) && (d == Decision::Commit ==> s.intent),
    }
}

pub open spec fn next(s: State, c: Command) -> State {
    match c {
        Command::Begin => State { begun: true, ..s },
        Command::Prepare => State { intent: true, has_rows: s.outcome == Decision::Pending, ..s },
        Command::Decide(d) => State { decision: d, ..s },
        Command::Complete(d) => State { outcome: d, has_rows: false, has_digest: s.intent, ..s },
    }
}

pub open spec fn emits(s: State, c: Command) -> bool {
    c == Command::Complete(Decision::Commit) && s.outcome == Decision::Pending
}

/// Total policy: malformed recovered states cannot authorize a new transition.
/// The equivalence postcondition also rules out implementations that reject all
/// operations, including harmless duplicates or valid first completions.
pub fn transition(s: State, c: Command, coordinator: bool, comparison: PayloadMatch) -> (out: Option<Change>)
    ensures
        out is Some <==> enabled(s, c, coordinator, comparison),
        out is Some ==> out->Some_0.next == next(s, c) && wf(out->Some_0.next)
            && out->Some_0.publish == emits(s, c),
        out is Some && s.decision != Decision::Pending ==> out->Some_0.next.decision == s.decision,
        out is Some && s.outcome != Decision::Pending ==> out->Some_0.next.outcome == s.outcome,
        out is Some && s.intent ==> out->Some_0.next.intent,
        out is Some && out->Some_0.publish ==> s.intent && s.has_rows && s.outcome == Decision::Pending
            && out->Some_0.next.outcome == Decision::Commit && out->Some_0.next.has_digest,
        out is Some && s.has_digest ==> out->Some_0.next.has_digest && !out->Some_0.publish,
        out is Some && c == Command::Prepare && s.intent ==> out->Some_0.next == s,
        out is Some && c == Command::Prepare ==> !out->Some_0.publish,
{
    if !valid(s) { return None; }
    let mut after = s;
    let mut publish = false;
    match c {
        Command::Begin => {
            if !coordinator { return None; }
            after.begun = true;
        },
        Command::Prepare => {
            if s.intent {
                if !matches_prepare(s, comparison) { return None; }
            } else if !matches!(s.outcome, Decision::Pending) || matches!(s.decision, Decision::Abort) {
                return None;
            }
            after.intent = true;
            after.has_rows = matches!(s.outcome, Decision::Pending);
        },
        Command::Decide(d) => {
            if !coordinator || !s.begun || matches!(d, Decision::Pending)
                || !agrees(s.decision, d) || !agrees(s.outcome, d) { return None; }
            after.decision = d;
        },
        Command::Complete(d) => {
            if matches!(d, Decision::Pending) || (coordinator && !same_decision(s.decision, d))
                || !agrees(s.outcome, d) || !agrees(s.decision, d)
                || (matches!(d, Decision::Commit) && !s.intent) { return None; }
            publish = matches!(d, Decision::Commit) && matches!(s.outcome, Decision::Pending);
            after.outcome = d;
            after.has_rows = false;
            after.has_digest = s.intent;
        },
    }
    Some(Change { next: after, publish })
}

/// An accepted transition retains every prior terminal fact, including when a
/// caller loses its acknowledgement and resubmits the command after recovery.
pub proof fn preserves_terminal(s: State, c: Command, coordinator: bool, comparison: PayloadMatch)
    requires enabled(s, c, coordinator, comparison),
    ensures wf(next(s, c)),
        s.decision != Decision::Pending ==> next(s, c).decision == s.decision,
        s.outcome != Decision::Pending ==> next(s, c).outcome == s.outcome,
        s.intent ==> next(s, c).intent,
        s.has_digest ==> next(s, c).has_digest && !emits(s, c),
        emits(s, c) ==> s.intent && s.has_rows && next(s, c).outcome == Decision::Commit
            && next(s, c).has_digest,
{}

pub struct Step {
    pub command: Command,
    pub coordinator: bool,
    pub comparison: PayloadMatch,
}

pub open spec fn history(states: Seq<State>, steps: Seq<Step>) -> bool {
    states.len() == steps.len() + 1 && wf(states[0])
    // Instantiate at the command used by the induction. Triggering on
    // states[i] would generate another match at states[i + 1] each time.
    && forall|i: int| 0 <= i < steps.len() ==> enabled(
        states[i], #[trigger] steps[i].command, steps[i].coordinator, steps[i].comparison)
        && states[i + 1] == next(states[i], steps[i].command)
}

pub proof fn terminal_history(states: Seq<State>, steps: Seq<Step>, first: int, last: int)
    requires history(states, steps), 0 <= first <= last < states.len(),
    ensures
        wf(states[last]),
        states[first].decision != Decision::Pending ==> states[last].decision == states[first].decision,
        states[first].outcome != Decision::Pending ==> states[last].outcome == states[first].outcome,
        states[first].intent ==> states[last].intent,
        states[first].has_digest ==> states[last].has_digest && !states[last].has_rows,
    decreases last - first,
{
    if first == last {
        if first > 0 {
            preserves_terminal(states[first - 1], steps[first - 1].command,
                steps[first - 1].coordinator, steps[first - 1].comparison);
        }
    } else {
        terminal_history(states, steps, first, last - 1);
        preserves_terminal(states[last - 1], steps[last - 1].command,
            steps[last - 1].coordinator, steps[last - 1].comparison);
    }
}

pub proof fn at_most_one_publication(states: Seq<State>, steps: Seq<Step>, first: int, later: int)
    requires history(states, steps), 0 <= first < later < steps.len(),
        emits(states[first], steps[first].command),
    ensures !emits(states[later], steps[later].command),
{
    preserves_terminal(states[first], steps[first].command,
        steps[first].coordinator, steps[first].comparison);
    terminal_history(states, steps, first + 1, later);
}

} // verus!
