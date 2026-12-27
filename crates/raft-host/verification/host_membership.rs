//! Mako's committed, one-member host extension of the pinned Raft protocol.
//! Ordinary consensus transitions retain their component contract; this file
//! derives the new configuration transitions instead of assuming their safety.
use vstd::prelude::*;
use crate::protocol::Raft::{types::*, raft::*, membership::*, raft_refinement::*};
use crate::protocol::Raft::refinement_proof::{lift::*, state_machine::*};
use crate::membership_core as policy;
use crate::membership_model as membership;

verus! {
pub open spec fn ids(s:Set<u16>) -> Set<int> { s.map(|id:u16| id as int) }
pub proof fn ids_insert(s:Set<u16>, id:u16)
    ensures ids(s.insert(id)) == ids(s).insert(id as int),
{
    assert forall|v:int| ids(s.insert(id)).contains(v) implies ids(s).insert(id as int).contains(v) by {
        let x = choose|x:u16| s.insert(id).contains(x) && x as int == v;
        if x != id { assert(s.contains(x)); assert(ids(s).contains(x as int)); }
    }
    assert forall|v:int| ids(s).insert(id as int).contains(v) implies ids(s.insert(id)).contains(v) by {
        if v == id as int { assert(s.insert(id).contains(id)); }
        else { let x = choose|x:u16| s.contains(x) && x as int == v; assert(s.insert(id).contains(x)); }
    }
    assert(ids(s.insert(id)) =~= ids(s).insert(id as int));
}
pub proof fn ids_remove(s:Set<u16>, id:u16)
    ensures ids(s.remove(id)) == ids(s).remove(id as int),
{
    assert forall|v:int| ids(s.remove(id)).contains(v) implies ids(s).remove(id as int).contains(v) by {
        let x = choose|x:u16| s.remove(id).contains(x) && x as int == v;
        assert(x != id); assert(ids(s).contains(x as int));
    }
    assert forall|v:int| ids(s).remove(id as int).contains(v) implies ids(s.remove(id)).contains(v) by {
        let x = choose|x:u16| s.contains(x) && x as int == v;
        assert(x != id); assert(s.remove(id).contains(x));
    }
    assert(ids(s.remove(id)) =~= ids(s).remove(id as int));
}

pub open spec fn voter_change(before:membership::Members, change:membership::Change) -> LConfChange {
    match change {
        membership::Change::Promote(id) => LConfChange::AddVoter {node:id as int},
        membership::Change::Remove(id) => if before.voters.contains(id) {
            LConfChange::RemoveVoter {node:id as int}
        } else { LConfChange::NoChange },
        membership::Change::Add(_) => LConfChange::NoChange,
    }
}

pub proof fn single_change_maps_to_the_spec(before:membership::Members, after:membership::Members,
    change:membership::Change, c:LConstants)
    requires membership::wf(before),membership::next(before,after,change),
        ids(before.voters.union(before.learners)).subset_of(c.servers),
    ensures
        config_after(ids(before.voters),Set::empty(),voter_change(before,change)) == ids(after.voters),
        outgoing_after(ids(before.voters),Set::empty(),voter_change(before,change)) == Set::<int>::empty(),
        change_in_universe(c,voter_change(before,change)),
{
    match change {
        membership::Change::Promote(id) => {
            ids_insert(before.voters,id);
            assert(before.voters.union(before.learners).contains(id));
            assert(ids(before.voters.union(before.learners)).contains(id as int));
        },
        membership::Change::Remove(id) => {
            ids_remove(before.voters,id);
            let kept = before.voters.remove(id).choose();
            assert(ids(before.voters.remove(id)).contains(kept as int));
            if !before.voters.contains(id) { assert(before.voters.remove(id) =~= before.voters); }
        },
        membership::Change::Add(_) => {},
    }
}

/// The physical pending scan covers *all* host membership records, including
/// learner-only metadata. Every projected configuration entry is such a record.
pub open spec fn log_mapping(s:LState, membership:Seq<bool>) -> bool {
    membership.len() == s.log.len()
        && forall|i:int| 0 <= i < s.log.len() && !(s.log[i].change is NoChange)
            ==> membership[i]
}
pub proof fn pending_scan_establishes_configuration_serialization(s:LState, membership:Seq<bool>)
    requires 0 <= s.conf_index <= s.commit_index <= s.log.len(),
        committed_confs_applied(s), log_mapping(s,membership),
        forall|i:int| s.commit_index <= i < membership.len() ==> !membership[i],
    ensures confs_applied(s),
{
    assert forall|i:int| s.conf_index < i <= s.log.len()
        implies !#[trigger] conf_entry_at(s,i) by {
        if i <= s.commit_index {} else { assert(!membership[i-1]); }
    }
}

