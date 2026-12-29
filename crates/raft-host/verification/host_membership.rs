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

/// The driver is volatile. Only log, committed configuration, term, and
/// vote cross its boundary. A learner add is a NoChange entry in the Raft
/// projection even when it also publishes the founder's socket addresses.
pub open spec fn single_commit(s:LState, value:int) -> LState {
    LState { commit_index:s.log.len() as int + 1, ..proposed(s,LConfChange::NoChange,value) }
}
/// A current-term record at the end commits every retained entry before
/// it, even when the old commit was strictly below the end of the log.
pub proof fn sole_voter_append_and_commit(s:LState, c:LConstants, value:int)
    requires s.role is Leader, 0 <= s.commit_index <= s.log.len(),
        s.config == set![c.my_id], s.outgoing == Set::<int>::empty(),
    ensures
        LClientRequest(s,proposed(s,LConfChange::NoChange,value),c,value,Seq::empty()),
        LAdvanceCommitIndex(proposed(s,LConfChange::NoChange,value),
            single_commit(s,value),c,s.log.len() as int+1,Seq::empty()),
        RawActionProducesT(Set::empty(),c.my_id,s,proposed(s,LConfChange::NoChange,value),
            c,Seq::empty(),None,None),
        RawActionProducesT(Set::empty(),c.my_id,proposed(s,LConfChange::NoChange,value),
            single_commit(s,value),c,Seq::empty(),None,None),
        single_commit(s,value).log.take(s.log.len() as int) == s.log,
{
    let append = proposed(s,LConfChange::NoChange,value);
    let last = s.log.len() as int;
    let q = replicator_set(append,c,last+1);
    assert(s.config.len() == 1);
    assert(q.intersect(s.config) =~= s.config);
    assert(commit_quorum_ok(append,c,last+1));
    assert(append.log[last].term == s.current_term);
    assert(LClientRequest(s,append,c,value,Seq::empty()));
    assert(LAdvanceCommitIndex(append,single_commit(s,value),c,last+1,Seq::empty()));
    assert(single_commit(s,value).log.take(last) =~= s.log);
}

pub proof fn direct_batch_is_append_and_self_commit(s:LState, c:LConstants, value:int)
    requires s.role is Leader, s.log.len() == s.commit_index,
        s.config == set![c.my_id], s.outgoing == Set::<int>::empty(),
    ensures
        LClientRequest(s,proposed(s,LConfChange::NoChange,value),c,value,Seq::empty()),
        LAdvanceCommitIndex(proposed(s,LConfChange::NoChange,value),
            single_commit(s,value),c,s.commit_index+1,Seq::empty()),
        RawActionProducesT(Set::empty(),c.my_id,s,proposed(s,LConfChange::NoChange,value),
            c,Seq::empty(),None,None),
        RawActionProducesT(Set::empty(),c.my_id,proposed(s,LConfChange::NoChange,value),
            single_commit(s,value),c,Seq::empty(),None,None),
        single_commit(s,value).log.take(s.commit_index) == s.log,
{
    sole_voter_append_and_commit(s,c,value);
}

