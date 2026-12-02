//! Payload-preserving refinement of a physical AppendEntries batch.
//! A configuration change remains a configuration change in every component.
use crate::*;
use crate::membership_coupling::*;
use crate::append_refinement::*;
use crate::coupling::{raise_commit, comp_commit};
use glr::protocol::Raft::{types::*, raft::*};
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::ActionLabel;
verus! {
pub open spec fn logs_after(log0: Seq<LLogEntry>, prev: int, es: Seq<LLogEntry>, i: int) -> Seq<LLogEntry>
    decreases i,
{
    if i <= 0 {
        log0
    } else {
        let l = logs_after(log0, prev, es, i - 1);
        let p = prev + i - 1;
        let e = es[i - 1];
        if p == l.len() {
            l.push(e)
        } else if l[p].term == e.term {
            l
        } else {
            l.take(p).push(e)
        }
    }
}

// Mako's single pass is the spec's one by one: the components before the
// first conflict (f0) match the log, and from f0 on the batch replaces the
// tail.
pub proof fn after_cut(log0: Seq<LLogEntry>, prev: int, es: Seq<LLogEntry>, f0: int, i: int)
    requires
        0 <= prev <= log0.len(),
        0 <= f0 <= es.len(),
        0 <= i <= es.len(),
        prev + f0 <= log0.len(),
        forall|p: int| prev <= p < prev + f0 ==> #[trigger] log0[p].term == es[p - prev].term,
        f0 < es.len() ==> prev + f0 == log0.len() || log0[prev + f0].term != es[f0].term,
    ensures
        logs_after(log0, prev, es, i) == (if i <= f0 { log0 } else {
            log0.take(prev + f0) + es.subrange(f0, i) }),
    decreases i,
{
    if i > 0 {
        after_cut(log0, prev, es, f0, i - 1);
        let e = es[i - 1];
        if i <= f0 {
            assert(log0[prev + i - 1].term == es[i - 1].term);
        } else if i == f0 + 1 {
            if prev + f0 == log0.len() {
                assert(log0.take(prev + f0) =~= log0);
            }
            assert(log0.take(prev + f0) + es.subrange(f0, i) =~= log0.take(prev + f0).push(e));
        } else {
            let l = log0.take(prev + f0) + es.subrange(f0, i - 1);
            assert(l.len() == prev + i - 1);
            assert(log0.take(prev + f0) + es.subrange(f0, i) =~= l.push(e));
        }
    }
}

// After component i (i >= 1) the entry at prev + i is the batch's entry
// i - 1, as far as its term goes, and the log reaches it.
pub proof fn after_previous(log0: Seq<LLogEntry>, prev: int, es: Seq<LLogEntry>, f0: int, i: int)
    requires
        0 <= prev <= log0.len(),
        0 <= f0 <= es.len(),
        1 <= i <= es.len(),
        prev + f0 <= log0.len(),
        forall|p: int| prev <= p < prev + f0 ==> #[trigger] log0[p].term == es[p - prev].term,
        f0 < es.len() ==> prev + f0 == log0.len() || log0[prev + f0].term != es[f0].term,
    ensures
        prev + i <= logs_after(log0, prev, es, i).len(),
        logs_after(log0, prev, es, i)[prev + i - 1].term == es[i - 1].term,
        i > f0 ==> logs_after(log0, prev, es, i).len() == prev + i,
{
    after_cut(log0, prev, es, f0, i);
    if i <= f0 {
        assert(log0[prev + i - 1].term == es[i - 1].term);
    } else {
        let l = log0.take(prev + f0) + es.subrange(f0, i);
        assert(l[prev + i - 1] == es[i - 1]);
    }
}


pub open spec fn mapped<C>(es:Seq<RaftEntry<C>>,meaning:spec_fn(C)->(int,LConfChange)) -> Seq<LLogEntry> {
    es.map_values(|e:RaftEntry<C>| LLogEntry {term:e.spec_term() as int,
        value:meaning(e.spec_cmd()).0,change:meaning(e.spec_cmd()).1})
}

pub open spec fn cut_ok(log:Seq<LLogEntry>,es:Seq<LLogEntry>,prev:int,f:int) -> bool {
    &&& 0 <= prev <= log.len()
    &&& 0 <= f <= es.len() && prev+f <= log.len()
    &&& (forall|j:int| 0 <= j < f ==> #[trigger] log[prev+j].term == es[j].term)
    &&& (f < es.len() ==> prev+f == log.len() || log[prev+f].term != es[f].term)
}

pub proof fn physical_batch<C>(pre:&RaftCore<C>,post:&RaftCore<C>,prefix:Seq<LLogEntry>,
    es:Seq<RaftEntry<C>>,meaning:spec_fn(C)->(int,LConfChange),prev:int,f:int)
    requires pre.inv(),post.inv(),prefix.len() == pre.snapidx_,
        post.snapidx_ == pre.snapidx_,accepted_log(pre,post,es,prev,f),es.len()>0,
    ensures cut_ok(contents(pre,prefix,meaning),mapped(es,meaning),prev,f),
        contents(post,prefix,meaning) == logs_after(contents(pre,prefix,meaning),prev,mapped(es,meaning),es.len() as int),
{
    let log=contents(pre,prefix,meaning); let entries=mapped(es,meaning);
    pre.raft_log_.lemma_wf_bounds();
    assert forall|j:int| 0 <= j < f implies #[trigger] log[prev+j].term == entries[j].term by {
        assert(pre.raft_log_.view()[prev+j-pre.snapidx_].spec_term() == es[j].spec_term());
    }
    assert(cut_ok(log,entries,prev,f));
    assert forall|p:int| prev <= p < prev+f implies #[trigger] log[p].term == entries[p-prev].term by {
        assert(log[prev+(p-prev)].term == entries[p-prev].term);
    }
    after_cut(log,prev,entries,f,es.len() as int);
    if f < es.len() {
        assert(contents(post,prefix,meaning) =~= log.take(prev+f)+entries.skip(f));
    }
}

