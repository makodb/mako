//! Current-identity replication evidence and the physical commit decision.
use crate::*;
use crate::membership_coupling::*;
use crate::election_refinement::unchanged_data;
use glr::protocol::Raft::{types::*,raft::*};
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::ActionLabel;
verus! {
/// A reply can increase only its permanent sender's credit, at this leader's
/// current term, and no farther than its authenticated accepted prefix.
pub open spec fn reply_effect<C>(pre:&RaftCore<C>,post:&RaftCore<C>,peer:u16,
    term:u64,last:u64,success:bool) -> bool {
    &&& unchanged_data(pre,post)
    &&& post.election_term_==pre.election_term_
    &&& post.peer_sites_==pre.peer_sites_ && post.peers_.spec_len()==pre.peers_.spec_len()
    &&& post.current_term_>=pre.current_term_
    &&& (post.current_term_>pre.current_term_ ==> post.current_term_==term
        && post.role_view() is Follower && post.vote_for_==RAFT_SERVER_INVALID_SITE_ID)
    &&& (post.current_term_==pre.current_term_ ==> post.vote_for_==pre.vote_for_
        && post.role_view()==pre.role_view())
    &&& (forall|o:int| 0<=o<post.peers_.spec_len() ==> {
        let before=pre.peers_.spec_match(o);
        let after=#[trigger] post.peers_.spec_match(o);
        after <= before || pre.peer_sites_@[o]==peer && pre.is_leader_ && term==pre.current_term_
            && success && after<=last
    })
}

pub proof fn reply_preserves_coverage<C>(pre:&RaftCore<C>,post:&RaftCore<C>,peer:u16,
    term:u64,last:u64,success:bool,matched:Map<u64,u64>)
    requires pre.inv(),post.inv(),reply_effect(pre,post,peer,term,last,success),progress_covered(pre,matched),
    ensures progress_covered(post,if pre.is_leader_ && success && term==pre.current_term_
        && last as int>crate::coupling::match_of(matched,peer as int) {matched.insert(peer as u64,last)} else {matched}),
{
    let grows=pre.is_leader_ && success && term==pre.current_term_ && last as int>crate::coupling::match_of(matched,peer as int);
    let m=if grows {matched.insert(peer as u64,last)} else {matched};
    assert forall|o:int| 0<=o<post.peers_.spec_len() implies
        (#[trigger] post.peers_.spec_match(o)) as int<=crate::coupling::match_of(m,post.peer_sites_@[o] as int) by {
        assert(pre.peers_.spec_match(o) as int <=crate::coupling::match_of(matched,pre.peer_sites_@[o] as int));
    }
}

pub proof fn commit_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,idx:u64,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),pre.gated_,pre.is_leader_,pre.log_entries_ok(),
        prefix.len()==pre.snapidx_,c.my_id==pre.site_id_ as int,
        crate::send_refinement::commit_frame(pre,post),post.commit_index_==idx,
        idx>pre.commit_index_,pre.raft_log_.spec_holds(idx as int),
        pre.raft_log_.view()[idx as int-pre.raft_log_.spec_base()].spec_term() as u64==pre.current_term_,
        count_ge(pre.peers_.spec_matches(),idx,pre.peers_.spec_len())
            >=pre.peers_.spec_len()-(pre.config_members_@.len()-1)/2,
        progress_covered(pre,matched),
    ensures cert::valid(cert::local(image(pre,prefix,meaning,conf,votes,matched,next),
        image(post,prefix,meaning,conf,votes,matched,next),c,
        ActionLabel::AdvanceCommitIndex {new_commit_index:idx as int},Seq::empty())),
        LAdvanceCommitIndex(image(pre,prefix,meaning,conf,votes,matched,next),
        image(post,prefix,meaning,conf,votes,matched,next),c,idx as int,Seq::empty()),
{
    pre.raft_log_.lemma_wf_bounds();
    let s=image(pre,prefix,meaning,conf,votes,matched,next);
    assert(pre.raft_log_.view()[idx as int-pre.raft_log_.spec_base()].spec_term()>=0);
    concrete_commit_quorum(pre,s,c,idx);
}
/// A shadow credit is created only by this exact current-term response. Native
/// backoff bookkeeping may stutter because the abstract next index is an
/// unconstrained send hint; it never supplies a commit quorum.
pub proof fn response_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,peer:u16,
    term:u64,last:u64,success:bool,prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),reply_effect(pre,post,peer,term,last,success),
        progress_covered(pre,matched),prefix.len()==pre.snapidx_,c.servers.contains(peer as int),
        success ==> last as int<=pre.raft_log_.spec_last_index(),
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=post.current_term_>pre.current_term_;
        let grows=pre.is_leader_ && success && term==pre.current_term_
            && last as int>crate::coupling::match_of(matched,peer as int);
        let m=if grows {matched.insert(peer as u64,last)} else {matched};
        let n=if grows {next.insert(peer as u64,u64_inc(last))} else {next};
        let done=image(post,prefix,meaning,conf,if raised {Set::empty()} else {votes},m,n);
        let response=LRaftMessage::AppendResponse {term:term as int,success,match_index:last as int,follower:peer as int,read_ctx:0};
        &&& (raised ==> cert::valid(cert::incoming(s,done,c,ActionLabel::StepDown {new_term:term as int},Seq::empty(),peer as int,response)))
        &&& (grows ==> cert::valid(cert::incoming(s,done,c,ActionLabel::HandleAppendResponse {
            resp_term:term as int,resp_success:true,resp_match_index:last as int,resp_follower:peer as int,
            follower:peer as u64,new_match_index:last},Seq::empty(),peer as int,response)))
        &&& progress_covered(post,m)
        &&& (raised ==> LStepDown(s,done,c,term as int,Seq::empty()))
        &&& (grows ==> LHandleAppendResponse(s,done,c,term as int,true,last as int,peer as int,
            peer as u64,last,Seq::empty()))
        &&& (!raised && !grows ==> done==s)
    }),
{
    pre.raft_log_.lemma_wf_bounds();
    reply_preserves_coverage(pre,post,peer,term,last,success,matched);
}

}
