//! Verified executable OCC+2PC orchestration. The adapter owns descriptors,
//! errors and I/O; ghost context records this invocation's calls and replies.
//! Observation reset does not claim that physical durable state is empty.
use vstd::prelude::*;
use super::two_phase::Decision;

verus! {

pub struct Context {
    pub count: usize,
    pub locked: Set<usize>,
    pub read_time: bool,
    pub validated: Set<usize>,
    pub registered: bool,
    pub attempted: Set<usize>,
    pub yes: Set<usize>,
    pub decided: bool,
    pub proposal: Decision,
    pub saved: Decision,
    pub attempted_completion: Set<usize>,
    pub completed: Set<usize>,
    pub cleanup: Set<usize>,
    pub early_failed: bool,
}

pub open spec fn members(count: usize) -> Set<usize> {
    Set::range(0, count)
}

pub open spec fn initial(count: usize) -> Context {
    Context { count, locked: Set::empty(), read_time: false, validated: Set::empty(), registered: false,
        attempted: Set::empty(), yes: Set::empty(), decided: false,
        proposal: Decision::Pending, saved: Decision::Pending,
        attempted_completion: Set::empty(), completed: Set::empty(),
        cleanup: Set::empty(), early_failed: false }
}

pub trait Effects {
    spec fn context(&self) -> Context;

    /// Begin a fresh observation of this invocation, with fixed participant
    /// indices. The underlying operation identity and payload are adapter-owned.
    fn start(&mut self, count: usize)
        ensures final(self).context() == initial(count);

    fn lock(&mut self, member: usize) -> (ok: bool)
        requires member < old(self).context().count,
            old(self).context().attempted.is_empty(),
        ensures final(self).context() == (Context {
            locked: if ok { old(self).context().locked.insert(member) } else { old(self).context().locked },
            early_failed: old(self).context().early_failed || !ok,
            ..old(self).context()
        });

    /// True includes descriptor/schema validation and membership equality.
    fn register(&mut self) -> (ok: bool)
        requires old(self).context().locked == members(old(self).context().count),
            old(self).context().attempted.is_empty(),
        ensures final(self).context() == (Context { registered: ok,
            early_failed: old(self).context().early_failed || !ok, ..old(self).context() });

    /// No final validation can be issued until every write-lock call succeeded.
    fn prepare(&mut self, member: usize) -> (ok: bool)
        requires member < old(self).context().count, old(self).context().registered,
            old(self).context().locked == members(old(self).context().count),
        ensures final(self).context() == (Context {
            attempted: old(self).context().attempted.insert(member),
            yes: if ok { old(self).context().yes.insert(member) } else { old(self).context().yes },
            ..old(self).context()
        });

    /// Pending denotes an unknown reply, not a durable Pending decision.
    /// An existing Commit may race with a proposed Abort; the driver must fence
    /// that mismatch instead of completing without its own all-Yes evidence.
    fn decide(&mut self, proposed: Decision) -> (saved: Decision)
        requires old(self).context().registered,
            proposed != Decision::Pending,
            (proposed == Decision::Commit <==> old(self).context().yes == members(old(self).context().count)),
        ensures final(self).context() == (Context {
            decided: true, proposal: proposed, saved, ..old(self).context() });

    fn complete(&mut self, member: usize, decision: Decision) -> (ok: bool)
        requires member < old(self).context().count,
            old(self).context().decided, decision != Decision::Pending,
            decision == old(self).context().saved,
            decision == Decision::Commit ==> old(self).context().yes == members(old(self).context().count),
        ensures final(self).context() == (Context {
            attempted_completion: old(self).context().attempted_completion.insert(member),
            completed: if ok { old(self).context().completed.insert(member) } else { old(self).context().completed },
            ..old(self).context()
        });

    fn abort_unprepared(&mut self, member: usize)
        requires member < old(self).context().count,
            old(self).context().attempted.is_empty(), !old(self).context().decided,
        ensures final(self).context() == (Context {
            cleanup: old(self).context().cleanup.insert(member), ..old(self).context() });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunResult {
    InvalidCount,
    UnpreparedFailure,
    DecisionUnknown,
    DecisionConflict,
    Completed { decision: Decision, acknowledged: bool },
}

pub proof fn empty_members()
    ensures members(0) == Set::<usize>::empty(),
{ assert(members(0) =~= Set::<usize>::empty()); }

pub proof fn completion_prefix(done: Set<usize>, member: usize, ok: bool)
    requires member < usize::MAX, done.subset_of(members(member)),
    ensures
        (if ok { done.insert(member) } else { done }).subset_of(members((member + 1) as usize)),
        ((if ok { done.insert(member) } else { done }) == members((member + 1) as usize)
            <==> ok && done == members(member)),
{
    assert(members(member).insert(member) =~= members((member + 1) as usize));
    if ok && done.insert(member) == members((member + 1) as usize) {
        assert forall|p: usize| #[trigger] members(member).contains(p) implies done.contains(p) by {
            assert(p < member);
            assert(members((member + 1) as usize).contains(p));
            assert(done.insert(member).contains(p));
        }
        assert(done =~= members(member));
    }
    if !ok { assert(!done.contains(member)); assert(members((member + 1) as usize).contains(member)); }
}

pub fn cleanup<E: Effects>(effects: &mut E, count: usize)
    requires old(effects).context().count == count,
        old(effects).context().attempted.is_empty(), !old(effects).context().decided,
    ensures final(effects).context() == (Context {
        cleanup: old(effects).context().cleanup.union(members(count)), ..old(effects).context() }),
{
    let ghost before = effects.context();
    proof { empty_members(); assert(before.cleanup.union(members(0)) =~= before.cleanup); }
    let mut member = 0;
    while member < count
        invariant member <= count,
            effects.context() == (Context { cleanup: before.cleanup.union(members(member)), ..before }),
            before.count == count, before.attempted.is_empty(), !before.decided,
        decreases count - member,
    {
        effects.abort_unprepared(member);
        proof {
            assert(members(member).insert(member) =~= members((member + 1) as usize));
            assert(before.cleanup.union(members(member)).insert(member)
                =~= before.cleanup.union(members((member + 1) as usize)));
        }
        member += 1;
    }
}

/// Both paths freeze the entire membership before the first final check.
fn lock_all<E: Effects>(effects: &mut E, count: usize) -> (ok: bool)
    requires old(effects).context() == initial(count),
    ensures
        ok ==> final(effects).context() == (Context { locked: members(count), ..initial(count) }),
        !ok ==> final(effects).context().early_failed
            && final(effects).context() == (Context { locked: final(effects).context().locked,
                early_failed: true, ..initial(count) }),
{
    proof { empty_members(); }
    let mut member = 0;
    while member < count
        invariant member <= count,
            effects.context() == (Context { locked: members(member), ..initial(count) }),
        decreases count - member,
    {
        if !effects.lock(member) { return false; }
        proof { assert(members(member).insert(member) =~= members((member + 1) as usize)); }
        member += 1;
    }
    true
}

/// The adapter checks the common timestamp and membership without registering
/// a coordinator. Each validation includes the participant's authority check.
pub trait ReadEffects: Effects {
    fn read_time(&mut self) -> (ok: bool)
        requires old(self).context().locked == members(old(self).context().count),
            !old(self).context().registered,
        ensures final(self).context() == (Context { read_time: ok, early_failed: !ok,
            ..old(self).context() });

    fn validate_read(&mut self, member: usize) -> (ok: bool)
        requires member < old(self).context().count, old(self).context().read_time,
            old(self).context().locked == members(old(self).context().count),
            !old(self).context().registered, old(self).context().cleanup.is_empty(),
        ensures final(self).context() == (Context {
            validated: if ok { old(self).context().validated.insert(member) }
                else { old(self).context().validated },
            early_failed: !ok, ..old(self).context() });
}

/// A conditional write can owe a result even if it staged no rows.
pub fn may_read_only(wrote: bool, save_result: bool) -> (allowed: bool)
    ensures allowed <==> !wrote && !save_result,
{ !wrote && !save_result }

/// Nothing can be installed or recovered. Release every unprepared member,
/// including after a failed validation. The adapter also checks cleanup errors.
pub fn read_only<E: ReadEffects>(effects: &mut E, count: usize) -> (ok: bool)
    ensures
        !final(effects).context().registered && !final(effects).context().decided,
        final(effects).context().attempted.is_empty(),
        final(effects).context().attempted_completion.is_empty(),
        final(effects).context().cleanup == members(count),
        ok <==> 0 < count <= 256 && !final(effects).context().early_failed,
        ok ==> final(effects).context().locked == members(count)
            && final(effects).context().read_time
            && final(effects).context().validated == members(count),
{
    effects.start(count);
    proof { empty_members(); }
    if count == 0 || count > 256 || !lock_all(effects, count) || !effects.read_time() {
        cleanup(effects, count);
        return false;
    }
    let mut member = 0;
    while member < count
        invariant member <= count, 0 < count <= 256,
            effects.context() == (Context { locked: members(count), read_time: true,
                validated: members(member), ..initial(count) }),
        decreases count - member,
    {
        if !effects.validate_read(member) {
            cleanup(effects, count);
            return false;
        }
        proof { assert(members(member).insert(member) =~= members((member + 1) as usize)); }
        member += 1;
    }
    cleanup(effects, count);
    true
}

/// Callbacks are bounded by the fixed member count; failures still visit every
/// required cleanup/completion member. No timeout or absent reply certifies an
/// outcome. The adapter handles its concrete error/descriptor representation.
pub fn coordinate<E: Effects>(effects: &mut E, count: usize) -> (result: RunResult)
    ensures
        (result == RunResult::InvalidCount <==> count == 0 || count > 256),
        result == RunResult::UnpreparedFailure ==> final(effects).context().early_failed
            && final(effects).context().attempted.is_empty()
            && final(effects).context().cleanup == members(count),
        result == RunResult::DecisionUnknown ==> final(effects).context().decided
            && final(effects).context().saved == Decision::Pending
            && final(effects).context().cleanup.is_empty(),
        result == RunResult::DecisionConflict ==> final(effects).context().decided
            && final(effects).context().saved == Decision::Commit
            && final(effects).context().yes != members(count)
            && final(effects).context().cleanup.is_empty(),
        result is Completed ==> result->Completed_decision == final(effects).context().saved
            && result->Completed_decision != Decision::Pending
            && final(effects).context().registered && final(effects).context().decided
            && final(effects).context().locked == members(count)
            && final(effects).context().attempted_completion == members(count)
            && (result->Completed_decision == Decision::Commit ==> final(effects).context().yes == members(count))
            && (result->Completed_acknowledged <==> final(effects).context().completed == members(count))
            && final(effects).context().cleanup.is_empty(),
{
    if count == 0 || count > 256 { return RunResult::InvalidCount; }
    effects.start(count);
    proof { empty_members(); }
    if !lock_all(effects, count) || !effects.register() {
        cleanup(effects, count);
        return RunResult::UnpreparedFailure;
    }
    let ghost registered = effects.context();
    let mut member = 0;
    let mut all_yes = true;
    while member < count && all_yes
        invariant member <= count, 0 < count <= 256,
            registered == (Context { locked: members(count), registered: true, ..initial(count) }),
            effects.context() == (Context {
                attempted: members(if all_yes { member } else { (member + 1) as usize }),
                yes: members(member), ..registered }),
            !all_yes ==> member < count,
        decreases count - member, if all_yes { 1int } else { 0int },
    {
        let prepared = effects.prepare(member);
        proof { assert(members(member).insert(member) =~= members((member + 1) as usize)); }
        if prepared { member += 1; }
        else { all_yes = false; }
    }
    if !all_yes {
        proof { assert(!members(member).contains(member)); assert(members(count).contains(member)); }
    }
    let proposed = if all_yes { Decision::Commit } else { Decision::Abort };
    let saved = effects.decide(proposed);
    if matches!(saved, Decision::Pending) { return RunResult::DecisionUnknown; }
    if matches!(saved, Decision::Commit) && !all_yes { return RunResult::DecisionConflict; }
    let ghost decided = effects.context();
    member = 0;
    let mut acknowledged = true;
    while member < count
        invariant member <= count, 0 < count <= 256,
            decided.count == count, decided.registered, decided.decided,
            decided.locked == members(count), decided.saved == saved,
            saved != Decision::Pending,
            saved == Decision::Commit ==> decided.yes == members(count),
            decided.cleanup.is_empty(),
            effects.context() == (Context { attempted_completion: members(member),
                completed: effects.context().completed, ..decided }),
            effects.context().completed.subset_of(members(member)),
            acknowledged <==> effects.context().completed == members(member),
        decreases count - member,
    {
        let ghost completed_before = effects.context().completed;
        let ok = effects.complete(member, saved);
        proof {
            assert(members(member).insert(member) =~= members((member + 1) as usize));
            completion_prefix(completed_before, member, ok);
        }
        acknowledged = acknowledged && ok;
        member += 1;
    }
    RunResult::Completed { decision: saved, acknowledged }
}

} // verus!
