//! Applying committed configuration records in order, including a snapshot
//! whose boundary crosses more than one membership change.
use vstd::prelude::*;
use crate::history_composition as cert;
use glr::protocol::Raft::ghost_log::ActionLabel;
use glr::protocol::Raft::{types::*,raft::*,membership::*};
use glr::protocol::Raft::refinement_proof::membership_invariants::*;
verus! {
pub proof fn empty_configuration_prefix(c:LConstants,log:Seq<LLogEntry>)
    requires last_conf_index(log)==0,
    ensures prefix_config(c,log)==(c.init_config,Set::<int>::empty()),
    decreases log.len(),
{
    if log.len()>0 {
        assert(log.last().change is NoChange);
        empty_configuration_prefix(c,log.drop_last());
    }
}

pub open spec fn applied_through(s:LState,c:LConstants,i:int) -> LState {
    let prefix=s.log.take(i);
    LState {config:prefix_config(c,prefix).0,outgoing:prefix_config(c,prefix).1,
        conf_index:last_conf_index(prefix),..s}
}

pub proof fn replay_one(s:LState,c:LConstants,i:int)
    requires 0<=i<s.log.len(),i+1<=s.commit_index,
    ensures cert::valid(if s.log[i].change is NoChange {
        cert::quiet(applied_through(s,c,i),applied_through(s,c,i+1),c)
    } else {cert::local(applied_through(s,c,i),applied_through(s,c,i+1),c,
        ActionLabel::ApplyConfChange {conf_index:i+1},Seq::empty())}),
        if s.log[i].change is NoChange {
        applied_through(s,c,i+1)==applied_through(s,c,i)
    } else {LApplyConfChange(applied_through(s,c,i),applied_through(s,c,i+1),c,i+1,Seq::empty())},
{
    let p=s.log.take(i);let q=s.log.take(i+1);
    assert(q.drop_last() =~= p);
    assert(q.last()==s.log[i]);
    lemma_last_conf_index_facts(p);
    if last_conf_index(p)==0 {empty_configuration_prefix(c,p);}
    let before=applied_through(s,c,i);
    assert forall|j:int| before.conf_index<j<=i && j<=s.log.len()
        implies !#[trigger] conf_entry_at(before,j) by {
        assert(!is_conf_entry(p,j));
        if 1<=j<=p.len() {assert(p[j-1]==s.log[j-1]);}
    }
}

pub proof fn replay_all(s:LState,c:LConstants,first:int,end:int)
    requires 0<=first<=end<=s.commit_index<=s.log.len(),
        s==applied_through(s,c,first),
    ensures applied_through(s,c,first)==s,
        forall|i:int| first<=i<end ==> if s.log[i].change is NoChange {
            #[trigger] applied_through(s,c,i+1)==applied_through(s,c,i)
        } else {LApplyConfChange(applied_through(s,c,i),applied_through(s,c,i+1),c,i+1,Seq::empty())},
        committed_confs_applied(applied_through(s,c,end)) || end<s.commit_index,
{
    assert forall|i:int| first<=i<end implies if s.log[i].change is NoChange {
        #[trigger] applied_through(s,c,i+1)==applied_through(s,c,i)
    } else {LApplyConfChange(applied_through(s,c,i),applied_through(s,c,i+1),c,i+1,Seq::empty())} by {
        replay_one(s,c,i);
    }
    let p=s.log.take(end);
    lemma_last_conf_index_facts(p);
    let done=applied_through(s,c,end);
    if end==s.commit_index {
        assert forall|i:int| done.conf_index<i<=done.commit_index && i<=done.log.len()
            implies !#[trigger] conf_entry_at(done,i) by {
            assert(!is_conf_entry(p,i));
            if 1<=i<=p.len() {assert(p[i-1]==s.log[i-1]);}
        }
    }
}
}
