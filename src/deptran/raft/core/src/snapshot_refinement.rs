//! Physical snapshot effects, separate from the host's durable image contract.
use crate::*;
use crate::membership_coupling::*;
use glr::protocol::Raft::{types::*,raft::*,membership::*};
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::{ActionLabel,msg_term};
verus! {
pub open spec fn point<C>(core:&RaftCore<C>,index:u64,term:i64) -> bool {
    index>0 && if index==core.snapidx_ {term==core.snapterm_} else {
        core.raft_log_.spec_holds(index as int)
            && core.raft_log_.view()[index as int-core.raft_log_.spec_base()].spec_term()==term
    }
}
pub open spec fn control_frame<C>(pre:&RaftCore<C>,post:&RaftCore<C>) -> bool {
    &&& post.current_term_==pre.current_term_ && post.vote_for_==pre.vote_for_
    &&& post.role_view()==pre.role_view() && post.election_term_==pre.election_term_
    &&& post.site_id_==pre.site_id_ && post.config_members_==pre.config_members_
    &&& post.peers_==pre.peers_ && post.peer_sites_==pre.peer_sites_
}
pub open spec fn created<C>(pre:&RaftCore<C>,post:&RaftCore<C>,index:u64,term:i64,taken:bool) -> bool {
    if !taken {control_frame(pre,post) && post.commit_index_==pre.commit_index_
        && post.snapidx_==pre.snapidx_ && post.snapterm_==pre.snapterm_ && post.raft_log_==pre.raft_log_} else {
        &&& control_frame(pre,post) && post.commit_index_==pre.commit_index_
        &&& pre.snapidx_<=index<=pre.commit_index_ && point(pre,index,term)
        &&& post.snapidx_==index && post.snapterm_==term
        &&& post.raft_log_.view()==pre.raft_log_.view().skip(index as int+1-pre.raft_log_.spec_base())
    }
}
pub open spec fn installed<C>(pre:&RaftCore<C>,post:&RaftCore<C>,index:u64,term:u64,taken:bool,retain:bool) -> bool {
    if !taken {control_frame(pre,post) && post.commit_index_==pre.commit_index_
        && post.snapidx_==pre.snapidx_ && post.snapterm_==pre.snapterm_ && post.raft_log_==pre.raft_log_} else {
        &&& control_frame(pre,post) && pre.role_view() is Follower
        &&& pre.commit_index_<index<raft_index_limit() && term<=pre.current_term_
        &&& post.snapidx_==index && post.snapterm_ as int==term && post.commit_index_==index
        &&& retain == (pre.raft_log_.spec_holds(index as int)
            && pre.raft_log_.view()[index as int-pre.raft_log_.spec_base()].spec_has_value()
            && pre.raft_log_.view()[index as int-pre.raft_log_.spec_base()].spec_term() as u64==term)
        &&& post.raft_log_.view()==if retain {pre.raft_log_.view().skip(index as int+1-pre.raft_log_.spec_base())} else {Seq::empty()}
    }
}

pub proof fn checkpoint_preserves_image<C>(pre:&RaftCore<C>,post:&RaftCore<C>,index:u64,term:i64,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>)
    requires pre.inv(),post.inv(),created(pre,post,index,term,true),prefix.len()==pre.snapidx_,
        prefix.len()>0 ==> prefix.last().term==pre.snapterm_,
    ensures ({
        let log=contents(pre,prefix,meaning);
        &&& image(post,log.take(index as int),meaning,conf,votes,matched,next)
            == image(pre,prefix,meaning,conf,votes,matched,next)
        &&& log[index-1].term==term as int
    }),
{
    pre.raft_log_.lemma_wf_bounds();
    let log=contents(pre,prefix,meaning);
    if index==pre.snapidx_ {assert(log[index-1]==prefix.last());}
    assert(contents(post,log.take(index as int),meaning) =~= log);
}

pub open spec fn contact<C>(pre:&RaftCore<C>,post:&RaftCore<C>,term:u64,index:u64,r:(u64,bool,bool)) -> bool {
    &&& crate::election_refinement::unchanged_data(pre,post)
    &&& post.peers_==pre.peers_ && post.peer_sites_==pre.peer_sites_
    &&& post.election_term_==pre.election_term_ && post.current_term_>=pre.current_term_
    &&& (post.current_term_>pre.current_term_ ==> post.current_term_==term
        && post.role_view() is Follower && post.vote_for_==RAFT_SERVER_INVALID_SITE_ID)
    &&& (post.current_term_==pre.current_term_ ==> post.vote_for_==pre.vote_for_
        && (post.role_view()==pre.role_view() || post.role_view() is Follower))
    &&& (r.0==0 || r.0==post.current_term_)
    &&& (r.1 ==> post.role_view() is Follower && post.current_term_==term)
    &&& (r.0!=0 && r.1 && !r.2 ==> index<=post.commit_index_)
    &&& (r.2 ==> post.commit_index_<index)
}

pub proof fn contact_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,term:u64,index:u64,r:(u64,bool,bool),
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,sender:int,request:LRaftMessage)
    requires contact(pre,post,term,index,r),msg_term(request)==term as int,
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=post.current_term_>pre.current_term_;
        let aside=!raised && post.role_view()!=pre.role_view();
        let middle=if raised {crate::coupling::stepped_down(s,term as int)} else {s};
        let done=image(post,prefix,meaning,conf,if raised || aside {Set::empty()} else {votes},matched,next);
        &&& (raised ==> cert::valid(cert::incoming(s,middle,c,ActionLabel::StepDown {new_term:term as int},Seq::empty(),sender,request)))
        &&& (aside ==> cert::valid(cert::local(middle,done,c,ActionLabel::StepAside,Seq::empty())))
        &&& (raised ==> LStepDown(s,middle,c,term as int,Seq::empty()))
        &&& (aside ==> LStepAside(middle,done,c,Seq::empty()))
        &&& (!aside ==> done==middle)
    }),
{}

