//! One immutable log capture for learner catch-up. The host only wraps the
//! returned header and entries in its transport codec.
use crate::*;
use vstd::prelude::*;
verus! {
pub struct LogBatch<C> {
    pub term:u64,
    pub previous:u64,
    pub previous_term:u64,
    pub commit:u64,
    pub entries:Vec<(u64,C)>,
}
pub open spec fn copied_at<C:Clone>(log:Seq<RaftEntry<C>>,base:int,previous:u64,
    entries:Seq<(u64,C)>,j:int)->bool {
    let q=previous as int+j+1-base;
    &&& 0<=q<log.len()
    &&& entries[j].0==log[q].spec_term() as u64
    &&& cloned(log[q].spec_cmd(),entries[j].1)
}
pub open spec fn captured<C:Clone>(core:&RaftCore<C>,batch:LogBatch<C>)->bool {
    &&& core.is_leader_ && batch.term==core.current_term_ && batch.commit==core.commit_index_
    &&& core.snapidx_<=batch.previous<=core.raft_log_.spec_last_index()
    &&& batch.previous_term==crate::send_refinement::previous_term(core,batch.previous)
    &&& batch.previous as int+batch.entries@.len()<=core.raft_log_.spec_last_index()
    &&& (batch.entries@.len()==0 && batch.previous==0 ==> batch.commit==0)
    &&& (forall|j:int| 0<=j<batch.entries@.len() ==>
        #[trigger] copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),batch.previous,batch.entries@,j))
}
/// Byte sizes are the entry's cached transport sizes. They bound work only;
/// safety depends on the actual entry/term copies, not on size estimates.
pub fn capture<C:Clone>(core:&RaftCore<C>,next:u64,max_entries:usize,max_bytes:u64)->(r:Option<LogBatch<C>>)
    requires core.inv(),
    ensures (r is Some) <==> (core.is_leader_ && max_entries>0 && next>0
            && core.raft_log_.spec_base()<=next<=core.raft_log_.spec_last_index()+1),
        r is Some ==> captured(core,r->0),
        r is Some ==> r->0.entries@.len()<=max_entries,
        r is Some && r->0.entries@.len()==0 ==> r->0.previous==core.raft_log_.spec_last_index(),
{
    if !core.is_leader_ || max_entries==0 || next==0 || next<core.raft_log_.base()
        || next>core.raft_log_.last_index()+1 {return None;}
    let previous=next-1;
    let previous_term=if previous==0 {0}
    else if previous==core.snapidx_ {core.snapterm_ as u64}
    else {
        let entry=core.raft_log_.get(previous);
        if entry.is_none() {return None;}
        entry.unwrap().term() as u64
    };
    let mut entries:Vec<(u64,C)>=Vec::new();
    let mut size:u64=0;
    let mut index=next;
    while index<=core.raft_log_.last_index() && entries.len()<max_entries
        invariant
            core.inv(),core.is_leader_,max_entries>0,
            next>0,next>=core.raft_log_.spec_base(),next<=core.raft_log_.spec_last_index()+1,
            previous==next-1,previous_term==crate::send_refinement::previous_term(core,previous),
            entries@.len()<=max_entries,
            index as int==next as int+entries@.len(),index as int<=core.raft_log_.spec_last_index()+1,
            forall|j:int| 0<=j<entries@.len() ==> #[trigger]
                copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),previous,entries@,j),
        ensures entries@.len()==0 ==> previous==core.raft_log_.spec_last_index(),
            previous as int+entries@.len()<=core.raft_log_.spec_last_index(),
        decreases core.raft_log_.spec_last_index()+1-index,
    {
        let entry=core.raft_log_.get(index);
        if entry.is_none() {return None;}
        let entry=entry.unwrap();
        let bytes=entry.payload_bytes();
        if !entries.is_empty() && size.saturating_add(bytes)>max_bytes {break;}
        size=size.saturating_add(bytes);
        let ghost before=entries@;
        let command=entry.cmd().clone();
        proof {assert(cloned(entry.spec_cmd(),command));}
        entries.push((entry.term() as u64,command));
        proof {
            core.raft_log_.lemma_wf_bounds();
            assert forall|j:int| 0<=j<entries@.len() implies #[trigger]
                copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),previous,entries@,j) by {
                if j<before.len() {
                    assert(copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),previous,before,j));
                } else {assert(entries@[j].1==command);}
            }
        }
        index+=1;
    }
    Some(LogBatch {term:core.current_term_,previous,previous_term,commit:core.commit_index_,entries})
}
/// Notify outgoing replicas of the committed decision before retiring their
/// connections. The header is captured from the same immutable core state.
pub fn notice<C:Clone>(core:&RaftCore<C>)->(r:Option<LogBatch<C>>)
    requires core.inv(),
    ensures (r is Some)==core.is_leader_,r is Some ==> captured(core,r->0),
        r is Some ==> r->0.previous==core.commit_index_ && r->0.entries@.len()==0,
{
    if !core.is_leader_ {return None;}
    let previous=core.commit_index_;
    let previous_term=if previous==0 {0}
    else if previous==core.snapidx_ {core.snapterm_ as u64}
    else {
        let entry=core.raft_log_.get(previous);
        if entry.is_none() {return None;}
        entry.unwrap().term() as u64
    };
    Some(LogBatch {term:core.current_term_,previous,previous_term,commit:core.commit_index_,entries:Vec::new()})
}

}