pub open spec fn state_after(s:LState,es:Seq<LLogEntry>,prev:int,lc:int,i:int) -> LState {
    if i <= 0 {s} else {LState {role:LServerRole::Follower,
        log:logs_after(s.log,prev,es,i),commit_index:comp_commit(s.commit_index,lc,prev,i),..s}}
}

pub open spec fn message(term:int,leader:int,prev:int,prev_term:int,lc:int,es:Seq<LLogEntry>,i:int) -> LRaftMessage {
    LRaftMessage::AppendEntries {term,leader,prev_index:prev+i,
        prev_term:if i==0 {prev_term} else {es[i-1].term},entry_term:es[i].term,
        value:es[i].value,entry_change:es[i].change,has_entry:true,leader_commit:lc,read_ctx:0}
}

/// Every component is an action of the pinned reconfiguration specification.
/// The final physical response is the last component's response. Earlier
/// component responses need not be delivered by the transport.
#[verifier::opaque]
pub open spec fn component_step(s:LState,c:LConstants,leader:int,es:Seq<LLogEntry>,prev:int,pt:int,lc:int,i:int) -> bool {

        let m=message(s.current_term,leader,prev,pt,lc,es,i);
        &&& cert::valid(cert::incoming(state_after(s,es,prev,lc,i),state_after(s,es,prev,lc,i+1),c,
            ActionLabel::FollowerAppendEntries {ae_term:m->AppendEntries_term,ae_leader:leader,
                ae_prev_index:m->AppendEntries_prev_index,ae_prev_term:m->AppendEntries_prev_term,
                ae_entry_term:m->AppendEntries_entry_term,ae_value:m->AppendEntries_value,
                ae_change:m->AppendEntries_entry_change,ae_has_entry:true,ae_leader_commit:lc},
            seq![LRaftMessage::AppendResponse {term:s.current_term,success:true,match_index:prev+i+1,follower:c.my_id,read_ctx:0}],leader,m))
        &&& LFollowerAppendEntries(state_after(s,es,prev,lc,i),state_after(s,es,prev,lc,i+1),c,
            m->AppendEntries_term,m->AppendEntries_leader,m->AppendEntries_prev_index,
            m->AppendEntries_prev_term,m->AppendEntries_entry_term,m->AppendEntries_value,
            m->AppendEntries_entry_change,true,lc,
            seq![LRaftMessage::AppendResponse {term:s.current_term,success:true,
                match_index:prev+i+1,follower:c.my_id,read_ctx:0}])
}

