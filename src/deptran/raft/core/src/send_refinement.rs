//! Selected wire commands and terms are copied from one contiguous log slice.
use crate::*;
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use crate::membership_coupling::*;
#[cfg(verus_keep_ghost)]
use crate::history_composition as cert;
#[cfg(verus_keep_ghost)]
use glr::protocol::Raft::ghost_log::ActionLabel;
#[cfg(verus_keep_ghost)]
use glr::protocol::Raft::{types::*,raft::*};
verus! {
pub open spec fn is_raw(p:AppendPayload)->bool {p==AppendPayload::RAW_ENTRY}
pub open spec fn copied_at<C:Clone>(entries:Seq<RaftEntry<C>>,base:int,prev:u64,
    cmds:Seq<C>,terms:Seq<i64>,raw:bool,entry_term:u64,j:int) -> bool {
    let index=prev as int+j+1;
    let q=index-base;
    &&& 0<=q<entries.len()
    &&& cloned(entries[q].spec_cmd(),cmds[j])
    &&& (raw ==> entry_term==entries[q].spec_term() as u64)
    &&& (!raw ==> terms[j]==entries[q].spec_term())
}
pub open spec fn copied<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>) -> bool {
    &&& (send.payload_==AppendPayload::RAW_ENTRY ==> send.cmds_@.len()==1 && send.terms_@.len()==0)
    &&& (send.payload_!=AppendPayload::RAW_ENTRY ==> send.terms_@.len()==send.cmds_@.len())
    &&& (forall|j:int| 0<=j<send.cmds_@.len() ==> #[trigger] copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),send.prev_log_index_,send.cmds_@,send.terms_@,is_raw(send.payload_),send.entry_term_,j))
}
pub open spec fn selected<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>) -> bool {
    &&& copied(core,send)
    &&& (send.payload_==AppendPayload::HEARTBEAT ==> send.cmds_@.len()==0)
    &&& send.prev_log_index_ as int+send.cmds_@.len()==send.sent_end_index_
}

