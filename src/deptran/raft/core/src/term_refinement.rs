//! Term-only replies carry no replication credit. The pinned model represents
//! them as ShareCommit(0,0), as the original fixed-membership coupling does.
use crate::*;
use crate::membership_coupling::*;
use crate::history_composition as cert;
use glr::protocol::Raft::{types::*,ghost_log::{ActionLabel,msg_term}};
use vstd::prelude::*;
verus! {
pub open spec fn observed<C>(pre:&RaftCore<C>,post:&RaftCore<C>,term:u64)->bool {
    &&& crate::election_refinement::unchanged_data(pre,post)
    &&& post.peer_sites_==pre.peer_sites_ && post.peers_==pre.peers_
    &&& (term<=pre.current_term_ ==> post.current_term_==pre.current_term_
        && post.role_view()==pre.role_view() && post.vote_for_==pre.vote_for_)
    &&& (term>pre.current_term_ ==> post.current_term_==term
        && post.role_view() is Follower && post.vote_for_==RAFT_SERVER_INVALID_SITE_ID)
}
pub proof fn current_term_notice<C>(core:&RaftCore<C>,reported:u64,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires reported==core.current_term_,
    ensures ({let s=image(core,prefix,meaning,conf,votes,matched,next);
        cert::valid(cert::local(s,s,c,ActionLabel::ShareCommit {commit:0,commit_term:0},
            seq![LRaftMessage::CommitInfo {term:reported as int,commit:0,commit_term:0}]))}),
{}
pub proof fn observation_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,term:u64,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,source:int,message:LRaftMessage)
    requires observed(pre,post,term),msg_term(message)==term as int,
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=term>pre.current_term_;
        let done=image(post,prefix,meaning,conf,if raised {Set::empty()} else {votes},matched,next);
        &&& (raised ==> cert::valid(cert::incoming(s,done,c,ActionLabel::StepDown {new_term:term as int},Seq::empty(),source,message)))
        &&& (!raised ==> cert::valid(cert::quiet(s,done,c)))
    }),
{}
}
