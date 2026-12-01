//! Conditional engine settlement from the canonical durable 2PC progress proof.
//! The adapter maps stable transaction IDs and authoritative recovered journals
//! to the placement trace. Physical install/reconstruction remains a component
//! effect with eventual success under the stated availability assumptions.
use vstd::prelude::*;
use crate::sharding_progress::{self as migration, actual as a};
use crate::transaction_core::{commit_history as c, progress, two_phase::Decision};

verus! {

pub struct Recoveries {
    pub state: spec_fn(int, nat) -> c::State,
    pub event: spec_fn(int, nat) -> c::Event,
}

pub open spec fn valid_suffix(r: Recoveries, txn: int, start: nat) -> bool {
    let states = |at: nat| (r.state)(txn, start + at);
    let events = |at: nat| (r.event)(txn, start + at);
    progress::execution(states, events)
    && states(0).journals[0].decision != Decision::Pending
    && progress::fair_completion(states, events)
}

/// Bodies eventually finish or are authoritatively resolved; then stable
/// recovery fairly delivers the saved decision. No specific Commit/Abort choice
/// or write payload is assumed. Permanent failures need not satisfy this.
pub open spec fn recovery_started_after(r: Recoveries, txn: int, from: nat) -> bool {
    exists|start: nat| start >= from && #[trigger] valid_suffix(r, txn, start)
}

pub open spec fn physically_settled_after(b: a::Execution, txn: int, from: nat) -> bool {
    exists|at: nat| at >= from && #[trigger] b.state(at).sessions.contains_key(txn)
        && b.state(at).sessions[txn].resolved
}

pub open spec fn recovery_contract(b: a::Execution, r: Recoveries, base: nat, generation: nat) -> bool {
    // This covers arbitrary retained bodies, not just the transactions already
    // prepared when migration started.
    &&& forall|txn: int, at: nat| at >= base
        && migration::selected_holders(b.state(at), generation).contains(txn) ==>
        #[trigger] recovery_started_after(r, txn, at)
    // Journal completion can precede affine installation. Eventual successful
    // install/reconstruction is separate; we do not equate these two states.
    &&& forall|txn: int, at: nat| at >= base && c::all_finished((r.state)(txn, at)) ==>
        #[trigger] physically_settled_after(b, txn, at)
}

pub proof fn recoveries_establish_engine_settlement(b: a::Execution, r: Recoveries,
    base: nat, generation: nat)
    requires recovery_contract(b, r, base, generation),
    ensures a::engines_settle(b, base, generation),
{
    assert forall|txn: int, at: nat| at >= base
        && migration::selected_holders(b.state(at), generation).contains(txn) implies
        exists|later: nat| later >= at && b.state(later).sessions.contains_key(txn)
            && b.state(later).sessions[txn].resolved by {
        assert(recovery_started_after(r, txn, at));
        let start = choose|start: nat| start >= at && #[trigger] valid_suffix(r, txn, start);
        let states = |time: nat| (r.state)(txn, start + time);
        let events = |time: nat| (r.event)(txn, start + time);
        let finished = progress::saved_decision_eventually_finishes_every_member(states, events);
        assert(physically_settled_after(b, txn, start + finished));
        let later = choose|later: nat| later >= start + finished
            && #[trigger] b.state(later).sessions.contains_key(txn) && b.state(later).sessions[txn].resolved;
    }
}

} // verus!