/// Copy one already-looked-up entry. The clone contract is recorded explicitly
/// so the codec abstraction need only preserve the meaning of Clone results.
pub fn copy_entry<C:Clone>(_core:&RaftCore<C>,send:&mut AppendSend<C>,entry:&RaftEntry<C>,_index:u64,raw:bool)
    requires _core.inv(),copied(_core,old(send)),
        _core.raft_log_.spec_holds(_index as int),
        *entry==_core.raft_log_.view()[_index as int-_core.raft_log_.spec_base()],
        _index as int==old(send).prev_log_index_ as int+old(send).cmds_@.len()+1,
        old(send).payload_!=AppendPayload::RAW_ENTRY,
        raw ==> old(send).cmds_@.len()==0,
    ensures copied(_core,final(send)),final(send).cmds_@.len()==old(send).cmds_@.len()+1,
        *final(send)==(AppendSend {cmds_:final(send).cmds_,terms_:final(send).terms_,
            payload_:if raw {AppendPayload::RAW_ENTRY} else {old(send).payload_},
            entry_term_:if raw {entry.spec_term() as u64} else {old(send).entry_term_},..*old(send)}),
{
    let ghost before=*send;
    let copy=entry.cmd().clone();
    proof {assert(cloned(entry.spec_cmd(),copy));}
    send.cmds_.push(copy);
    if raw {send.payload_=AppendPayload::RAW_ENTRY;send.entry_term_=entry.term() as u64;}
    else {send.terms_.push(entry.term());}
    proof {
        _core.raft_log_.lemma_wf_bounds();
        assert(send.payload_==AppendPayload::RAW_ENTRY ==> send.cmds_@.len()==1 && send.terms_@.len()==0);
        assert(send.payload_!=AppendPayload::RAW_ENTRY ==> send.terms_@.len()==send.cmds_@.len());
        assert forall|j:int| 0<=j<send.cmds_@.len() implies #[trigger] copied_at(_core.raft_log_.view(),_core.raft_log_.spec_base(),send.prev_log_index_,send.cmds_@,send.terms_@,is_raw(send.payload_),send.entry_term_,j) by {
            if j<before.cmds_@.len() {
                assert(copied_at(_core.raft_log_.view(),_core.raft_log_.spec_base(),before.prev_log_index_,before.cmds_@,before.terms_@,is_raw(before.payload_),before.entry_term_,j));
            } else {assert(send.cmds_@[j]==copy);}
        }
        assert(copied(_core,send));
    }
}
pub open spec fn previous_term<C>(core:&RaftCore<C>,prev:u64)->u64 {
    if prev==0 {0} else if prev==core.snapidx_ {core.snapterm_ as u64}
    else {core.raft_log_.view()[prev as int-core.raft_log_.spec_base()].spec_term() as u64}
}
#[verifier::opaque]
pub open spec fn wire_selected<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>)->bool {
    &&& selected(core,send)
    &&& core.is_leader_
    &&& send.term_==core.current_term_ && send.commit_index_==core.commit_index_
    &&& core.config_members_@.contains(send.site_id_) && send.site_id_!=core.site_id_
    &&& core.snapidx_<=send.prev_log_index_<=core.raft_log_.spec_last_index()
    &&& send.prev_log_term_==previous_term(core,send.prev_log_index_)
    &&& (send.cmds_@.len()==0 ==> send.prev_log_index_==core.raft_log_.spec_last_index())
}
pub open spec fn snapshot_selected<C>(core:&RaftCore<C>,send:SnapshotSend)->bool {
    &&& core.is_leader_ && core.snapidx_>0
    &&& send.index_==core.snapidx_ && send.snap_term_==core.snapterm_ && send.term_==core.current_term_
    &&& core.config_members_@.contains(send.site_id_) && send.site_id_!=core.site_id_
}
pub open spec fn tick_selected<C:Clone>(core:&RaftCore<C>,tick:HeartbeatTick<C>)->bool {
    sends_selected(core,tick.sends_@,tick.snapshots_@)
}
pub open spec fn commit_frame<C>(pre:&RaftCore<C>,post:&RaftCore<C>)->bool {
    &&& post.current_term_==pre.current_term_ && post.vote_for_==pre.vote_for_
    &&& post.is_leader_==pre.is_leader_ && post.election_in_progress_==pre.election_in_progress_
    &&& post.election_term_==pre.election_term_ && post.gated_==pre.gated_
    &&& post.raft_log_==pre.raft_log_ && post.config_members_==pre.config_members_
    &&& post.site_id_==pre.site_id_ && post.snapidx_==pre.snapidx_ && post.snapterm_==pre.snapterm_
    &&& post.peer_sites_==pre.peer_sites_ && post.peers_.spec_len()==pre.peers_.spec_len()
    &&& (forall|o:int| 0<=o<pre.peers_.spec_len() ==> #[trigger] post.peers_.spec_match(o)==pre.peers_.spec_match(o))
}
pub open spec fn commit_effect<C>(pre:&RaftCore<C>,post:&RaftCore<C>)->bool {
    &&& commit_frame(pre,post)
    &&& post.commit_index_>=pre.commit_index_
    &&& (post.commit_index_>pre.commit_index_ ==> {
        let idx=post.commit_index_;
        &&& pre.is_leader_
        &&& pre.raft_log_.spec_holds(idx as int)
        &&& pre.raft_log_.view()[idx as int-pre.raft_log_.spec_base()].spec_term() as u64==pre.current_term_
        &&& count_ge(pre.peers_.spec_matches(),idx,pre.peers_.spec_len())
            >=pre.peers_.spec_len()-(pre.config_members_@.len()-1)/2
    })
}

pub proof fn selected_frame<C:Clone>(pre:&RaftCore<C>,post:&RaftCore<C>,send:&AppendSend<C>)
    requires commit_frame(pre,post),pre.commit_index_==post.commit_index_,wire_selected(pre,send),
    ensures wire_selected(post,send),
{
    reveal(wire_selected);
    assert forall|j:int| 0<=j<send.cmds_@.len() implies #[trigger]
        copied_at(post.raft_log_.view(),post.raft_log_.spec_base(),send.prev_log_index_,
            send.cmds_@,send.terms_@,is_raw(send.payload_),send.entry_term_,j) by {
        assert(copied_at(pre.raft_log_.view(),pre.raft_log_.spec_base(),send.prev_log_index_,
            send.cmds_@,send.terms_@,is_raw(send.payload_),send.entry_term_,j));
    }
}
pub proof fn tick_frame<C:Clone>(pre:&RaftCore<C>,post:&RaftCore<C>,tick:HeartbeatTick<C>)
    requires commit_frame(pre,post),pre.commit_index_==post.commit_index_,tick_selected(pre,tick),
    ensures tick_selected(post,tick),
{
    reveal(sends_selected);
    assert forall|i:int| 0<=i<tick.sends_@.len() implies #[trigger] wire_selected(post,&tick.sends_@[i]) by {
        selected_frame(pre,post,&tick.sends_@[i]);
    }
    assert forall|i:int| 0<=i<tick.snapshots_@.len() implies #[trigger] snapshot_selected(post,tick.snapshots_@[i]) by {
        assert(snapshot_selected(pre,tick.snapshots_@[i]));
    }
}