pub proof fn component(s:LState,c:LConstants,leader:int,es:Seq<LLogEntry>,prev:int,pt:int,lc:int,f:int,i:int)
    requires cut_ok(s.log,es,prev,f),0 <= i < es.len(),
        prev_log_ok(s,prev,pt), f < es.len() ==> prev+f >= s.commit_index,
        s.pending_reads == Seq::<LReadReq>::empty(),s.served_ctxs == Set::<int>::empty(),
    ensures component_step(s,c,leader,es,prev,pt,lc,i),
{
    reveal(component_step);
    let k=state_after(s,es,prev,lc,i);
    assert forall|p:int| prev <= p < prev+f implies #[trigger] s.log[p].term == es[p-prev].term by {
        assert(s.log[prev+(p-prev)].term == es[p-prev].term);
    }
    after_cut(s.log,prev,es,f,i);
    if i>0 {after_previous(s.log,prev,es,f,i);}
    if i<f {assert(s.log[prev+i].term == es[i].term);}
    assert(prev_log_ok(k,prev+i,if i==0 {pt} else {es[i-1].term}));
    assert(truncate_ok(k,prev+i,es[i].term,true));
    assert(logs_after(s.log,prev,es,i+1) == ae_log_after(k,prev+i,es[i].term,es[i].value,es[i].change,true));
    assert(comp_commit(s.commit_index,lc,prev,i+1) == ae_commit_after(k,lc,prev+i+1));
}

pub proof fn concrete_batch_refines<C>(pre:&RaftCore<C>,post:&RaftCore<C>,prefix:Seq<LLogEntry>,
    es:Seq<RaftEntry<C>>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,
    leader:u16,term:u64,prev:u64,pt:u64,lc:u64,reply:u64,last:u64)
    requires pre.inv(),post.inv(),prefix.len()==pre.snapidx_,es.len()>0,
        prefix.len()>0 ==> prefix.last().term == pre.snapterm_,
        effect(pre,post,es,term,prev,pt,lc,true,reply,last),c.my_id == pre.site_id_ as int,
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=post.current_term_ > pre.current_term_;
        let middle=if raised {crate::coupling::stepped_down(s,term as int)} else {s};
        let done=image(post,prefix,meaning,conf,if raised {Set::empty()} else {votes},matched,next);
        let entries=mapped(es,meaning);
        &&& (raised ==> cert::valid(cert::incoming(s,middle,c,ActionLabel::StepDown {new_term:term as int},Seq::empty(),
            leader as int,message(term as int,leader as int,prev as int,pt as int,lc as int,entries,0))))
        &&& (raised ==> LStepDown(s,middle,c,term as int,Seq::empty()))
        &&& done == state_after(middle,entries,prev as int,lc as int,es.len() as int)
        &&& (forall|i:int| 0 <= i < entries.len() ==> #[trigger] component_step(middle,c,leader as int,entries,prev as int,pt as int,lc as int,i))
        &&& last as int == prev as int+es.len()
    }),
{
    let f=choose|f:int| accepted_entries(pre.raft_log_.view(),post.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,prev as int,f);
    physical_batch(pre,post,prefix,es,meaning,prev as int,f);
    let s=image(pre,prefix,meaning,conf,votes,matched,next);
    let middle=if post.current_term_ > pre.current_term_ {crate::coupling::stepped_down(s,term as int)} else {s};
    let entries=mapped(es,meaning);
    assert(prev_log_ok(middle,prev as int,pt as int)) by {
        if prev>0 && prev==pre.snapidx_ {assert(s.log[prev-1] == prefix.last());}
    }
    assert forall|i:int| 0 <= i < entries.len() implies
        #[trigger] component_step(middle,c,leader as int,entries,prev as int,pt as int,lc as int,i)
    by { component(middle,c,leader as int,entries,prev as int,pt as int,lc as int,f,i); }
}
pub open spec fn first_message<C>(es:Seq<RaftEntry<C>>,meaning:spec_fn(C)->(int,LConfChange),
    leader:u16,term:u64,prev:u64,pt:u64,lc:u64)->LRaftMessage {
    if es.len()>0 {message(term as int,leader as int,prev as int,pt as int,lc as int,mapped(es,meaning),0)}
    else {LRaftMessage::AppendEntries {term:term as int,leader:leader as int,prev_index:prev as int,
        prev_term:pt as int,entry_term:0,value:0,entry_change:LConfChange::NoChange,
        has_entry:false,leader_commit:lc as int,read_ctx:0}}
}