/// Both results of a stop across the atomic add are legal recoveries. The
/// driver checks whether membership has ever been shared. An address
/// change alone need not leave the configuration index at zero.
pub proof fn handoff_recovery(s:LState, c:LConstants, p:policy::Prefix, q:policy::Prefix,
    me:u16, learner:u16, value:int, prior_index:u64, requested:u64, persisted:bool)
    requires policy::direct_authority(p,me,policy::never_shared(1,true,0,0),p.term),
        policy::committed_add(p,q),
        c.my_id == me as int, learner != me,
        s.config == set![c.my_id], s.outgoing == Set::<int>::empty(), s.role is Leader,
        s.current_term == p.term, s.has_voted, s.voted_for == p.vote,
        s.log.len() == p.last, s.commit_index == p.commit,
    ensures
        ({
            let after = if persisted {single_commit(s,value)} else {s};
            let saved = if persisted {q} else {p};
            let index = if persisted {q.commit} else {prior_index};
            let original = policy::founding(index,1,true,if persisted {1usize} else {0usize},0);
            let unshared = policy::never_shared(1,true,if persisted {1usize} else {0usize},0);
            let binding = policy::FirstBinding {unshared,address:true,endpoint:true,
                published:true,unchanged:true};
            &&& stopped(after).current_term == saved.term
            &&& stopped(after).has_voted && stopped(after).voted_for == saved.vote
            &&& stopped(after).commit_index == saved.commit
            &&& stopped(after).log.len() == saved.last
            &&& stopped(after).log.take(s.commit_index) == s.log
            &&& stopped(after).config == s.config
            &&& !stopped(after).config.contains(learner as int)
            &&& (policy::direct_authority(saved,me,original,p.term) <==> !persisted && prior_index == 0)
            &&& (policy::direct_authority(saved,me,unshared,p.term) <==> !persisted)
            &&& (policy::first_binding(binding) <==> !persisted)
            &&& (policy::current_first_request(true,true,index,requested)
                && policy::first_binding(binding) <==> !persisted && requested == prior_index)
            &&& (policy::first_binding(policy::FirstBinding {published:false,unchanged:false,..binding})
                <==> !persisted)
            &&& !policy::first_binding(policy::FirstBinding {unchanged:false,..binding})
            &&& !policy::direct_authority(saved,me,policy::never_shared(1,true,0,1),p.term)
            &&& LStepAside(after,stopped(after),c,Seq::empty())
        }),
{
    direct_batch_is_append_and_self_commit(s,c,value);
    assert(s.log.take(s.commit_index) =~= s.log);
    removal_and_restart_preserve_durable_authority(if persisted {single_commit(s,value)} else {s},c);
}

pub open spec fn campaign(s:LState,c:LConstants) -> LState {
    LState { current_term:s.current_term+1, role:LServerRole::Candidate, has_voted:true,
        voted_for:c.my_id, votes_granted:set![c.my_id], pending_reads:Seq::empty(),
        served_ctxs:Set::empty(), ..s }
}
pub open spec fn elected(s:LState,c:LConstants) -> LState {
    LState {role:LServerRole::Leader,match_index:Map::empty(),next_index:Map::empty(),
        ..campaign(s,c)}
}
pub proof fn sole_voter_election(s:LState,c:LConstants)
    requires s.role is Follower, s.config == set![c.my_id], s.outgoing == Set::<int>::empty(),
    ensures
        exists|sent:Seq<LRaftMessage>| LTimeout(s,campaign(s,c),c,sent),
        LBecomeLeader(campaign(s,c),elected(s,c),c,Seq::empty()),
        RawActionProducesT(Set::empty(),c.my_id,campaign(s,c),elected(s,c),c,Seq::empty(),None,None),
{
    let sent = seq![LRaftMessage::RequestVote {term:s.current_term+1,candidate:c.my_id,
        last_log_index:s.log.len() as int,
        last_log_term:if s.log.len() == 0 {0int} else {s.log[s.log.len()-1].term}}];
    assert(LTimeout(s,campaign(s,c),c,sent));
    assert(s.config.len() == 1);
    assert(campaign(s,c).votes_granted.intersect(s.config) =~= s.config);
    assert(election_quorum_ok(campaign(s,c)));
    assert(LBecomeLeader(campaign(s,c),elected(s,c),c,Seq::empty()));
}

pub proof fn sole_voter_campaign_preserves_handoff(s:LState,c:LConstants,noop:int)
    requires s.role is Follower, s.config == set![c.my_id], s.outgoing == Set::<int>::empty(),
        s.commit_index == s.log.len(),
    ensures
        exists|sent:Seq<LRaftMessage>| LTimeout(s,campaign(s,c),c,sent),
        LBecomeLeader(campaign(s,c),elected(s,c),c,Seq::empty()),
        ({
            let next = single_commit(elected(s,c),noop);
            &&& next.current_term == s.current_term+1 && next.has_voted && next.voted_for == c.my_id
            &&& next.commit_index == s.commit_index+1
            &&& next.log.take(s.commit_index) == s.log
            &&& next.log[s.commit_index].term == next.current_term
            &&& stopped(next).commit_index == next.commit_index
            &&& stopped(next).voted_for == next.voted_for && stopped(next).has_voted
        }),
{
    sole_voter_election(s,c);
    direct_batch_is_append_and_self_commit(elected(s,c),c,noop);
    removal_and_restart_preserve_durable_authority(single_commit(elected(s,c),noop),c);
}

