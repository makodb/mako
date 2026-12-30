//! Composition of concrete-effect certificates under durable publication and
//! authenticated delivery. Local constructors are supplied by the physical
//! transition bridges; this module never assumes RawNext or consensus safety.
use vstd::prelude::*;
use glr::protocol::Raft::{types::*,raft::*};
use glr::protocol::Raft::ghost_log::{ActionLabel,Entry,action_holds,label_compatible};
use glr::protocol::Raft::refinement_proof::{lift::*,state_machine::RaftMessageAction};
verus! {
/// One atomic component of a native invocation. Batches and snapshots may
/// produce several components. `None` records housekeeping with no visible
/// state or output; it is removed before invoking the pinned safety theorem.
pub struct Atom {
    pub before:LState,
    pub after:LState,
    pub constants:LConstants,
    pub label:Option<ActionLabel>,
    pub sent:Seq<LRaftMessage>,
    pub received:Option<LRaftPacket>,
}
pub open spec fn local(before:LState,after:LState,constants:LConstants,label:ActionLabel,sent:Seq<LRaftMessage>)->Atom {
    Atom {before,after,constants,label:Some(label),sent,received:None}
}
pub open spec fn incoming(before:LState,after:LState,constants:LConstants,label:ActionLabel,sent:Seq<LRaftMessage>,
    src:int,msg:LRaftMessage)->Atom {
    Atom {before,after,constants,label:Some(label),sent,received:Some(LRaftPacket {src,dst:constants.my_id,msg})}
}
pub open spec fn quiet(before:LState,after:LState,constants:LConstants)->Atom {
    Atom {before,after,constants,label:None,sent:Seq::empty(),received:None}
}
pub open spec fn spontaneous(label:ActionLabel)->bool {
    match label {
        ActionLabel::Timeout | ActionLabel::ClientRequest {..} | ActionLabel::SendAppendEntries {..}
        | ActionLabel::AdvanceCommitIndex {..} | ActionLabel::BecomeLeader | ActionLabel::StepAside
        | ActionLabel::LoadConfig | ActionLabel::ProposeConfChange {..} | ActionLabel::ApplyConfChange {..}
        | ActionLabel::SendSnapshot {..} | ActionLabel::ShareCommit {..} => true,
        _=>false,
    }
}
pub open spec fn supported(label:ActionLabel)->bool {
    spontaneous(label) || match label {
        ActionLabel::StepDown {..} | ActionLabel::GrantVote {..} | ActionLabel::RejectVote {..}
        | ActionLabel::ReceiveVoteGranted {..} | ActionLabel::HandleAppendResponse {..}
        | ActionLabel::RejectAppendEntries {..} | ActionLabel::FollowerAppendEntries {..}
        | ActionLabel::InstallSnapshot {..} | ActionLabel::LearnCommit {..} => true,
        _=>false,
    }
}
pub open spec fn target(a:Atom)->Option<int> {
    match a.label {
        Some(ActionLabel::SendAppendEntries {follower,..}) | Some(ActionLabel::SendSnapshot {follower,..})=>Some(follower),
        _=>None,
    }
}
pub open spec fn source(a:Atom)->Option<int> {
    match a.received {Some(pkt)=>Some(pkt.src),None=>None}
}
/// This is a checked local-action certificate, not an I/O assumption. The
/// concrete bridge for each production event must establish it. The separate
/// `delivery` contract below supplies only routing and earlier-send causality.
pub open spec fn valid(a:Atom)->bool {
    match a.label {
        None=>a.after==a.before && a.sent.len()==0 && a.received is None,
        Some(label)=>{
            &&& supported(label)
            &&& action_holds(label,a.before,a.after,a.constants,a.sent)
            &&& (spontaneous(label) <==> a.received is None)
            &&& label_compatible(label,Some(match a.received {
                Some(pkt)=>Entry::Recv(pkt.src,pkt.msg),None=>Entry::Tick}))
            &&& (a.received is Some ==> a.received->0.dst==a.constants.my_id)
        },
    }
}
/// Equality of the complete projected state is required; arbitrary native
/// housekeeping cannot be classified as a no-op by an adapter assertion.
pub proof fn quiet_refines(before:LState,after:LState,c:LConstants)
    requires after==before,
    ensures valid(quiet(before,after,c)),
{}

pub proof fn bound_message(a:Atom,pkt:LRaftPacket,label:ActionLabel)
    requires valid(a),a.label==Some(label),a.received==Some(pkt),
    ensures RaftMessageAction(a.before,a.after,a.constants,pkt.msg,a.sent),
{
    match label {
        ActionLabel::StepDown {..}=>{},
        ActionLabel::GrantVote {..}=>{},
        ActionLabel::RejectVote {..}=>{},
        ActionLabel::ReceiveVoteGranted {..}=>{},
        ActionLabel::HandleAppendResponse {..}=>{},
        ActionLabel::RejectAppendEntries {..}=>{},
        ActionLabel::FollowerAppendEntries {..}=>{},
        ActionLabel::InstallSnapshot {..}=>{},
        ActionLabel::LearnCommit {..}=>{},
        _=>{},
    }
}
pub proof fn atom_action(a:Atom,network:Set<LRaftPacket>)
    requires valid(a),a.label is Some,
        a.received is Some ==> network.contains(a.received->0),
    ensures RawActionProducesT(network,a.constants.my_id,a.before,a.after,a.constants,a.sent,source(a),target(a)),
{
    let label=a.label->0;
    if let Some(pkt)=a.received {
        bound_message(a,pkt,label);
        assert(exists|p:LRaftPacket| #[trigger] network.contains(p) && p.dst==a.constants.my_id
            && source(a)==Some(p.src) && RaftMessageAction(a.before,a.after,a.constants,p.msg,a.sent));
    } else {
        match label {
            ActionLabel::ShareCommit {commit,commit_term}=>{assert(LShareCommit(a.before,a.after,a.constants,commit,commit_term,a.sent));},
            ActionLabel::Timeout=>{},
            ActionLabel::ClientRequest {value}=>{assert(LClientRequest(a.before,a.after,a.constants,value,a.sent));},
            ActionLabel::SendAppendEntries {follower,entry_term,entry_value,entry_change,prev_log_index,prev_log_term,has_entry,leader_commit,read_ctx}=>{
                assert(LSendAppendEntries(a.before,a.after,a.constants,follower,entry_term,entry_value,entry_change,
                    prev_log_index,prev_log_term,has_entry,leader_commit,read_ctx,a.sent));
            },
            ActionLabel::AdvanceCommitIndex {new_commit_index}=>{assert(LAdvanceCommitIndex(a.before,a.after,a.constants,new_commit_index,a.sent));},
            ActionLabel::BecomeLeader=>{},ActionLabel::StepAside=>{},ActionLabel::LoadConfig=>{},
            ActionLabel::ProposeConfChange {change}=>{assert(glr::protocol::Raft::membership::LProposeConfChange(a.before,a.after,a.constants,change,a.sent));},
            ActionLabel::ApplyConfChange {conf_index}=>{assert(glr::protocol::Raft::membership::LApplyConfChange(a.before,a.after,a.constants,conf_index,a.sent));},
            ActionLabel::SendSnapshot {follower,snap_index}=>{assert(LSendSnapshot(a.before,a.after,a.constants,follower,snap_index,a.sent));},
            _=>{},
        }
    }
}
pub open spec fn delivery(rs:RaftRawState,a:Atom,emitted:Set<LRaftPacket>)->bool {
    let id=a.constants.my_id;
    &&& 0<=id<rs.num_servers
    &&& a.before==rs.server_states[id] && a.constants==rs.server_constants[id]
    &&& (a.received is Some ==> rs.network.contains(a.received->0))
    &&& (forall|pkt:LRaftPacket| #[trigger] emitted.contains(pkt) ==> {
        &&& pkt.src==id && 0<=pkt.dst<rs.num_servers
        &&& exists|i:int| 0<=i<a.sent.len() && a.sent[i]==pkt.msg
        &&& glr::protocol::Raft::refinement_proof::state_machine::routed_msg(source(a),target(a),pkt)
    })
}
pub open spec fn apply(rs:RaftRawState,a:Atom,emitted:Set<LRaftPacket>)->RaftRawState {
    RaftRawState {server_states:rs.server_states.update(a.constants.my_id,a.after),
        network:rs.network.union(emitted),..rs}
}
pub proof fn concrete_component_step(rs:RaftRawState,a:Atom,emitted:Set<LRaftPacket>)
    requires RawWellFormed(rs),valid(a),delivery(rs,a,emitted),
    ensures RawWellFormed(apply(rs,a,emitted)),
        a.label is Some ==> RawNext(rs,apply(rs,a,emitted)),
        a.label is None ==> apply(rs,a,emitted)==rs,
{
    let done=apply(rs,a,emitted);
    let id=a.constants.my_id;
    if a.label is Some {
        atom_action(a,rs.network);
        assert forall|pkt:LRaftPacket| #[trigger] done.network.contains(pkt) && !rs.network.contains(pkt) implies {
            &&& pkt.src==id && 0<=pkt.dst<rs.num_servers
            &&& exists|i:int| 0<=i<a.sent.len() && a.sent[i]==pkt.msg
            &&& glr::protocol::Raft::refinement_proof::state_machine::routed_msg(source(a),target(a),pkt)
        } by {assert(emitted.contains(pkt));}
        assert(raw_step_by(rs,done,(id,a.sent,source(a),target(a))));
    } else {
        assert(emitted =~= Set::empty());
        assert(done.server_states =~= rs.server_states);
        assert(done.network =~= rs.network);
    }
}
/// Arbitrarily many local no-ops and lost/repeated deliveries can occur between
/// visible components. Remove only equal-state cuts, preserving the last cut.
pub open spec fn weak_behavior(b:RaftRawBehavior)->bool {
    b.len()>0 && RawInit(b[0]) && forall|i:int| 0<=i<b.len()-1
        ==> #[trigger] RawNext(b[i],b[i+1]) || b[i+1]==b[i]
}
pub proof fn compress(b:RaftRawBehavior)->(r:RaftRawBehavior)
    requires weak_behavior(b),
    ensures IsValidRawBehavior(r),r.len()>0,r.last()==b.last(),
    decreases b.len(),
{
    if b.len()==1 {b} else {
        let prefix=b.drop_last();
        assert(weak_behavior(prefix));
        let short=compress(prefix);
        if b.last()==prefix.last() {short} else {
            let out=short.push(b.last());
            let k=b.len()-2;
            assert(RawNext(b[k],b[k+1]) || b[k+1]==b[k]);
            assert(prefix.last()==b[k]);
            assert(RawNext(prefix.last(),b.last()));
            assert forall|i:int| 0<=i<out.len()-1 implies #[trigger] RawNext(out[i],out[i+1]) by {
                if i<short.len()-1 {assert(RawNext(short[i],short[i+1]));}
                else {assert(short.last()==prefix.last());assert(out[i]==short.last());assert(out[i+1]==b.last());}
            }
            out
        }
    }
}
pub proof fn history_safe(b:RaftRawBehavior,atoms:Seq<Atom>,emitted:Seq<Set<LRaftPacket>>)
    requires b.len()==atoms.len()+1,atoms.len()==emitted.len(),RawInit(b[0]),
        forall|i:int| 0<=i<atoms.len() ==> #[trigger] valid(atoms[i]) && delivery(b[i],atoms[i],emitted[i])
            && b[i+1]==apply(b[i],atoms[i],emitted[i]),
    ensures RawElectionSafety(b.last()),RawLogMatching(b.last()),RawStateMachineSafety(b.last()),
        weak_behavior(b),forall|i:int| 0<=i<b.len() ==> #[trigger] RawWellFormed(b[i]),
    decreases atoms.len(),
{
    if atoms.len()>0 {
        let prefix=b.drop_last();
        assert forall|i:int| 0<=i<atoms.drop_last().len() implies #[trigger] valid(atoms.drop_last()[i])
            && delivery(prefix[i],atoms.drop_last()[i],emitted.drop_last()[i])
            && prefix[i+1]==apply(prefix[i],atoms.drop_last()[i],emitted.drop_last()[i]) by {
            assert(valid(atoms[i]));
        }
        history_safe(prefix,atoms.drop_last(),emitted.drop_last());
        let k=atoms.len()-1;
        assert(valid(atoms[k]));
        assert(prefix.last()==b[k]);
        assert(atoms.last()==atoms[k] && emitted.last()==emitted[k]);
        assert(b.last()==apply(b[k],atoms[k],emitted[k]));
        concrete_component_step(prefix.last(),atoms.last(),emitted.last());
        assert forall|i:int| 0<=i<b.len() implies #[trigger] RawWellFormed(b[i]) by {
            if i<prefix.len() {assert(RawWellFormed(prefix[i]));}
        }
    }
    assert forall|i:int| 0<=i<atoms.len() implies #[trigger] RawNext(b[i],b[i+1]) || b[i+1]==b[i] by {
        concrete_component_step(b[i],atoms[i],emitted[i]);
    }
    let raw=compress(b);
    lemma_raw_behaviors_are_safe(raw,raw.len()-1);
}
}