pub open spec fn clone_preserves<C:Clone>(meaning:spec_fn(C)->(int,LConfChange))->bool {
    forall|a:C,b:C| #[trigger] cloned(a,b) ==> meaning(a)==meaning(b)
}
pub open spec fn wire_entry<C>(send:&AppendSend<C>,meaning:spec_fn(C)->(int,LConfChange),j:int)->LLogEntry {
    LLogEntry {term:if send.payload_==AppendPayload::RAW_ENTRY {send.entry_term_ as int} else {send.terms_@[j] as int},
        value:meaning(send.cmds_@[j]).0,change:meaning(send.cmds_@[j]).1}
}
pub open spec fn count<C>(send:&AppendSend<C>)->int {
    if send.cmds_@.len()==0 {1} else {send.cmds_@.len() as int}
}
pub open spec fn message<C>(send:&AppendSend<C>,meaning:spec_fn(C)->(int,LConfChange),me:int,j:int)->LRaftMessage {
    let has=send.cmds_@.len()>0;
    let e=if has {wire_entry(send,meaning,j)} else {LLogEntry {term:0,value:0,change:LConfChange::NoChange}};
    LRaftMessage::AppendEntries {term:send.term_ as int,leader:me,
        prev_index:send.prev_log_index_ as int+j,
        prev_term:if j==0 {send.prev_log_term_ as int} else {wire_entry(send,meaning,j-1).term},
        entry_term:e.term,value:e.value,entry_change:e.change,has_entry:has,
        leader_commit:send.commit_index_ as int,read_ctx:0}
}
pub proof fn copied_meaning<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),j:int)
    requires core.inv(),core.log_entries_ok(),copied(core,send),clone_preserves(meaning),
        prefix.len()==core.snapidx_,0<=j<send.cmds_@.len(),
    ensures wire_entry(send,meaning,j)==contents(core,prefix,meaning)[send.prev_log_index_ as int+j],
        0<=send.prev_log_index_ as int+j<contents(core,prefix,meaning).len(),
{
    core.raft_log_.lemma_wf_bounds();
    assert(copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),send.prev_log_index_,
        send.cmds_@,send.terms_@,is_raw(send.payload_),send.entry_term_,j));
    let q=send.prev_log_index_ as int+j+1-core.raft_log_.spec_base();
    assert(core.raft_log_.view()[q].spec_term()>=0);
    assert(cloned(core.raft_log_.view()[q].spec_cmd(),send.cmds_@[j]));
}
#[verifier::opaque]
pub open spec fn component<C>(s:LState,c:LConstants,send:&AppendSend<C>,meaning:spec_fn(C)->(int,LConfChange),j:int)->bool {
    let m=message(send,meaning,c.my_id,j);
    match m {
        LRaftMessage::AppendEntries {term:_,leader:_,prev_index,prev_term,entry_term,value,entry_change,has_entry,leader_commit,read_ctx} => {
            &&& LSendAppendEntries(s,s,c,send.site_id_ as int,entry_term,value,entry_change,prev_index,prev_term,has_entry,leader_commit,read_ctx,seq![m])
            &&& cert::valid(cert::local(s,s,c,ActionLabel::SendAppendEntries {follower:send.site_id_ as int,
                entry_term,entry_value:value,entry_change,prev_log_index:prev_index,prev_log_term:prev_term,has_entry,leader_commit,read_ctx},seq![m]))
        },
        _=>false,
    }
}
pub proof fn concrete_send_refines<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,j:int)
    requires core.inv(),core.log_entries_ok(),core.snapterm_>=0,wire_selected(core,send),clone_preserves(meaning),
        prefix.len()==core.snapidx_,prefix.len()>0 ==> prefix.last().term==core.snapterm_,
        ids(core.config_members_@).subset_of(c.servers),c.my_id==core.site_id_ as int,0<=j<count(send),
    ensures component(image(core,prefix,meaning,conf,votes,matched,next),c,send,meaning,j),
{
    reveal(component);
    reveal(wire_selected);
    core.raft_log_.lemma_wf_bounds();
    ids_facts(core.config_members_@);
    let s=image(core,prefix,meaning,conf,votes,matched,next);
    if send.cmds_@.len()>0 {copied_meaning(core,send,prefix,meaning,j);}
    if j>0 {copied_meaning(core,send,prefix,meaning,j-1);}
    else if send.prev_log_index_>0 {
        let p=send.prev_log_index_ as int;
        if p==core.snapidx_ {assert(s.log[p-1]==prefix.last());}
        else {
            let q=p-core.raft_log_.spec_base();
            assert(core.raft_log_.view()[q].spec_term()>=0);
            assert(s.log[p-1].term==core.raft_log_.view()[q].spec_term() as int);
        }
    }
    let m=message(send,meaning,c.my_id,j);
    assert(s.role is Leader);
    assert(c.servers.contains(send.site_id_ as int));
    assert(0<=m->AppendEntries_leader_commit<=s.commit_index);
    assert(m->AppendEntries_prev_index>=0);
    assert(s.log.len()>=m->AppendEntries_prev_index+ae_entry_count(m->AppendEntries_has_entry));
    assert(m->AppendEntries_prev_index>0 ==> s.log[m->AppendEntries_prev_index-1].term==m->AppendEntries_prev_term);
    assert(m->AppendEntries_has_entry ==> s.log[m->AppendEntries_prev_index].term==m->AppendEntries_entry_term);
    assert(m->AppendEntries_has_entry ==> s.log[m->AppendEntries_prev_index].value==m->AppendEntries_value);
    assert(m->AppendEntries_has_entry ==> s.log[m->AppendEntries_prev_index].change==m->AppendEntries_entry_change);
    assert(ae_payload_ok(s,m->AppendEntries_entry_term,m->AppendEntries_value,m->AppendEntries_entry_change,
        m->AppendEntries_prev_index,m->AppendEntries_prev_term,m->AppendEntries_has_entry));
    assert(!m->AppendEntries_has_entry && m->AppendEntries_prev_index==0 ==> heartbeat_commit_ok(s,send.site_id_ as int,m->AppendEntries_leader_commit));

}
pub proof fn concrete_snapshot_send<C>(core:&RaftCore<C>,send:SnapshotSend,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants)
    requires core.inv(),snapshot_selected(core,send),prefix.len()==core.snapidx_,prefix.len()>0,
        prefix.last().term==core.snapterm_,ids(core.config_members_@).subset_of(c.servers),
        c.my_id==core.site_id_ as int,
    ensures cert::valid(cert::local(image(core,prefix,meaning,conf,votes,matched,next),
            image(core,prefix,meaning,conf,votes,matched,next),c,
            ActionLabel::SendSnapshot {follower:send.site_id_ as int,snap_index:send.index_ as int},
            seq![LRaftMessage::Snapshot {term:send.term_ as int,index:send.index_ as int,snap_term:send.snap_term_ as int,prefix}])),
        LSendSnapshot(image(core,prefix,meaning,conf,votes,matched,next),
        image(core,prefix,meaning,conf,votes,matched,next),c,send.site_id_ as int,send.index_ as int,
        seq![LRaftMessage::Snapshot {term:send.term_ as int,index:send.index_ as int,snap_term:send.snap_term_ as int,prefix}]),
{
    ids_facts(core.config_members_@);
    core.raft_log_.lemma_wf_bounds();
    assert(contents(core,prefix,meaning).take(prefix.len() as int)==prefix);
}

}