/// A move changes addresses only. The host scans the entire uncommitted
/// suffix for membership records, including learner changes that project to
/// NoChange. The single durable batch represents a fresh election followed
/// by append and self-commit. A stop can recover either side of that batch.
pub proof fn readdress_recovery(s:LState,c:LConstants,p:policy::Prefix,q:policy::Prefix,
    me:u16,removed:usize,records:Seq<bool>,value:int,persisted:bool)
    requires
        me != u16::MAX, c.my_id == me as int, policy::self_elected(p,q,me),
        s.role is Follower, s.config == set![c.my_id], s.outgoing == Set::<int>::empty(),
        s.current_term == p.term, s.has_voted == (p.vote != u16::MAX),
        s.has_voted ==> s.voted_for == p.vote,
        s.commit_index == p.commit, s.log.len() == p.last,
        0 <= s.conf_index <= s.commit_index <= s.log.len(),
        committed_confs_applied(s), log_mapping(s,records),
        forall|i:int| s.commit_index <= i < records.len() ==> !records[i],
    ensures
        confs_applied(s),
        exists|sent:Seq<LRaftMessage>| LTimeout(s,campaign(s,c),c,sent)
            && RawActionProducesT(Set::empty(),c.my_id,s,campaign(s,c),c,sent,None,None),
        RawActionProducesT(Set::empty(),c.my_id,campaign(s,c),elected(s,c),c,Seq::empty(),None,None),
        ({
            let leader = elected(s,c);
            let appended = proposed(leader,LConfChange::NoChange,value);
            let next = single_commit(leader,value);
            let after = if persisted {next} else {s};
            let saved = if persisted {q} else {p};
            let unshared = policy::never_shared(1,true,0,removed);
            let binding = policy::FirstBinding {unshared,address:true,endpoint:true,
                published:true,unchanged:true};
            &&& LBecomeLeader(campaign(s,c),leader,c,Seq::empty())
            &&& LClientRequest(leader,appended,c,value,Seq::empty())
            &&& RawActionProducesT(Set::empty(),c.my_id,leader,appended,c,Seq::empty(),None,None)
            &&& RawActionProducesT(Set::empty(),c.my_id,appended,next,c,Seq::empty(),None,None)
            &&& LAdvanceCommitIndex(appended,next,c,q.commit as int,Seq::empty())
            &&& confs_applied(next)
            &&& next.log[p.last as int] == (LLogEntry {term:q.term as int,value,change:LConfChange::NoChange})
            &&& q.term > p.term && q.commit == p.last + 1
            &&& stopped(after).log.take(p.last as int) == s.log
            &&& stopped(after).log.len() == saved.last && stopped(after).commit_index == saved.commit
            &&& stopped(after).current_term == saved.term
            &&& stopped(after).has_voted == (saved.vote != u16::MAX)
            &&& (stopped(after).has_voted ==> stopped(after).voted_for == saved.vote)
            &&& stopped(after).config == s.config && stopped(after).outgoing == s.outgoing
            &&& LStepAside(after,stopped(after),c,Seq::empty())
            &&& !policy::founding(q.commit,1,true,0,removed)
            &&& (policy::direct_authority(q,me,unshared,q.term) <==> removed == 0)
            &&& (policy::first_binding(binding) <==> removed == 0)
            &&& policy::current_first_request(true,true,q.commit,q.commit)
            &&& (forall|old:u64| old <= p.commit ==>
                !policy::current_first_request(true,true,q.commit,old))
            &&& !policy::first_binding(policy::FirstBinding {unchanged:false,..binding})
        }),
{
    pending_scan_establishes_configuration_serialization(s,records);
    sole_voter_election(s,c);
    assert(timeout_ok(s,c));
    let sent = choose|sent:Seq<LRaftMessage>| LTimeout(s,campaign(s,c),c,sent);
    assert(RawActionProducesT(Set::empty(),c.my_id,s,campaign(s,c),c,sent,None,None));
    sole_voter_append_and_commit(elected(s,c),c,value);
    let next = single_commit(elected(s,c),value);
    assert forall|i:int| next.conf_index < i <= next.log.len()
        implies !#[trigger] conf_entry_at(next,i) by {
        if i <= s.log.len() { assert(!conf_entry_at(s,i)); }
    }
    assert(s.log.take(p.last as int) =~= s.log);
    removal_and_restart_preserve_durable_authority(
        if persisted {next} else {s},c);
}

