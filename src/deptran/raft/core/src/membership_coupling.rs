//! Stable-identity correspondence for the concrete membership extension.
//! Unlike the fixed-membership coupling, identities are actual u16 server IDs.
use crate::*;
use crate::membership::*;
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::ActionLabel;
use glr::protocol::Raft::{types::*, raft::*, membership::*};

verus! {
pub open spec fn ids(m: Seq<u16>) -> Set<int> {
    Set::<int>::range(0, m.len() as int).map(|i:int| m[i] as int)
}

pub proof fn ids_facts(m: Seq<u16>)
    requires sites_sorted(m),
    ensures ids(m).len() == m.len(),
        forall|site:u16| #[trigger] ids(m).contains(site as int) <==> m.contains(site),
{
    broadcast use Set::lemma_map_contains;
    let r = Set::<int>::range(0,m.len() as int);
    let f = |i:int| m[i] as int;
    vstd::set_lib::lemma_int_range(0,m.len() as int);
    assert(r.injective_on(f)) by {
        assert forall|i:int,j:int| r.contains(i) && r.contains(j) && #[trigger] f(i) == #[trigger] f(j)
            implies i == j by {
            if i < j { assert(m[i] < m[j]); }
            if j < i { assert(m[j] < m[i]); }
        }
    }
    vstd::set_lib::lemma_map_size(r,ids(m),f);
    assert forall|site:u16| #[trigger] ids(m).contains(site as int) <==> m.contains(site) by {
        if ids(m).contains(site as int) {
            let i = choose|i:int| r.contains(i) && f(i) == site as int;
        } else if m.contains(site) {
            let i = choose|i:int| 0 <= i < m.len() && m[i] == site;
            assert(r.contains(i));
        }
    }
}