#[cfg(verus_keep_ghost)]
use glr::protocol::Raft::ghost_log::{Entry,fully_closed,replay};
#[cfg(verus_keep_ghost)]
use crate::coupling::log_ok;
verus! {
pub open spec fn fixed_sent<C>(l:Seq<Entry>,mid:&RaftCore<C>,sv:AppendSend<C>)->Seq<Entry> {
    crate::coupling::send_segs(l,mid.log_view(),mid.my_rank(),crate::coupling::rank(mid.config_members_@,sv.site_id_),
        sv.term_ as int,sv.prev_log_index_ as int,sv.prev_log_term_ as int,sv.commit_index_ as int,
        sv.payload_!=AppendPayload::HEARTBEAT,crate::coupling::send_count(sv))
}
pub proof fn fixed_send<C>(mid:&RaftCore<C>,l:Seq<Entry>,sv:AppendSend<C>)
    requires mid.inv(),mid.ginv(),mid.gated_,mid.is_leader_,log_ok(l,mid.c_view()),fully_closed(l),
        replay(l)==mid.state_view(),
        mid.config_members_@.contains(sv.site_id_),sv.term_==mid.current_term_,sv.commit_index_==mid.commit_index_,
        mid.snapidx_<=sv.prev_log_index_<=mid.raft_log_.spec_last_index(),
        sv.prev_log_term_==previous_term(mid,sv.prev_log_index_),
        sv.payload_==AppendPayload::HEARTBEAT ==> sv.sent_end_index_==sv.prev_log_index_,
        sv.payload_!=AppendPayload::HEARTBEAT ==> sv.prev_log_index_<sv.sent_end_index_<=mid.raft_log_.spec_last_index(),
    ensures log_ok(fixed_sent(l,mid,sv),mid.c_view()),fully_closed(fixed_sent(l,mid,sv)),
        replay(fixed_sent(l,mid,sv))==replay(l),
{
                let cfg = mid.config_members_@;
                let log = mid.log_view();
                let me = mid.my_rank();
                let f = crate::coupling::rank(cfg, sv.site_id_);
                let has_entry = sv.payload_ != AppendPayload::HEARTBEAT;
                let k = crate::coupling::send_count(sv);
                let lb = l;
                crate::coupling::lemma_my_rank(mid);
                crate::coupling::lemma_rank_bounds(cfg, sv.site_id_);
                mid.raft_log_.lemma_wf_bounds();
                // [Part B] the view is the prefix, then the live entries
                let b = mid.raft_log_.spec_base();
                crate::coupling::lemma_view_len(mid);
                assert forall|j: int| 0 <= j < log.len()
                    implies (#[trigger] log[j]).change == glr::protocol::Raft::types::LConfChange::NoChange by {
                    if b == 1 {
                        assert(log[j] == crate::coupling::entry_view(mid.raft_log_.view()[j]));
                    } else if j >= b - 1 {
                        assert(log[j] == crate::coupling::entry_view(mid.raft_log_.view()[j - (b - 1)]));
                    }
                }
                if sv.prev_log_index_ > 0 {
                    let pv = sv.prev_log_index_ as int;
                    if pv >= b {
                        crate::coupling::lemma_view_at(mid, pv);
                        assert(mid.raft_log_.view()[pv - b].spec_term() >= 0);
                    } else {
                        // the boundary (a compacted prev is sent only there)
                        assert(log[pv - 1] == mid.raft_log_.spec_prefix()[pv - 1]);
                    }
                }
                crate::coupling::lemma_send_segs(lb, mid.c_view(), log, me, f, sv.term_ as int,
                    sv.prev_log_index_ as int, sv.prev_log_term_ as int, sv.commit_index_ as int,
                    has_entry, k);
}
}

