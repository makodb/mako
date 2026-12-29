//! What one AppendEntries batch to a voter must satisfy, for any batch length.
//!
//! 1. Order, no gap and the matching previous entry: `contiguous`, which the
//!    tick establishes for every send (`tick_batches`).
//! 2. The reply follows the save: an entry the follower vouches for was in its
//!    log already, or the record the host saves before answering rewrites the
//!    log from that entry or earlier (`accepted_batch_is_saved`).
//! 3. Credit: a reply raises its sender's match no further than the end of the
//!    batch it answers and the index the follower reports (`credit_within`).
//!    `recorded` connects every send, including a heartbeat, to the pending
//!    table the core actually uses on reply.
//!    The commit rule counts only those matches (`commit_effect`).
use crate::*;
use crate::append_refinement::{accepted_entries,effect,native_wf};
use crate::send_refinement::{copied_at,is_raw,previous_term,sends_selected,tick_selected,wire_selected};
use vstd::prelude::*;
verus! {
/// The term the host puts on the wire for component `j`.
pub open spec fn sent_term<C>(send:&AppendSend<C>,j:int)->u64 {
    if j<send.terms_@.len() {send.terms_@[j] as u64} else {send.entry_term_}
}
/// Component `j` is the log entry `j+1` places after the previous one.
pub open spec fn component<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>,j:int)->bool {
    let index=send.prev_log_index_ as int+j+1;
    let entry=core.raft_log_.view()[index-core.raft_log_.spec_base()];
    &&& core.raft_log_.spec_holds(index)
    &&& cloned(entry.spec_cmd(),send.cmds_@[j])
    &&& sent_term(send,j)==entry.spec_term() as u64
}
pub open spec fn contiguous<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>)->bool {
    let prev=send.prev_log_index_;
    let count=send.cmds_@.len();
    &&& core.snapidx_<=prev
    &&& send.prev_log_term_==previous_term(core,prev)
    &&& prev as int+count==send.sent_end_index_
    &&& send.sent_end_index_<=core.raft_log_.spec_last_index()
    &&& (count==0 ==> prev==core.raft_log_.spec_last_index())
    &&& (forall|j:int| 0<=j<count ==> #[trigger] component(core,send,j))
}
pub proof fn selected_batch<C:Clone>(core:&RaftCore<C>,send:&AppendSend<C>)
    requires core.inv(),wire_selected(core,send),
    ensures contiguous(core,send),
{
    reveal(wire_selected);
    core.raft_log_.lemma_wf_bounds();
    let raw=is_raw(send.payload_);
    assert forall|j:int| 0<=j<send.cmds_@.len() implies #[trigger] component(core,send,j) by {
        assert(copied_at(core.raft_log_.view(),core.raft_log_.spec_base(),send.prev_log_index_,
            send.cmds_@,send.terms_@,raw,send.entry_term_,j));
    }
    if send.cmds_@.len()>0 {
        assert(component(core,send,send.cmds_@.len()-1));
    }
}
pub proof fn tick_batches<C:Clone>(core:&RaftCore<C>,tick:HeartbeatTick<C>)
    requires core.inv(),tick_selected(core,tick),
    ensures forall|i:int| 0<=i<tick.sends_@.len() ==> #[trigger] contiguous(core,&tick.sends_@[i]),
{
    reveal(sends_selected);
    assert forall|i:int| 0<=i<tick.sends_@.len() implies #[trigger] contiguous(core,&tick.sends_@[i]) by {
        selected_batch(core,&tick.sends_@[i]);
    }
}

/// The host keeps the slot, term and round from this exact send. The same
/// occupied slot must supply the peer and log bounds when the reply arrives.
pub open spec fn in_slot<C>(slots:&PendingTable,send:&AppendSend<C>)->bool {
    &&& send.slot_ < slots.spec_len()
    &&& slots.spec_slot(send.slot_ as int) == Some((send.site_id_,send.term_,send.sent_round_,
        send.prev_log_index_,send.sent_end_index_))
}
#[verifier::opaque]
pub open spec fn recorded<C>(slots:&PendingTable,sends:Seq<AppendSend<C>>)->bool {
    forall|i:int| 0<=i<sends.len() ==> #[trigger] in_slot(slots,&sends[i])
}

pub proof fn record_empty<C>(slots:&PendingTable,sends:Seq<AppendSend<C>>)
    requires sends.len()==0,
    ensures recorded(slots,sends),
{ reveal(recorded); }