use crate::*;
use crate::membership_coupling::{image,contents};
verus! {
/// The projection fields are ghost observations, not another runtime index.
/// Prefix and command meaning come from the durable snapshot/codec contracts.
pub struct NativeCut<C> {
    pub core:RaftCore<C>,
    pub prefix:Seq<LLogEntry>,
    pub configuration_index:int,
    pub votes:Set<int>,
    pub matched:Map<u64,u64>,
    pub next:Map<u64,u64>,
}
pub open spec fn projected<C>(cut:NativeCut<C>,meaning:spec_fn(C)->(int,LConfChange))->LState {
    image(&cut.core,cut.prefix,meaning,cut.configuration_index,cut.votes,cut.matched,cut.next)
}
/// The finite-history theorem concludes properties of the actual physical
/// cores. Every non-stuttering local certificate is established by a concrete
/// effect bridge; the history premise adds only actor ordering, authenticated
/// earlier-send delivery, and publication at the successful durable cut.
pub proof fn native_history_safe<C>(b:RaftRawBehavior,atoms:Seq<Atom>,emitted:Seq<Set<LRaftPacket>>,
    left:NativeCut<C>,right:NativeCut<C>,meaning:spec_fn(C)->(int,LConfChange))
    requires b.len()==atoms.len()+1,atoms.len()==emitted.len(),RawInit(b[0]),
        forall|i:int| 0<=i<atoms.len() ==> #[trigger] valid(atoms[i]) && delivery(b[i],atoms[i],emitted[i])
            && b[i+1]==apply(b[i],atoms[i],emitted[i]),
        left.core.inv(),right.core.inv(),left.prefix.len()==left.core.snapidx_,right.prefix.len()==right.core.snapidx_,
        (left.core.site_id_ as int)<b.last().num_servers,(right.core.site_id_ as int)<b.last().num_servers,
        b.last().server_states[left.core.site_id_ as int]==projected(left,meaning),
        b.last().server_states[right.core.site_id_ as int]==projected(right,meaning),
    ensures
        left.core.is_leader_ && right.core.is_leader_ && left.core.current_term_==right.core.current_term_
            ==> left.core.site_id_==right.core.site_id_,
        forall|k:int| 0<=k<left.core.commit_index_ && k<right.core.commit_index_
            ==> (#[trigger] contents(&left.core,left.prefix,meaning)[k])==contents(&right.core,right.prefix,meaning)[k],
{
    history_safe(b,atoms,emitted);
    left.core.raft_log_.lemma_wf_bounds();right.core.raft_log_.lemma_wf_bounds();
    let rs=b.last();let l=left.core.site_id_ as int;let r=right.core.site_id_ as int;
    assert forall|k:int| 0<=k<left.core.commit_index_ && k<right.core.commit_index_ implies
        (#[trigger] contents(&left.core,left.prefix,meaning)[k])==contents(&right.core,right.prefix,meaning)[k] by {
        assert(rs.server_states[l].log[k]==rs.server_states[r].log[k]);
    }
}
}