/// Concrete follower progress is a lower bound on authenticated replies in the
/// protocol image. Non-voter learner replies may exist in the image but cannot
/// enter a concrete quorum until their identity becomes a voter.
pub open spec fn progress_covered<C>(core:&RaftCore<C>, observed:Map<u64,u64>) -> bool {
    forall|o:int| 0 <= o < core.peers_.spec_len() ==>
        (#[trigger] core.peers_.spec_match(o)) as int
            <= crate::coupling::match_of(observed,core.peer_sites_@[o] as int)
}

pub proof fn installed_progress_is_covered<C>(post:&RaftCore<C>, observations:Seq<MemberProgress>,
    shadow:Map<u64,u64>)
    requires post.inv(), progress_backed(post.peers_,post.peer_sites_@,observations),
        forall|k:int| 0 <= k < observations.len() ==> (#[trigger] observations[k]).matched as int
            <= crate::coupling::match_of(shadow,observations[k].site as int),
    ensures progress_covered(post,shadow.restrict(ids(post.config_members_@).map(|id:int| id as u64))),
        match_shrunk(shadow.restrict(ids(post.config_members_@).map(|id:int| id as u64)),shadow),
{
    ids_facts(post.config_members_@);
    let kept = ids(post.config_members_@).map(|id:int| id as u64);
    assert forall|o:int| 0 <= o < post.peers_.spec_len() implies
        (#[trigger] post.peers_.spec_match(o)) as int
            <= crate::coupling::match_of(shadow.restrict(kept),post.peer_sites_@[o] as int) by {
        let site = post.peer_sites_@[o];
        assert(ids(post.config_members_@).contains(site as int));
        assert(kept.contains(site as u64));
        if post.peers_.spec_match(o) > 0 {
            let k = choose|k:int| 0 <= k < observations.len() && observations[k].site == site
                && observations[k].matched == post.peers_.spec_match(o);
        }
    }
}

/// The same count_ge threshold that the production PeerTable computes implies
/// a quorum over *current stable identities*, including after all bootstrap
/// voters have left. No fixed rank or initial-configuration size appears here.
pub proof fn concrete_commit_quorum<C>(core:&RaftCore<C>,s:LState,c:LConstants,idx:u64)
    requires core.inv(), core.gated_, core.is_leader_, idx >= 1,
        s.config == ids(core.config_members_@), s.outgoing == Set::<int>::empty(),
        c.my_id == core.site_id_ as int, progress_covered(core,s.match_index),
        count_ge(core.peers_.spec_matches(),idx,core.peers_.spec_len())
            >= core.peers_.spec_len() - (core.config_members_@.len()-1)/2,
    ensures commit_quorum_ok(s,c,idx as int),
{
    broadcast use Set::lemma_map_contains;
    ids_facts(core.config_members_@);
    let ms = core.peers_.spec_matches();
    core.peers_.lemma_matches();
    let n = core.peers_.spec_len();
    crate::coupling::lemma_ge_ords(ms,idx,n);
    let ords = crate::coupling::ge_ords(ms,idx,n);
    let f = |o:int| core.peer_sites_@[o] as int;
    let peers = ords.map(f);
    assert(ords.injective_on(f)) by {
        assert forall|a:int,b:int| ords.contains(a) && ords.contains(b) && #[trigger] f(a) == #[trigger] f(b)
            implies a == b by {
            if a < b { assert(core.peer_sites_@[a] < core.peer_sites_@[b]); }
            if b < a { assert(core.peer_sites_@[b] < core.peer_sites_@[a]); }
        }
    }
    vstd::set_lib::lemma_map_size(ords,peers,f);
    let me = core.site_id_ as int;
    assert(!peers.contains(me)) by {
        if peers.contains(me) { let o = choose|o:int| ords.contains(o) && f(o) == me; }
    }
    let q = peers.insert(me);
    let replicators = replicator_set(s,c,idx as int);
    assert(q.subset_of(replicators)) by {
        assert forall|id:int| q.contains(id) implies replicators.contains(id) by {
            if id != me {
                let o = choose|o:int| ords.contains(o) && f(o) == id;
                assert(ms[o] == core.peers_.spec_match(o));
                assert(ids(core.config_members_@).contains(core.peer_sites_@[o] as int));
            }
        }
    }
    vstd::set_lib::lemma_len_subset(q,replicators);
    assert(replicators.intersect(s.config) =~= replicators);
}

pub proof fn concrete_election_quorum(cfg:Seq<u16>,me:u16,yes:Set<u16>,votes:Set<int>)
    requires sites_sorted(cfg),cfg.contains(me),yes.len() >= cfg.len() as int/2,
        forall|id:u16| yes.contains(id) ==> cfg.contains(id) && id != me,
        votes.contains(me as int),
        forall|id:u16| #[trigger] yes.contains(id) ==> votes.contains(id as int),
    ensures majority_of(votes,ids(cfg)),
{
    broadcast use Set::lemma_map_contains;
    ids_facts(cfg);
    let f = |id:u16| id as int;
    let peers = yes.map(f);
    assert(yes.injective_on(f));
    vstd::set_lib::lemma_map_size(yes,peers,f);
    assert(!peers.contains(me as int));
    let q = peers.insert(me as int);
    assert(q.subset_of(votes.intersect(ids(cfg)))) by {
        assert forall|id:int| q.contains(id) implies votes.intersect(ids(cfg)).contains(id) by {
            if id != me as int { let peer = choose|peer:u16| yes.contains(peer) && peer as int == id; }
        }
    }
    vstd::set_lib::lemma_len_subset(q,votes.intersect(ids(cfg)));
}

/// Interpretation is a pure function of the actual command. A codec supplies
/// the same interpretation on every replica; compacted history is supplied by
/// the durable snapshot contract. This theorem is parametric in both.
pub open spec fn contents<C>(core:&RaftCore<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange)) -> Seq<LLogEntry> {
    prefix + core.raft_log_.view().map_values(|entry:RaftEntry<C>| LLogEntry {
        term:entry.spec_term() as int,value:meaning(entry.spec_cmd()).0,
        change:meaning(entry.spec_cmd()).1,
    })
}

pub open spec fn image<C>(core:&RaftCore<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,
    matched:Map<u64,u64>,next:Map<u64,u64>) -> LState {
    LState {
        current_term:core.current_term_ as int, role:core.role_view(),
        has_voted:core.vote_for_ != RAFT_SERVER_INVALID_SITE_ID,
        voted_for:if core.vote_for_ == RAFT_SERVER_INVALID_SITE_ID {0} else {core.vote_for_ as int},
        log:contents(core,prefix,meaning),commit_index:core.commit_index_ as int,
        votes_granted:votes,match_index:matched,next_index:next,
        config:ids(core.config_members_@),outgoing:Set::empty(),conf_index:conf,
        pending_reads:Seq::empty(),served_ctxs:Set::empty(),
    }
}

pub open spec fn commit_message(info: CommitInfo) -> LRaftMessage {
    LRaftMessage::CommitInfo { term: info.term as int, commit: info.index as int,
        commit_term: info.entry_term as int }
}

/// The position a retired voter reports comes from its committed prefix.
/// The sender may already have compacted exactly through this position.
pub proof fn share_commit_refines<C>(core:&RaftCore<C>,info:CommitInfo,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires core.inv(),core.log_entries_ok(),core.snapterm_>=0,shared(core,info),
        prefix.len()==core.snapidx_,prefix.len()>0 ==> prefix.last().term==core.snapterm_,
    ensures ({
        let s=image(core,prefix,meaning,conf,votes,matched,next);
        cert::valid(cert::local(s,s,c,ActionLabel::ShareCommit {
            commit:info.index as int,commit_term:info.entry_term as int},seq![commit_message(info)]))
    }),
{
    core.raft_log_.lemma_wf_bounds();
    let i=info.index as int;
    if i==core.snapidx_ {
        assert(contents(core,prefix,meaning)[i-1]==prefix.last());
    } else {
        assert(core.raft_log_.view()[i-core.raft_log_.spec_base()].spec_term()>=0);
    }
}

/// The receive certificate consumes that exact message. No election or
/// replication evidence is attributed to the peer that refused the vote.
pub proof fn learn_commit_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,source:int,info:CommitInfo,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),pre.log_entries_ok(),prefix.len()==pre.snapidx_,
        can_learn(pre,info,true),*post==(RaftCore {commit_index_:info.index,..*pre}),
    ensures cert::valid(cert::incoming(image(pre,prefix,meaning,conf,votes,matched,next),
        image(post,prefix,meaning,conf,votes,matched,next),c,ActionLabel::LearnCommit {
            info_term:info.term as int,commit:info.index as int,commit_term:info.entry_term as int},
        Seq::empty(),source,commit_message(info))),
{
    pre.raft_log_.lemma_wf_bounds();
    assert(pre.raft_log_.view()[info.index as int-pre.raft_log_.spec_base()].spec_term()>=0);
}

/// The actual install_voters postcondition refines the pinned apply action,
/// followed by StepAside when installation cancels a campaign or removes the
/// leader. It preserves the *physical* log, term, saved vote and commit index.
pub proof fn concrete_installation_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,
    observations:Seq<MemberProgress>,prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),
    conf:int,index:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires
        pre.inv(),post.inv(),installation_frame(pre,post,post.config_members_@),
        progress_backed(post.peers_,post.peer_sites_@,observations),
        forall|k:int| 0 <= k < observations.len() ==> (#[trigger] observations[k]).matched as int
            <= crate::coupling::match_of(matched,observations[k].site as int),
        0 <= conf < index <= pre.commit_index_ <= contents(pre,prefix,meaning).len(),
        conf_entry_at(image(pre,prefix,meaning,conf,votes,matched,next),index),
        no_conf_entry_in(image(pre,prefix,meaning,conf,votes,matched,next),conf,index-1),
        conf == 0 ==> ids(pre.config_members_@) == c.init_config,
        config_after(ids(pre.config_members_@),Set::empty(),contents(pre,prefix,meaning)[index-1].change)
            == ids(post.config_members_@),
        outgoing_after(ids(pre.config_members_@),Set::empty(),contents(pre,prefix,meaning)[index-1].change)
            == Set::<int>::empty(),
    ensures
        ({
            let s = image(pre,prefix,meaning,conf,votes,matched,next);
            let retained = matched.restrict(ids(post.config_members_@).map(|id:int| id as u64));
            let applied = LState {config:ids(post.config_members_@),conf_index:index,
                match_index:retained,..s};
            let done = image(post,prefix,meaning,index,
                if post.is_leader_ {votes} else {Set::empty()},retained,next);
            &&& cert::valid(cert::local(s,applied,c,ActionLabel::ApplyConfChange {conf_index:index},Seq::empty()))
            &&& (!post.is_leader_ ==> cert::valid(cert::local(applied,done,c,ActionLabel::StepAside,Seq::empty())))
            &&& LApplyConfChange(s,applied,c,index,Seq::empty())
            &&& (post.is_leader_ ==> done == applied)
            &&& (!post.is_leader_ ==> LStepAside(applied,done,c,Seq::empty()))
            &&& progress_covered(post,retained)
            &&& done.log == s.log
            &&& done.current_term == s.current_term && done.voted_for == s.voted_for
            &&& done.has_voted == s.has_voted && done.commit_index == s.commit_index
        }),
{
    installed_progress_is_covered(post,observations,matched);
    assert(contents(pre,prefix,meaning) == contents(post,prefix,meaning));
}


pub open spec fn native_last_term<C>(core:&RaftCore<C>) -> int {
    if core.raft_log_.view().len() == 0 {core.snapterm_ as int}
    else {core.raft_log_.view().last().spec_term() as int}
}

/// Exact physical effect of RequestVote, independent of fixed-rank ghost logs
/// and of whether the sender belongs to this replica's older configuration.
pub open spec fn vote_effect<C>(pre:&RaftCore<C>,post:&RaftCore<C>,stopped:bool,
    voter:bool,id:u16,term:i64,last:u64,last_term:i64,granted:bool,reply:i64) -> bool {
    let raised = crate::coupling::vote_steps(stopped,voter,term,last_term,pre.current_term_);
    &&& (raised ==> term as int > pre.current_term_ && post.current_term_ as int == term
        && !post.is_leader_ && !post.election_in_progress_)
    &&& (!raised ==> post.current_term_ == pre.current_term_)
    &&& post.vote_for_ == (if granted {id} else if raised {RAFT_SERVER_INVALID_SITE_ID} else {pre.vote_for_})
    &&& (granted && !raised ==> term as int == pre.current_term_
        && (pre.vote_for_ == RAFT_SERVER_INVALID_SITE_ID || pre.vote_for_ == id)
        && !post.is_leader_ && post.election_in_progress_ == pre.election_in_progress_)
    &&& (granted ==> last_term as int > native_last_term(pre)
        || last_term as int == native_last_term(pre) && last as int >= pre.raft_log_.spec_last_index())
    &&& (!granted && !raised ==> post.is_leader_ == pre.is_leader_
        && post.election_in_progress_ == pre.election_in_progress_)
    &&& reply as int == post.current_term_
    &&& post.election_term_ == pre.election_term_
    &&& post.raft_log_ == pre.raft_log_ && post.commit_index_ == pre.commit_index_
    &&& post.config_members_ == pre.config_members_ && post.site_id_ == pre.site_id_
    &&& post.snapterm_ == pre.snapterm_ && post.snapidx_ == pre.snapidx_
    &&& post.peers_ == pre.peers_ && post.peer_sites_ == pre.peer_sites_
}


pub proof fn contents_last_term<C>(core:&RaftCore<C>,prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange))
    requires core.inv(),prefix.len() == core.snapidx_,
        core.snapidx_ == 0 ==> core.snapterm_ == 0,
        prefix.len() > 0 ==> prefix.last().term == core.snapterm_,
    ensures contents(core,prefix,meaning).len() == core.raft_log_.spec_last_index(),
        (if contents(core,prefix,meaning).len() == 0 {0int} else {contents(core,prefix,meaning).last().term})
            == native_last_term(core),
{
    core.raft_log_.lemma_wf_bounds();
}

pub proof fn concrete_vote_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,
    stopped:bool,voter:bool,id:u16,term:i64,last:u64,last_term:i64,granted:bool,reply:i64,c:LConstants)
    requires pre.inv(),post.inv(),
        vote_effect(pre,post,stopped,voter,id,term,last,last_term,granted,reply),
        pre.site_id_ != RAFT_SERVER_INVALID_SITE_ID,
        id != RAFT_SERVER_INVALID_SITE_ID,id != pre.site_id_,
        !(pre.role_view() is Follower) ==> pre.vote_for_ == pre.site_id_,
        prefix.len() == pre.snapidx_, pre.snapidx_ == 0 ==> pre.snapterm_ == 0,
        prefix.len() > 0 ==> prefix.last().term == pre.snapterm_,
        c.my_id == pre.site_id_ as int,
    ensures ({
        let raised = crate::coupling::vote_steps(stopped,voter,term,last_term,pre.current_term_);
        let s = image(pre,prefix,meaning,conf,votes,matched,next);
        let middle = if raised {crate::coupling::stepped_down(s,term as int)} else {s};
        let done = image(post,prefix,meaning,conf,if raised {Set::empty()} else {votes},matched,next);
        let response = seq![LRaftMessage::VoteResponse {term:reply as int,granted,voter:c.my_id}];
        let request=LRaftMessage::RequestVote {term:term as int,candidate:id as int,last_log_index:last as int,last_log_term:last_term as int};
        &&& (raised ==> cert::valid(cert::incoming(s,middle,c,ActionLabel::StepDown {new_term:term as int},Seq::empty(),id as int,request)))
        &&& cert::valid(cert::incoming(middle,done,c,crate::coupling::vote_label(request,granted),response,id as int,request))
        &&& (raised ==> LStepDown(s,middle,c,term as int,Seq::empty()))
        &&& (granted ==> LGrantVote(middle,done,c,term as int,last_term as int,last as int,id as int,response)
            && candidate_log_ok(middle,last_term as int,last as int))
        &&& (!granted ==> LRejectVote(middle,done,c,term as int,last_term as int,last as int,id as int,response))
    }),
{
    contents_last_term(pre,prefix,meaning);
    let raised = crate::coupling::vote_steps(stopped,voter,term,last_term,pre.current_term_);
    if granted && !raised {
        assert(pre.vote_for_ != pre.site_id_);
        assert(pre.role_view() is Follower);
    }
}