/// A fresh slot cannot overwrite any earlier send in this tick.
pub proof fn record_send<C>(pre:&PendingTable,post:&PendingTable,sends:Seq<AppendSend<C>>,send:AppendSend<C>)
    requires recorded(pre,sends),pre.spec_len()==post.spec_len(),
        pre.spec_slot(send.slot_ as int)==None,in_slot(post,&send),
        forall|i:int| 0<=i<pre.spec_len() && i!=send.slot_ ==>
            #[trigger] post.spec_slot(i)==pre.spec_slot(i),
    ensures recorded(post,sends.push(send)),
{
    reveal(recorded);
    assert forall|i:int| 0<=i<sends.push(send).len()
        implies #[trigger] in_slot(post,&sends.push(send)[i]) by {
        if i<sends.len() {
            assert(in_slot(pre,&sends[i]));
            assert(sends[i].slot_!=send.slot_);
            assert(post.spec_slot(sends[i].slot_ as int)==pre.spec_slot(sends[i].slot_ as int));
        }
    }
}

/// Entry `j` of the batch was held with the same term before the step, or the
/// record to save rewrites the log from it or from an earlier entry.
pub open spec fn saved<C>(pre:&RaftCore<C>,es:Seq<RaftEntry<C>>,prev:u64,note:Option<PersistNote>,j:int)->bool {
    let index=prev as int+j+1;
    ||| pre.raft_log_.spec_holds(index)
        && pre.raft_log_.view()[index-pre.raft_log_.spec_base()].spec_term()==es[j].spec_term()
    ||| (note matches Some(n) && 0<n.log_from_<=index)
}
/// The host saves the note before it sends the reply (its adapter contract),
/// so every entry up to the reported index is durable when the reply leaves.
pub proof fn accepted_batch_is_saved<C>(pre:&RaftCore<C>,post:&RaftCore<C>,es:Seq<RaftEntry<C>>,
    term:u64,prev:u64,prev_term:u64,commit:u64,reply:u64,last:u64,note:Option<PersistNote>)
    requires pre.inv(),post.inv(),native_wf(pre),
        effect(pre,post,es,term,prev,prev_term,commit,true,reply,last),
        crate::coupling::note_exact(pre,post,note),
    ensures last as int==prev as int+es.len(),
        forall|j:int| 0<=j<es.len() ==> #[trigger] saved(pre,es,prev,note,j),
        forall|j:int| 0<=j<es.len() ==> post.raft_log_.spec_holds(prev as int+j+1)
            && post.raft_log_.view()[prev as int+j+1-post.raft_log_.spec_base()].spec_term()
                == (#[trigger] es[j]).spec_term(),
{
    reveal(crate::coupling::note_exact);
    reveal(crate::coupling::log_fold_c);
    pre.raft_log_.lemma_wf_bounds();
    post.raft_log_.lemma_wf_bounds();
    let old=pre.raft_log_.view();
    let new=post.raft_log_.view();
    let f=choose|f:int| accepted_entries(old,new,pre.snapidx_,pre.raft_log_.spec_last_index(),
        pre.commit_index_,es,prev as int,f);
    let offset=prev-pre.snapidx_;
    if es.len()>0 {
        if f<es.len() {
            let at=offset+f;
            assert(new[at]==es[f]);
            let from=match note {Some(n)=>n.log_from_,None=>0u64};
            if from==0 || from as int>prev as int+f+1 {
                // Nothing at or below the first changed entry was marked, so
                // the log would have kept it.
                assert(old.skip(0)=~=old);
                if from!=0 {
                    let kept=from as int-pre.raft_log_.spec_base();
                    assert(new.take(kept)[at]==old.take(kept)[at]);
                }
                assert(false);
            }
        }
        assert forall|j:int| 0<=j<es.len() implies #[trigger] saved(pre,es,prev,note,j) by {
            if j<f {assert(es[j].spec_term()==old[offset+j].spec_term());}
        }
        assert forall|j:int| 0<=j<es.len() implies post.raft_log_.spec_holds(prev as int+j+1)
            && new[prev as int+j+1-post.raft_log_.spec_base()].spec_term()==(#[trigger] es[j]).spec_term() by {
            if j<f {assert(es[j].spec_term()==old[offset+j].spec_term());}
            else {assert(new[offset+j]==es.skip(f)[j-f]);}
        }
    }
}

/// Only `peer`'s match may rise, and never past the end of its batch.
pub open spec fn credit_within<C>(pre:&RaftCore<C>,post:&RaftCore<C>,peer:u16,end:u64)->bool {
    forall|o:int| 0<=o<post.peers_.spec_len() ==> {
        let after=#[trigger] post.peers_.spec_match(o);
        after<=pre.peers_.spec_match(o) || pre.peer_sites_@[o]==peer && after<=end
    }
}
/// Compose the tick's slot identity with the checked reply postcondition.
pub proof fn credit_for_send<C>(pre:&RaftCore<C>,post:&RaftCore<C>,send:&AppendSend<C>)
    requires in_slot(&pre.pending_rpcs_,send),
        credit_within(pre,post,pre.pending_rpcs_.spec_follower(send.slot_ as int),
            pre.pending_rpcs_.spec_sent_end(send.slot_ as int)),
    ensures credit_within(pre,post,send.site_id_,send.sent_end_index_),
{}
}