#[cfg(verus_keep_ghost)]
use crate::membership_coupling::*;
#[cfg(verus_keep_ghost)]
use crate::history_composition as cert;
#[cfg(verus_keep_ghost)]
use glr::protocol::Raft::{types::*,raft::*,ghost_log::ActionLabel};
verus! {
pub open spec fn capture_message<C>(batch:LogBatch<C>,meaning:spec_fn(C)->(int,LConfChange),me:int,j:int)->LRaftMessage {
    let has=batch.entries@.len()>0;
    LRaftMessage::AppendEntries {term:batch.term as int,leader:me,prev_index:batch.previous as int+j,
        prev_term:if j==0 {batch.previous_term as int} else {batch.entries@[j-1].0 as int},
        entry_term:if has {batch.entries@[j].0 as int} else {0},
        value:if has {meaning(batch.entries@[j].1).0} else {0},
        entry_change:if has {meaning(batch.entries@[j].1).1} else {LConfChange::NoChange},
        has_entry:has,leader_commit:batch.commit as int,read_ctx:0}
}
pub proof fn capture_meaning<C:Clone>(core:&RaftCore<C>,batch:LogBatch<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),j:int)
    requires core.inv(),core.log_entries_ok(),captured(core,batch),crate::send_refinement::clone_preserves(meaning),
        prefix.len()==core.snapidx_,0<=j<batch.entries@.len(),
    ensures contents(core,prefix,meaning)[batch.previous as int+j]==(LLogEntry {
        term:batch.entries@[j].0 as int,value:meaning(batch.entries@[j].1).0,change:meaning(batch.entries@[j].1).1}),
{
    core.raft_log_.lemma_wf_bounds();
    assert(copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),batch.previous,batch.entries@,j));
    let q=batch.previous as int+j+1-core.raft_log_.spec_base();
    assert(core.raft_log_.view()[q].spec_term()>=0);
    assert(cloned(core.raft_log_.view()[q].spec_cmd(),batch.entries@[j].1));
}
pub open spec fn capture_atom<C>(s:LState,c:LConstants,batch:LogBatch<C>,meaning:spec_fn(C)->(int,LConfChange),peer:int,j:int)->cert::Atom {
    let m=capture_message(batch,meaning,c.my_id,j);
    cert::local(s,s,c,ActionLabel::SendAppendEntries {follower:peer,entry_term:m->AppendEntries_entry_term,
        entry_value:m->AppendEntries_value,entry_change:m->AppendEntries_entry_change,
        prev_log_index:m->AppendEntries_prev_index,prev_log_term:m->AppendEntries_prev_term,
        has_entry:m->AppendEntries_has_entry,leader_commit:m->AppendEntries_leader_commit,read_ctx:0},seq![m])
}
/// The recipient may be a learner outside the current voter table. It only
/// needs a permanent identity in the fixed universe; no learner enters a quorum.
pub proof fn capture_refines<C:Clone>(core:&RaftCore<C>,batch:LogBatch<C>,prefix:Seq<LLogEntry>,
    meaning:spec_fn(C)->(int,LConfChange),conf:int,votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,peer:int,j:int)
    requires core.inv(),crate::append_refinement::native_wf(core),captured(core,batch),
        crate::send_refinement::clone_preserves(meaning),prefix.len()==core.snapidx_,
        prefix.len()>0 ==> prefix.last().term==core.snapterm_,c.my_id==core.site_id_ as int,c.servers.contains(peer),
        0<=j<if batch.entries@.len()==0 {1int} else {batch.entries@.len() as int},
    ensures cert::valid(capture_atom(image(core,prefix,meaning,conf,votes,matched,next),c,batch,meaning,peer,j)),
{
    core.raft_log_.lemma_wf_bounds();
    let s=image(core,prefix,meaning,conf,votes,matched,next);
    if batch.entries@.len()>0 {capture_meaning(core,batch,prefix,meaning,j);}
    if j>0 {capture_meaning(core,batch,prefix,meaning,j-1);}
    else if batch.previous>0 {
        let p=batch.previous as int;
        if p==core.snapidx_ {assert(s.log[p-1]==prefix.last());}
        else {
            let q=p-core.raft_log_.spec_base();
            assert(core.raft_log_.view()[q].spec_term()>=0);
            assert(s.log[p-1].term==core.raft_log_.view()[q].spec_term() as int);
        }
    }
}
}