pub open spec fn append_effect<C>(pre:&RaftCore<C>,post:&RaftCore<C>,cmd:C) -> bool {
    &&& post.raft_log_.view().len() > 0
    &&& post.raft_log_.view() == pre.raft_log_.view().push(post.raft_log_.view().last())
    &&& post.raft_log_.view().last().spec_cmd() == cmd
    &&& post.raft_log_.view().last().spec_term() as int == pre.current_term_
    &&& post.raft_log_.spec_base() == pre.raft_log_.spec_base()
    &&& post.current_term_ == pre.current_term_ && post.vote_for_ == pre.vote_for_
    &&& post.commit_index_ == pre.commit_index_ && post.config_members_ == pre.config_members_
    &&& post.is_leader_ == pre.is_leader_ && post.election_in_progress_ == pre.election_in_progress_
    &&& post.election_term_ == pre.election_term_ && post.site_id_ == pre.site_id_
    &&& post.snapterm_ == pre.snapterm_ && post.snapidx_ == pre.snapidx_
    &&& post.peers_ == pre.peers_ && post.peer_sites_ == pre.peer_sites_
}

pub proof fn concrete_append_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,cmd:C,
    prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,
    matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.is_leader_,append_effect(pre,post,cmd),
        !(meaning(cmd).1 is NoChange) ==> {
            &&& meaning(cmd).0 == 0
            &&& change_in_universe(c,meaning(cmd).1)
            &&& change_legal(ids(pre.config_members_@),Set::empty(),meaning(cmd).1)
            &&& confs_applied(image(pre,prefix,meaning,conf,votes,matched,next))
        },
    ensures ({
        let s = image(pre,prefix,meaning,conf,votes,matched,next);
        let done = image(post,prefix,meaning,conf,votes,matched,next);
        &&& cert::valid(cert::local(s,done,c,if meaning(cmd).1 is NoChange {
            ActionLabel::ClientRequest {value:meaning(cmd).0}
        } else {ActionLabel::ProposeConfChange {change:meaning(cmd).1}},Seq::empty()))
        &&& (meaning(cmd).1 is NoChange ==> LClientRequest(s,done,c,meaning(cmd).0,Seq::empty()))
        &&& (!(meaning(cmd).1 is NoChange) ==> LProposeConfChange(s,done,c,meaning(cmd).1,Seq::empty()))
    }),
{
    assert(contents(post,prefix,meaning) =~= contents(pre,prefix,meaning).push(LLogEntry {
        term:pre.current_term_ as int,value:meaning(cmd).0,change:meaning(cmd).1,
    }));
}