/// The atomic durable record supplies the exact term/vote/log/configuration
/// restored by restore_with_membership_history. Volatile follower progress may
/// start empty; the logical record of prior acknowledgements can be retained.
pub proof fn recovered_image<C>(core:&RaftCore<C>,durable:LState,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),c:LConstants)
    requires core.role_view() is Follower,
        core.current_term_ as int==durable.current_term,
        (core.vote_for_!=RAFT_SERVER_INVALID_SITE_ID)==durable.has_voted,
        (if core.vote_for_==RAFT_SERVER_INVALID_SITE_ID {0int} else {core.vote_for_ as int})==durable.voted_for,
        core.commit_index_ as int==durable.commit_index,
        contents(core,prefix,meaning)==durable.log,
        ids(core.config_members_@)==durable.config,durable.outgoing==Set::<int>::empty(),
        forall|o:int| 0<=o<core.peers_.spec_len() ==> #[trigger] core.peers_.spec_match(o)==0,
    ensures cert::valid(cert::local(durable,image(core,prefix,meaning,durable.conf_index,Set::empty(),
            durable.match_index,durable.next_index),c,ActionLabel::StepAside,Seq::empty())),
        LStepAside(durable,image(core,prefix,meaning,durable.conf_index,Set::empty(),
        durable.match_index,durable.next_index),c,Seq::empty()),
        progress_covered(core,durable.match_index),
{}
/// The install's logical log either retains the complete old history or takes
/// the authenticated snapshot prefix. This does not infer row correctness from
/// a matching boundary alone; the durable snapshot/codec contract supplies it.
pub proof fn installed_contents<C>(pre:&RaftCore<C>,post:&RaftCore<C>,index:u64,term:u64,retain:bool,
    prefix:Seq<LLogEntry>,incoming:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange))
    requires pre.inv(),post.inv(),pre.log_entries_ok(),installed(pre,post,index,term,true,retain),
        prefix.len()==pre.snapidx_,incoming.len()==index,
    ensures ({
        let before=contents(pre,prefix,meaning);
        let saved=if retain {before.take(index as int)} else {incoming};
        &&& retain==(index<=before.len() && before[index-1].term==term as int)
        &&& contents(post,saved,meaning)==if retain {before} else {incoming}
    }),
{
    pre.raft_log_.lemma_wf_bounds();
    if pre.raft_log_.spec_holds(index as int) {
        assert(pre.raft_log_.view()[index as int-pre.raft_log_.spec_base()].spec_has_value());
        assert(pre.raft_log_.view()[index as int-pre.raft_log_.spec_base()].spec_term()>=0);
    }
    let before=contents(pre,prefix,meaning);
    if retain {assert(contents(post,before.take(index as int),meaning) =~= before);}
}

pub proof fn replaced_snapshot_refines<C>(pre:&RaftCore<C>,loaded:&RaftCore<C>,post:&RaftCore<C>,
    index:u64,term:u64,prefix:Seq<LLogEntry>,incoming:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,sender:int)
    requires pre.inv(),loaded.inv(),post.inv(),pre.log_entries_ok(),
        installed(pre,loaded,index,term,true,false),
        crate::membership::installation_frame(loaded,post,post.config_members_@),
        prefix.len()==pre.snapidx_,incoming.len()==index,incoming[index-1].term==term as int,
        ids(post.config_members_@)==prefix_config(c,incoming).0,
        prefix_config(c,incoming).1==Set::<int>::empty(),votes==Set::<int>::empty(),
    ensures cert::valid(cert::incoming(image(pre,prefix,meaning,conf,votes,matched,next),
        image(post,incoming,meaning,last_conf_index(incoming),votes,matched,next),c,
        ActionLabel::InstallSnapshot {term:pre.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming},
        seq![LRaftMessage::AppendResponse {term:pre.current_term_ as int,success:true,match_index:index as int,follower:c.my_id,read_ctx:0}],
        sender,LRaftMessage::Snapshot {term:pre.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming})),
        LInstallSnapshot(image(pre,prefix,meaning,conf,votes,matched,next),
        image(post,incoming,meaning,last_conf_index(incoming),votes,matched,next),c,
        pre.current_term_ as int,index as int,term as int,incoming,
        seq![LRaftMessage::AppendResponse {term:pre.current_term_ as int,success:true,
            match_index:index as int,follower:c.my_id,read_ctx:0}]),
{
    installed_contents(pre,loaded,index,term,false,prefix,incoming,meaning);
    assert(contents(loaded,incoming,meaning)==contents(post,incoming,meaning));
    let s=image(pre,prefix,meaning,conf,votes,matched,next);
    let done=image(post,incoming,meaning,last_conf_index(incoming),votes,matched,next);
    assert(done==LState {log:incoming,commit_index:index as int,config:prefix_config(c,incoming).0,
        outgoing:prefix_config(c,incoming).1,conf_index:last_conf_index(incoming),..s});
    assert(install_reply_match(done,index as int,index as int));

}

