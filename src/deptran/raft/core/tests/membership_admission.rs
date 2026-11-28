//! New host admission never changes the fixed membership API or message shape.
mod common;
use common::*;
use raft_core::*;

#[test]
fn new_member_admission_preserves_shape_checks_and_log_persistence() {
    let mut core=configured_ungated();
    let batch=batch(&[(1,42)]);
    let request=|member,sender,term,prev_index,prev_term| Event::RecvAppendEntries {
        wire:&batch, stopped:false,sender_is_current_voter:member,has_cmd:true,
        leader_current_term:term,leader_site_id:sender,leader_prev_log_index:prev_index,
        leader_prev_log_term:prev_term,leader_commit_index:1,failover:true,
    };
    assert!(core.step_checked(request(true,4,1,0,0),&mut CoreOutput::new()).is_none());
    for (member,sender,term,index,prev_term) in [(false,4,1,0,0),(true,1,1,0,0),(true,u16::MAX,1,0,0),(true,4,0,0,0),(true,4,1,0,1)] {
        assert!(core.step_from_member(request(member,sender,term,index,prev_term),&mut CoreOutput::new()).is_none());
        assert_eq!(core.current_term_,0);
        assert_eq!(core.commit_index_,0);
    }
    let mut output=CoreOutput::new();
    assert_eq!(core.step_from_member(request(true,4,1,0,0),&mut output).unwrap().into_append().1,1);
    assert_eq!(core.config_members_,vec![1,2,3],"contact cannot install voter membership");
    assert_eq!(core.commit_index_,1);
    let note=output.take_persist().unwrap();
    assert!(note.hard_ && note.commit_==1 && note.log_from_==1);
}

#[test]
fn snapshot_override_is_explicit_and_does_not_install_membership() {
    let mut core=configured_ungated();
    let event=|membership_override| Event::<Cmd,Batch>::RecvInstallSnapshot {
        membership_override,term:2,leader_site_id:4,last_included_index:7,
        last_included_term:1,applied:0,stopped:false,failover:true,
    };
    assert!(!core.step(event(None),&mut CoreOutput::new()).into_install_contact().1);
    assert!(!core.step(event(Some(false)),&mut CoreOutput::new()).into_install_contact().1);
    let mut out=CoreOutput::new();
    assert_eq!(core.step(event(Some(true)),&mut out).into_install_contact(),(2,true,true));
    assert_eq!(core.config_members_,vec![1,2,3]);
    assert_eq!(core.commit_index_,0);
    assert!(out.take_persist().unwrap().hard_);
}