/// A complete, addressed snapshot is the only transition out of the empty
/// follower state. The retained configuration is projected from the exact
/// prefix carried by the authenticated image.
pub open spec fn installed_prefix(s:LState,c:LConstants,prefix:Seq<LLogEntry>) -> LState {
    LState { log:prefix,commit_index:prefix.len() as int,
        config:prefix_config(c,prefix).0,outgoing:prefix_config(c,prefix).1,
        conf_index:last_conf_index(prefix), ..s }
}
pub proof fn empty_learner_install_refines(s:LState,c:LConstants,prefix:Seq<LLogEntry>,
    a:policy::ImageAuthority, sender:int)
    requires policy::authorized(a), prefix.len() == a.cut, s.log.len() == 0,
        s.commit_index == 0, s.role is Follower,
        a.sender_voter == prefix_config(c,prefix).0.contains(sender),
        a.addressed_learner ==> !prefix_config(c,prefix).0.contains(c.my_id),
    ensures
        ({
            let next = installed_prefix(s,c,prefix);
            &&& a.group == a.offered_group && a.same_origin && 0 < a.offered_membership <= a.cut
            &&& next.log == prefix && next.commit_index == a.cut
            &&& next.current_term == s.current_term && next.voted_for == s.voted_for
            &&& next.has_voted == s.has_voted
            &&& next.config.contains(sender) && !next.config.contains(c.my_id)
            &&& LInstallSnapshot(s,next,c,s.current_term,a.cut as int,prefix[a.cut-1].term,prefix,
                seq![LRaftMessage::AppendResponse {term:s.current_term, success:true,
                    match_index:a.cut as int, follower:c.my_id, read_ctx:0int}])
        }),
{
    let next = installed_prefix(s,c,prefix);
    assert(install_reply_match(next,a.cut as int,a.cut as int));
}

/// A stop before selecting the image leaves the empty nonvoter. A stop
/// after selection may require publication of an adopted baseline. Neither
/// case can authorize ordinary traffic against the old empty data.
pub proof fn learner_recovery_cuts(selected:bool,published:bool,zero_origin:bool,
    committed:u64,applied:u64,eligible:bool,matches:bool)
    requires published ==> selected, selected == (committed > 0),
        !published ==> applied == 0, applied <= committed,
    ensures
        ({
            let r = policy::recovery(true,selected,!published || zero_origin,
                committed == 0,published || zero_origin);
            &&& policy::replayable(r,applied,committed)
            &&& (r == policy::Recovery::AwaitImage <==> !selected)
            &&& (r == policy::Recovery::PublishImage <==> selected && !published && !zero_origin)
            &&& (!selected ==> !policy::accepts(eligible,true,false,matches))
            &&& (selected && published ==> r == policy::Recovery::Established)
            &&& (!matches ==> !policy::accepts(eligible,false,false,matches))
            &&& policy::recovery(true,false,false,true,matches) == policy::Recovery::Refuse
            &&& policy::recovery(true,false,true,false,matches) == policy::Recovery::Refuse
            &&& !policy::replayable(policy::Recovery::PublishImage,1,committed)
        }),
{}
}
