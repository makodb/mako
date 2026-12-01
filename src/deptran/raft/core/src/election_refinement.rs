//! Physical campaign effects over permanent server identities.
use crate::*;
use crate::membership_coupling::*;
use glr::protocol::Raft::{types::*,raft::*,membership::*};
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::ActionLabel;
verus! {
pub open spec fn unchanged_data<C>(pre:&RaftCore<C>,post:&RaftCore<C>) -> bool {
    &&& post.raft_log_ == pre.raft_log_ && post.commit_index_ == pre.commit_index_
    &&& post.config_members_ == pre.config_members_ && post.site_id_ == pre.site_id_
    &&& post.snapidx_ == pre.snapidx_ && post.snapterm_ == pre.snapterm_
}
pub open spec fn started<C>(pre:&RaftCore<C>,post:&RaftCore<C>,r:CampaignStart) -> bool {
    &&& unchanged_data(pre,post)
    &&& post.peers_ == pre.peers_ && post.peer_sites_ == pre.peer_sites_
    &&& (r.started_ ==> {
        &&& !pre.is_leader_ && !pre.election_in_progress_
        &&& post.current_term_ == pre.current_term_+1
        &&& !post.is_leader_ && post.election_in_progress_
        &&& post.vote_for_ == pre.site_id_
        &&& post.election_term_ as int == post.current_term_
        &&& r.term_ == post.current_term_ && r.lst_idx_ as int == pre.raft_log_.spec_last_index()
        &&& r.lst_term_ as int == native_last_term(pre)
    })
    &&& (!r.started_ ==> post.current_term_ == pre.current_term_ && post.vote_for_ == pre.vote_for_
        && post.role_view() == pre.role_view())
}
pub open spec fn yes_received(voters:Seq<u16>,granted:Seq<bool>,id:u16) -> bool {
    exists|k:int| 0<=k<voters.len() && voters[k]==id && granted[k]
}
pub open spec fn settled<C>(pre:&RaftCore<C>,post:&RaftCore<C>,voters:Seq<u16>,granted:Seq<bool>,
    terms:Seq<i64>,term:u64,n:u64) -> bool {
    &&& unchanged_data(pre,post)
    &&& (post.peer_sites_==pre.peer_sites_ && post.peers_==pre.peers_
        || forall|o:int| 0<=o<post.peers_.spec_len() ==> #[trigger] post.peers_.spec_match(o)==0)
    &&& post.current_term_ >= pre.current_term_
    &&& (post.current_term_ > pre.current_term_ ==> {
        &&& post.role_view() is Follower && post.vote_for_ == RAFT_SERVER_INVALID_SITE_ID
        &&& exists|k:int| 0<=k<terms.len() && terms[k] as int == post.current_term_
    })
    &&& (post.current_term_ == pre.current_term_ ==> post.vote_for_ == pre.vote_for_)
    &&& (post.role_view() is Candidate ==> post.role_view() == pre.role_view())
    &&& (!pre.is_leader_ && post.is_leader_ ==> {
        &&& pre.role_view() is Candidate && term == pre.current_term_ && post.current_term_ == pre.current_term_
        &&& exists|yes:Set<u16>| yes.len() >= n as int/2
            && forall|id:u16| #[trigger] yes.contains(id) ==> yes_received(voters,granted,id)
        &&& forall|o:int| 0<=o<post.peers_.spec_len() ==> #[trigger] post.peers_.spec_match(o) == 0
    })
    &&& (pre.is_leader_ && post.is_leader_ ==> post.current_term_ == pre.current_term_)
}

pub proof fn start_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,r:CampaignStart,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),started(pre,post,r),pre.gated_,
        pre.site_id_ != RAFT_SERVER_INVALID_SITE_ID,c.my_id==pre.site_id_ as int,
        prefix.len()==pre.snapidx_,pre.snapidx_==0 ==> pre.snapterm_==0,
        prefix.len()>0 ==> prefix.last().term==pre.snapterm_,
        no_conf_entry_in(image(pre,prefix,meaning,conf,votes,matched,next),conf,pre.commit_index_ as int),
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let done=image(post,prefix,meaning,conf,
            if r.started_ {Set::empty().insert(c.my_id)} else {votes},matched,next);
        &&& (r.started_ ==> cert::valid(cert::local(s,done,c,ActionLabel::Timeout,
            seq![LRaftMessage::RequestVote {term:r.term_ as int,candidate:c.my_id,last_log_index:r.lst_idx_ as int,last_log_term:r.lst_term_ as int}])))
        &&& (r.started_ ==> LTimeout(s,done,c,seq![LRaftMessage::RequestVote {
            term:r.term_ as int,candidate:c.my_id,last_log_index:r.lst_idx_ as int,last_log_term:r.lst_term_ as int}])
            && timeout_ok(s,c))
        &&& (!r.started_ ==> done==s)
    }),
{
    ids_facts(pre.config_members_@);
    contents_last_term(pre,prefix,meaning);
}
pub open spec fn grants(voters:Seq<u16>,granted:Seq<bool>,k:int) -> Set<int>
    decreases k,
{
    if k<=0 {Set::empty()}
    else if granted[k-1] {grants(voters,granted,k-1).insert(voters[k-1] as int)}
    else {grants(voters,granted,k-1)}
}
pub proof fn grant_included(voters:Seq<u16>,granted:Seq<bool>,k:int,j:int)
    requires voters.len()==granted.len(),0<=j<k<=voters.len(),granted[j],
    ensures grants(voters,granted,k).contains(voters[j] as int),
    decreases k,
{
    if j<k-1 {grant_included(voters,granted,k-1,j);}
}
pub open spec fn with_grants(s:LState,voters:Seq<u16>,granted:Seq<bool>,k:int) -> LState {
    LState {votes_granted:s.votes_granted.union(grants(voters,granted,k)),..s}
}
#[verifier::opaque]
pub open spec fn grant_component(s:LState,c:LConstants,voters:Seq<u16>,granted:Seq<bool>,terms:Seq<i64>,i:int) -> bool {
    if granted[i] {
        &&& LReceiveVoteGranted(with_grants(s,voters,granted,i),with_grants(s,voters,granted,i+1),c,
            terms[i] as int,true,voters[i] as int,Seq::empty())
        &&& cert::valid(cert::incoming(with_grants(s,voters,granted,i),with_grants(s,voters,granted,i+1),c,
            ActionLabel::ReceiveVoteGranted {vote_term:terms[i] as int,vote_granted:true,voter:voters[i] as int},Seq::empty(),
            voters[i] as int,LRaftMessage::VoteResponse {term:terms[i] as int,granted:true,voter:voters[i] as int}))
    } else {with_grants(s,voters,granted,i+1)==with_grants(s,voters,granted,i)}
}
pub proof fn grant_step(s:LState,c:LConstants,voters:Seq<u16>,granted:Seq<bool>,terms:Seq<i64>,i:int)
    requires s.role is Candidate,0<=i<voters.len(),voters.len()==granted.len(),voters.len()==terms.len(),
        c.servers.contains(voters[i] as int),
        granted[i] ==> terms[i] as int==s.current_term,
    ensures grant_component(s,c,voters,granted,terms,i),
{
    reveal(grant_component);
    assert(s.votes_granted.union(grants(voters,granted,i+1)) =~=
        if granted[i] {s.votes_granted.union(grants(voters,granted,i)).insert(voters[i] as int)}
        else {s.votes_granted.union(grants(voters,granted,i))});
}