/// When the boundary matches, the pinned install retains the old logical log.
/// The host's one descriptor replacement then corresponds to applying each
/// committed configuration entry through the snapshot boundary in order.
pub proof fn retained_snapshot_refines<C>(pre:&RaftCore<C>,loaded:&RaftCore<C>,post:&RaftCore<C>,
    index:u64,term:u64,prefix:Seq<LLogEntry>,incoming:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,sender:int)
    requires pre.inv(),loaded.inv(),post.inv(),pre.log_entries_ok(),
        installed(pre,loaded,index,term,true,true),
        crate::membership::installation_frame(loaded,post,post.config_members_@),
        prefix.len()==pre.snapidx_,incoming.len()==index,incoming[index-1].term==term as int,
        ({let s=image(pre,prefix,meaning,conf,Set::empty(),matched,next);
            s==crate::configuration_replay::applied_through(s,c,pre.commit_index_ as int)}),
        ids(post.config_members_@)==prefix_config(c,contents(pre,prefix,meaning).take(index as int)).0,
        prefix_config(c,contents(pre,prefix,meaning).take(index as int)).1==Set::<int>::empty(),
    ensures ({
        let s=image(pre,prefix,meaning,conf,Set::empty(),matched,next);
        let middle=LState {commit_index:index as int,..s};
        let done=image(post,s.log.take(index as int),meaning,last_conf_index(s.log.take(index as int)),Set::empty(),matched,next);
        &&& cert::valid(cert::incoming(s,middle,c,
            ActionLabel::InstallSnapshot {term:pre.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming},
            seq![LRaftMessage::AppendResponse {term:pre.current_term_ as int,success:true,match_index:index as int,follower:c.my_id,read_ctx:0}],
            sender,LRaftMessage::Snapshot {term:pre.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming}))
        &&& LInstallSnapshot(s,middle,c,pre.current_term_ as int,index as int,term as int,incoming,
            seq![LRaftMessage::AppendResponse {term:pre.current_term_ as int,success:true,
                match_index:index as int,follower:c.my_id,read_ctx:0}])
        &&& done==crate::configuration_replay::applied_through(middle,c,index as int)
        &&& middle==crate::configuration_replay::applied_through(middle,c,pre.commit_index_ as int)
        &&& committed_confs_applied(done)
    }),
{
    installed_contents(pre,loaded,index,term,true,prefix,incoming,meaning);
    let s=image(pre,prefix,meaning,conf,Set::empty(),matched,next);
    let middle=LState {commit_index:index as int,..s};
    assert(contents(post,s.log.take(index as int),meaning)==s.log);
    assert(install_reply_match(middle,index as int,index as int));
    crate::configuration_replay::replay_all(middle,c,pre.commit_index_ as int,index as int);
}

/// A current-term snapshot already covered by commit is acknowledged through
/// that exact boundary. Refusals with no acknowledgement use term notices.
pub proof fn covered_snapshot_refines<C>(core:&RaftCore<C>,index:u64,term:u64,incoming:Seq<LLogEntry>,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,sender:int)
    requires core.role_view() is Follower,0<index<=core.commit_index_,
        incoming.len()==index,incoming[index-1].term==term as int,
    ensures ({let s=image(core,prefix,meaning,conf,votes,matched,next);
        cert::valid(cert::incoming(s,s,c,ActionLabel::InstallSnapshot {
            term:core.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming},
            seq![LRaftMessage::AppendResponse {term:core.current_term_ as int,success:true,match_index:index as int,follower:c.my_id,read_ctx:0}],
            sender,LRaftMessage::Snapshot {term:core.current_term_ as int,index:index as int,snap_term:term as int,prefix:incoming}))}),
{
    let s=image(core,prefix,meaning,conf,votes,matched,next);
    assert(install_reply_match(s,index as int,index as int));
}

}