/// Learner-only metadata rebuilds the same voter table. It may cancel a
/// campaign, but cannot create abstract quorum credit or change durable data.
pub proof fn metadata_installation_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,
    observations:Seq<MemberProgress>,prefix:Seq<LLogEntry>,meaning:spec_fn(C)->(int,LConfChange),
    conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires pre.inv(),post.inv(),installation_frame(pre,post,pre.config_members_@),
        progress_backed(post.peers_,post.peer_sites_@,observations),
        forall|k:int| 0<=k<observations.len() ==> (#[trigger] observations[k]).matched as int
            <=crate::coupling::match_of(matched,observations[k].site as int),
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let done=image(post,prefix,meaning,conf,if post.is_leader_ {votes} else {Set::empty()},matched,next);
        &&& (!post.is_leader_ ==> cert::valid(cert::local(s,done,c,ActionLabel::StepAside,Seq::empty())))
        &&& progress_covered(post,matched)
        &&& (post.is_leader_ ==> done==s)
        &&& (!post.is_leader_ ==> LStepAside(s,done,c,Seq::empty()))
    }),
{
    assert forall|o:int| 0<=o<post.peers_.spec_len() implies
        (#[trigger] post.peers_.spec_match(o)) as int<=crate::coupling::match_of(matched,post.peer_sites_@[o] as int) by {
        if post.peers_.spec_match(o)>0 {
            let k=choose|k:int| 0<=k<observations.len() && observations[k].site==post.peer_sites_@[o]
                && observations[k].matched==post.peers_.spec_match(o);
        }
    }
}

pub proof fn fresh_image<C>(core:&RaftCore<C>,meaning:spec_fn(C)->(int,LConfChange),c:LConstants)
    requires core.fresh(),
    ensures LInit(image(core,Seq::empty(),meaning,0,Set::empty(),Map::empty(),Map::empty()),c),
{
    assert(ids(core.config_members_@) =~= Set::empty());
    assert(contents(core,Seq::empty(),meaning) =~= Seq::empty());
}
pub proof fn initial_configuration_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,
    meaning:spec_fn(C)->(int,LConfChange),c:LConstants)
    requires pre.fresh(),ids(post.config_members_@)==c.init_config,
        *post==(RaftCore {config_members_:post.config_members_,peer_sites_:post.peer_sites_,peers_:post.peers_,g_log_:post.g_log_,..*pre}),
    ensures cert::valid(cert::local(image(pre,Seq::empty(),meaning,0,Set::empty(),Map::empty(),Map::empty()),
        image(post,Seq::empty(),meaning,0,Set::empty(),Map::empty(),Map::empty()),c,ActionLabel::LoadConfig,Seq::empty())),
{
    assert(ids(pre.config_members_@) =~= Set::empty());
}

}