/// The actual winning branch counts distinct permanent identities. Every
/// abstract grant below is backed by an input reply at the campaign's term.
pub proof fn winning_settlement<C>(pre:&RaftCore<C>,post:&RaftCore<C>,
    voters:Seq<u16>,granted:Seq<bool>,terms:Seq<i64>,term:u64,n:u64,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),settled(pre,post,voters,granted,terms,term,n),
        !pre.is_leader_,post.is_leader_,pre.gated_,pre.site_id_ != RAFT_SERVER_INVALID_SITE_ID,
        voters.len()==granted.len(),voters.len()==terms.len(),
        crate::coupling::settle_inputs_ok(pre,voters,granted,terms,term,n),
        ids(pre.config_members_@).subset_of(c.servers),c.my_id==pre.site_id_ as int,
        votes.contains(c.my_id),
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let tallied=with_grants(s,voters,granted,voters.len() as int);
        let done=image(post,prefix,meaning,conf,tallied.votes_granted,Map::empty(),Map::empty());
        &&& cert::valid(cert::local(tallied,done,c,ActionLabel::BecomeLeader,Seq::empty()))
        &&& LBecomeLeader(tallied,done,c,Seq::empty())
        &&& progress_covered(post,Map::empty())
        &&& (forall|i:int| 0<=i<voters.len() ==> #[trigger] grant_component(s,c,voters,granted,terms,i)
            && (granted[i] ==> terms[i] as int==s.current_term))
    }),
{
    ids_facts(pre.config_members_@);
    let yes=choose|yes:Set<u16>| yes.len() >= n as int/2
        && forall|id:u16| #[trigger] yes.contains(id) ==> yes_received(voters,granted,id);
    let full=votes.union(grants(voters,granted,voters.len() as int));
    assert forall|id:u16| #[trigger] yes.contains(id) implies
        pre.config_members_@.contains(id) && id!=pre.site_id_ && full.contains(id as int) by {
        let k=choose|k:int| 0<=k<voters.len() && voters[k]==id && granted[k];
        grant_included(voters,granted,voters.len() as int,k);
    }
    concrete_election_quorum(pre.config_members_@,pre.site_id_,yes,full);
    let s=image(pre,prefix,meaning,conf,votes,matched,next);
    assert forall|i:int| 0<=i<voters.len() implies #[trigger] grant_component(s,c,voters,granted,terms,i)
        && (granted[i] ==> terms[i] as int==s.current_term) by {
        assert(ids(pre.config_members_@).contains(voters[i] as int));
        grant_step(s,c,voters,granted,terms,i);
    }
}