pub open spec fn proposed(s:LState, change:LConfChange, payload:int) -> LState {
    LState { log:s.log.push(LLogEntry {term:s.current_term,
        value:if change is NoChange {payload} else {0},change}),..s }
}
pub proof fn admitted_proposal_refines(s:LState,c:LConstants,a:policy::Admission,
    membership:Seq<bool>,before:membership::Members,after:membership::Members,
    change:membership::Change,payload:int)
    requires policy::enabled(a),
        a.leader == (s.role is Leader), a.current as int == s.current_term,
        a.last as int == s.log.len(), !a.pending,
        0 <= s.conf_index <= s.commit_index <= s.log.len(),
        log_mapping(s,membership),committed_confs_applied(s),
        forall|i:int| s.commit_index <= i < membership.len() ==> !membership[i],
        membership::wf(before),membership::next(before,after,change),
        s.config == ids(before.voters),s.outgoing == Set::<int>::empty(),
        ids(before.voters.union(before.learners)).subset_of(c.servers),
    ensures
        voter_change(before,change) is NoChange ==> LClientRequest(s,
            proposed(s,voter_change(before,change),payload),c,payload,Seq::empty()),
        !(voter_change(before,change) is NoChange) ==> LProposeConfChange(s,
            proposed(s,voter_change(before,change),payload),c,voter_change(before,change),Seq::empty()),
        RawActionProducesT(Set::empty(),c.my_id,s,proposed(s,voter_change(before,change),payload),
            c,Seq::empty(),None,None),
{
    pending_scan_establishes_configuration_serialization(s,membership);
    single_change_maps_to_the_spec(before,after,change,c);
    let ch = voter_change(before,change);
    if ch is NoChange {
        assert(LClientRequest(s,proposed(s,ch,payload),c,payload,Seq::empty()));
    } else {
        assert(change_legal(s.config,s.outgoing,ch));
        assert(LProposeConfChange(s,proposed(s,ch,payload),c,ch,Seq::empty()));
    }
}

/// The shadow replication map includes validated current-term learner replies.
/// Installation may retain those observations but must not invent matches.
pub open spec fn retained_matches(old:Map<u64,u64>, keep:Set<u64>) -> Map<u64,u64> {
    old.restrict(keep)
}
pub proof fn installed_matches_are_prior_observations(old:Map<u64,u64>,keep:Set<u64>)
    ensures match_shrunk(retained_matches(old,keep),old),
{}

pub open spec fn installed(s:LState,config:Set<int>,index:int,keep:Set<u64>) -> LState {
    LState {config,conf_index:index,match_index:retained_matches(s.match_index,keep),..s}
}
pub proof fn voter_installation_refines(s:LState,c:LConstants,i:int,
    before:membership::Members,after:membership::Members,change:membership::Change,keep:Set<u64>)
    requires membership::wf(before),membership::next(before,after,change),
        ids(before.voters.union(before.learners)).subset_of(c.servers),
        s.config == ids(before.voters),s.outgoing == Set::<int>::empty(),
        0 <= s.conf_index < i <= s.commit_index <= s.log.len(),
        !(voter_change(before,change) is NoChange),
        s.log[i-1].change == voter_change(before,change),
        no_conf_entry_in(s,s.conf_index,i-1),
        s.conf_index == 0 ==> s.config == c.init_config,
    ensures LApplyConfChange(s,installed(s,ids(after.voters),i,keep),c,i,Seq::empty()),
        RawActionProducesT(Set::empty(),c.my_id,s,installed(s,ids(after.voters),i,keep),
            c,Seq::empty(),None,None),
{
    single_change_maps_to_the_spec(before,after,change,c);
    installed_matches_are_prior_observations(s.match_index,keep);
    assert(conf_entry_at(s,i));
    assert(LApplyConfChange(s,installed(s,ids(after.voters),i,keep),c,i,Seq::empty()));
}

/// Worker/election cancellation and restart may discard volatile observations.
/// The shadow map may retain earlier durable acknowledgements while the concrete
/// follower starts with empty replication tables. It cannot emit a new leader
/// effect without a fresh election, which resets those tables in the model.
pub open spec fn stopped(s:LState) -> LState {
    LState { role:LServerRole::Follower,votes_granted:Set::empty(),
        pending_reads:Seq::empty(),served_ctxs:Set::empty(),..s }
}
pub proof fn removal_and_restart_preserve_durable_authority(s:LState,c:LConstants)
    ensures LStepAside(s,stopped(s),c,Seq::empty()),
        stopped(s).log == s.log, stopped(s).commit_index == s.commit_index,
        stopped(s).current_term == s.current_term, stopped(s).voted_for == s.voted_for,
        stopped(s).has_voted == s.has_voted, stopped(s).config == s.config,
        RawActionProducesT(Set::empty(),c.my_id,s,stopped(s),c,Seq::empty(),None,None),
{}
}
