//! Physical AppendEntries effects, independent of membership ranks and payload
//! interpretation. Configuration records remain actual commands in the log.
use crate::*;
use vstd::prelude::*;

verus! {
pub open spec fn native_wf<C>(core:&RaftCore<C>) -> bool {
    core.log_entries_ok() && core.snapterm_ >= 0
        && (core.snapidx_ == 0 ==> core.snapterm_ == 0)
}

pub open spec fn accepted_entries<C>(old_entries:Seq<RaftEntry<C>>,new_entries:Seq<RaftEntry<C>>,
    snap:u64,old_last:int,old_commit:u64,es:Seq<RaftEntry<C>>,prev:int,f0:int) -> bool {
    let offset = prev - snap;
    &&& 0 <= prev <= old_last
    &&& 0 <= f0 <= es.len()
    &&& (es.len() == 0 ==> new_entries == old_entries)
    &&& (es.len() > 0 ==> {
        &&& 0 <= offset
        &&& offset + f0 <= old_entries.len()
        &&& (forall|j:int| 0 <= j < f0 ==> #[trigger] es[j].spec_term()
            == old_entries[offset+j].spec_term())
        &&& (f0 < es.len() ==> offset+f0 == old_entries.len()
            || old_entries[offset+f0].spec_term() != es[f0].spec_term())
        &&& (f0 < es.len() ==> prev+f0 >= old_commit)
        &&& new_entries == (if f0 < es.len() {
            old_entries.take(offset+f0) + es.skip(f0)
        } else {old_entries})
    })
}
pub open spec fn accepted_log<C>(pre:&RaftCore<C>,post:&RaftCore<C>,es:Seq<RaftEntry<C>>,prev:int,f0:int) -> bool {
    accepted_entries(pre.raft_log_.view(),post.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,prev,f0)
}

pub open spec fn effect<C>(pre:&RaftCore<C>,post:&RaftCore<C>,es:Seq<RaftEntry<C>>,
    term:u64,prev:u64,prev_term:u64,commit:u64,accepted:bool,reply:u64,last:u64) -> bool {
    let raised = post.current_term_ > pre.current_term_;
    &&& post.current_term_ >= pre.current_term_
    &&& (raised || accepted ==> post.current_term_ == term)
    &&& (raised || accepted ==> !post.is_leader_ && !post.election_in_progress_)
    &&& post.vote_for_ == (if raised {RAFT_SERVER_INVALID_SITE_ID} else {pre.vote_for_})
    &&& (!raised && !accepted ==> post.role_view() == pre.role_view()
        || pre.role_view() is Candidate && post.role_view() is Follower)
    &&& reply == post.current_term_
    &&& last as int == (if accepted {prev as int + es.len()} else {post.raft_log_.spec_last_index()})
    &&& post.election_term_ == pre.election_term_
    &&& post.config_members_ == pre.config_members_ && post.site_id_ == pre.site_id_
    &&& post.snapterm_ == pre.snapterm_ && post.snapidx_ == pre.snapidx_
    &&& post.peers_ == pre.peers_ && post.peer_sites_ == pre.peer_sites_
    &&& post.raft_log_.spec_base() == pre.raft_log_.spec_base()
    &&& post.raft_log_.spec_prefix() == pre.raft_log_.spec_prefix()
    &&& native_wf(post)
    &&& (!accepted ==> post.raft_log_.view() == pre.raft_log_.view() && post.commit_index_ == pre.commit_index_)
    &&& (accepted ==> {
        &&& post.commit_index_ as int == crate::coupling::raise_commit(pre.commit_index_ as int,commit as int,prev as int+es.len())
        &&& (forall|i:int| 0 <= i < es.len() ==> (#[trigger] es[i]).spec_has_value() && es[i].spec_term() >= 1)
        &&& (exists|f0:int| accepted_entries(pre.raft_log_.view(),post.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,prev as int,f0))
        &&& (prev > 0 ==> if prev == pre.snapidx_ {pre.snapterm_ as int == prev_term}
            else {pre.raft_log_.spec_holds(prev as int)
                && pre.raft_log_.view()[prev as int-pre.raft_log_.spec_base()].spec_term() as int == prev_term})
    })
}

/// Preserve the original fixed-membership theorem through the stronger physical
/// effect contract. The protocol code is shared; only this bridge uses ranks.
pub proof fn fixed_bridge<C>(pre:&RaftCore<C>,post:&RaftCore<C>,x:crate::coupling::AeView<C>,
    accepted:bool,reply:u64,last:u64)
    requires pre.inv(),pre.ginv(),pre.gated_,x.me == pre.my_rank(),
        0 <= x.term < raft_index_limit(),0 <= x.prev <= u64::MAX,
        0 <= x.prev_term <= u64::MAX,0 <= x.lc <= u64::MAX,
        effect(pre,post,x.es,x.term as u64,x.prev as u64,x.prev_term as u64,x.lc as u64,accepted,reply,last),
        post.g_match_ == pre.g_match_,post.g_next_ == pre.g_next_,
        post.g_votes_@ == (if post.current_term_ > pre.current_term_
            || !accepted && pre.role_view() is Candidate
                && post.role_view() is Follower {
            Set::<int>::empty()
        } else {pre.g_votes_@}),
        post.g_log_@ == crate::coupling::ae_log(pre.g_log_@,x,
            post.current_term_ > pre.current_term_,
            post.current_term_ == pre.current_term_ && !accepted
                && pre.role_view() is Candidate
                && post.role_view() is Follower,
            accepted,pre.log_view(),pre.commit_index_ as int,post.current_term_ as int),
    ensures post.ginv(),
{
    let stepped = post.current_term_ > pre.current_term_;
    let aside = !stepped && !accepted && pre.role_view() is Candidate
        && post.role_view() is Follower;
    crate::coupling::lemma_view_len(pre);
    let f0 = if accepted {choose|f:int| accepted_entries(pre.raft_log_.view(),post.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,x.es,x.prev,f)} else {0int};
    if accepted && x.es.len() > 0 {
        let offset = x.prev-pre.snapidx_;
        let ov = pre.raft_log_.view();
        crate::coupling::lemma_ae_result(ov,post.raft_log_.view(),x.es,offset,f0);
        if pre.raft_log_.spec_base() != 1 {
            crate::coupling::lemma_comp_logs_shift(pre.raft_log_.spec_prefix(),
                ov.map_values(|e:RaftEntry<C>| crate::coupling::entry_view(e)),offset,x.es,x.es.len() as int);
        }
        assert forall|p:int| x.prev <= p < x.prev+f0 implies
            (#[trigger] pre.log_view()[p]).term == x.es[p-x.prev].spec_term() as int by {
            crate::coupling::lemma_view_at(pre,p+1);
            assert(ov[p-pre.snapidx_].spec_term() == x.es[p-x.prev].spec_term());
        }
        if f0 < x.es.len() && x.prev+f0 < pre.log_view().len() {
            crate::coupling::lemma_view_at(pre,x.prev+f0+1);
        }
    }
    if accepted && x.prev > 0 {
        if x.prev == pre.snapidx_ {
            assert(pre.log_view()[x.prev-1] == pre.raft_log_.spec_prefix().last());
        } else { crate::coupling::lemma_view_at(pre,x.prev); }
    }
    crate::coupling::lemma_append_entries(pre,post,x,stepped,aside,accepted,f0);
}

}