/// A discarded, lost, timed-out or rolled-back campaign cannot manufacture a
/// leader. A higher-term reply is retained as the trigger of StepDown.
pub proof fn nonwinning_settlement<C>(pre:&RaftCore<C>,post:&RaftCore<C>,
    voters:Seq<u16>,granted:Seq<bool>,terms:Seq<i64>,term:u64,n:u64,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),settled(pre,post,voters,granted,terms,term,n),
        !(!pre.is_leader_ && post.is_leader_),progress_covered(pre,matched),
        voters.len()==terms.len(),granted.len()==terms.len(),
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=post.current_term_>pre.current_term_;
        let aside=!raised && post.role_view() is Follower;
        let done=image(post,prefix,meaning,conf,if raised || aside {Set::empty()} else {votes},matched,next);
        &&& progress_covered(post,matched)
        &&& (raised ==> LStepDown(s,done,c,post.current_term_ as int,Seq::empty())
            && exists|k:int| 0<=k<terms.len() && terms[k] as int==post.current_term_
                && cert::valid(cert::incoming(s,done,c,ActionLabel::StepDown {new_term:post.current_term_ as int},
                    Seq::empty(),voters[k] as int,LRaftMessage::VoteResponse {
                        term:terms[k] as int,granted:granted[k],voter:voters[k] as int})))
        &&& (aside ==> cert::valid(cert::local(s,done,c,ActionLabel::StepAside,Seq::empty())))
        &&& (aside ==> LStepAside(s,done,c,Seq::empty()))
        &&& (!raised && !aside ==> done==s)
    }),
{
    assert forall|o:int| 0<=o<post.peers_.spec_len() implies
        (#[trigger] post.peers_.spec_match(o)) as int<=crate::coupling::match_of(matched,post.peer_sites_@[o] as int) by {
        if post.peers_.spec_match(o)>0 {
            assert(pre.peers_.spec_match(o) as int<=crate::coupling::match_of(matched,pre.peer_sites_@[o] as int));
        }
    }
}

}