/// Heartbeats and refused batches have the same stable-identity projection.
/// A refusal does not certify the follower's longer backoff-hint suffix.
pub proof fn concrete_empty_or_rejected<C>(pre:&RaftCore<C>,post:&RaftCore<C>,prefix:Seq<LLogEntry>,
    es:Seq<RaftEntry<C>>,meaning:spec_fn(C)->(int,LConfChange),conf:int,
    votes:Set<int>,matched:Map<u64,u64>,next:Map<u64,u64>,c:LConstants,
    leader:u16,term:u64,prev:u64,pt:u64,lc:u64,accepted:bool,reply:u64,last:u64)
    requires pre.inv(),post.inv(),prefix.len()==pre.snapidx_,!accepted || es.len()==0,
        prefix.len()>0 ==> prefix.last().term == pre.snapterm_,
        effect(pre,post,es,term,prev,pt,lc,accepted,reply,last),c.my_id == pre.site_id_ as int,
    ensures ({
        let s=image(pre,prefix,meaning,conf,votes,matched,next);
        let raised=post.current_term_ > pre.current_term_;
        let middle=if raised {crate::coupling::stepped_down(s,term as int)} else {s};
        let aside=!raised && !accepted && pre.role_view() is Candidate && post.role_view() is Follower;
        let done=image(post,prefix,meaning,conf,if raised || aside {Set::empty()} else {votes},matched,next);
        let request=first_message(es,meaning,leader,term,prev,pt,lc);
        &&& (raised ==> cert::valid(cert::incoming(s,middle,c,ActionLabel::StepDown {new_term:term as int},
            Seq::empty(),leader as int,request)))
        &&& (!accepted ==> cert::valid(cert::incoming(middle,middle,c,
            ActionLabel::RejectAppendEntries {ae_term:term as int,ae_prev_index:prev as int,
                ae_prev_term:pt as int,ae_has_entry:es.len()>0},
            seq![LRaftMessage::AppendResponse {term:reply as int,success:false,match_index:0,follower:c.my_id,read_ctx:0}],
            leader as int,request)))
        &&& (aside ==> cert::valid(cert::local(middle,done,c,ActionLabel::StepAside,Seq::empty())))
        &&& (accepted ==> cert::valid(cert::incoming(middle,done,c,
            ActionLabel::FollowerAppendEntries {ae_term:term as int,ae_leader:leader as int,
                ae_prev_index:prev as int,ae_prev_term:pt as int,ae_entry_term:0,ae_value:0,
                ae_change:LConfChange::NoChange,ae_has_entry:false,ae_leader_commit:lc as int},
            seq![LRaftMessage::AppendResponse {term:reply as int,success:true,match_index:last as int,follower:c.my_id,read_ctx:0}],
            leader as int,request)))
        &&& (raised ==> LStepDown(s,middle,c,term as int,Seq::empty()))
        &&& (!accepted ==> LRejectAppendEntries(middle,middle,c,term as int,prev as int,pt as int,es.len()>0,
            seq![LRaftMessage::AppendResponse {term:reply as int,success:false,match_index:0,follower:c.my_id,read_ctx:0}])
            && (if aside {LStepAside(middle,done,c,Seq::empty())} else {done==middle}))
        &&& (accepted ==> LFollowerAppendEntries(middle,done,c,term as int,leader as int,prev as int,pt as int,
            0,0,LConfChange::NoChange,false,lc as int,
            seq![LRaftMessage::AppendResponse {term:reply as int,success:true,match_index:last as int,follower:c.my_id,read_ctx:0}]))
    }),
{
    pre.raft_log_.lemma_wf_bounds();
    let s=image(pre,prefix,meaning,conf,votes,matched,next);
    let raised=post.current_term_>pre.current_term_;
    let middle=if raised {crate::coupling::stepped_down(s,term as int)} else {s};
    let aside=!raised && !accepted && pre.role_view() is Candidate && post.role_view() is Follower;
    let done=image(post,prefix,meaning,conf,if raised || aside {Set::empty()} else {votes},matched,next);
    if accepted {
        let f=choose|f:int| accepted_entries(pre.raft_log_.view(),post.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,prev as int,f);
        assert(accepted_log(pre,post,es,prev as int,f));
        assert(post.raft_log_.view()==pre.raft_log_.view());
        if prev>0 && prev==pre.snapidx_ {
            assert(contents(pre,prefix,meaning)[prev-1] == prefix.last());
        }
        assert(prev_log_ok(middle,prev as int,pt as int));
        assert(done.log==middle.log);
        assert(done == LState {role:LServerRole::Follower,commit_index:ae_commit_after(middle,lc as int,prev as int),..middle});
    } else {
        assert(done.log==middle.log);
        assert(if aside {LStepAside(middle,done,c,Seq::empty())} else {done==middle});

    }
}

}