verus! {
#[verifier::opaque]
pub open spec fn sends_selected<C:Clone>(core:&RaftCore<C>,sends:Seq<AppendSend<C>>,snaps:Seq<SnapshotSend>)->bool {
    &&& (forall|i:int| 0<=i<sends.len() ==> #[trigger] wire_selected(core,&sends[i]))
    &&& (forall|i:int| 0<=i<snaps.len() ==> #[trigger] snapshot_selected(core,snaps[i]))
}
pub proof fn empty_tick<C:Clone>(core:&RaftCore<C>,tick:HeartbeatTick<C>)
    requires tick.sends_@.len()==0,tick.snapshots_@.len()==0,
    ensures tick_selected(core,tick),
{ reveal(sends_selected); }
pub proof fn push_send<C:Clone>(core:&RaftCore<C>,sends:Seq<AppendSend<C>>,snaps:Seq<SnapshotSend>,send:AppendSend<C>)
    requires sends_selected(core,sends,snaps),wire_selected(core,&send),
    ensures sends_selected(core,sends.push(send),snaps),
{
    reveal(sends_selected);
    assert forall|i:int| 0<=i<sends.push(send).len() implies #[trigger] wire_selected(core,&sends.push(send)[i]) by {
        if i<sends.len() {assert(wire_selected(core,&sends[i]));}
    }
}
pub proof fn push_snapshot<C:Clone>(core:&RaftCore<C>,sends:Seq<AppendSend<C>>,snaps:Seq<SnapshotSend>,snap:SnapshotSend)
    requires sends_selected(core,sends,snaps),snapshot_selected(core,snap),
    ensures sends_selected(core,sends,snaps.push(snap)),
{
    reveal(sends_selected);
    assert forall|i:int| 0<=i<snaps.push(snap).len() implies #[trigger] snapshot_selected(core,snaps.push(snap)[i]) by {
        if i<snaps.len() {assert(snapshot_selected(core,snaps[i]));}
    }
}

}
