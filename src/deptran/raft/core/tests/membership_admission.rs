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

#[test]
fn installation_keeps_progress_by_identity_and_preserves_durable_state() {
    use raft_core::membership::MemberProgress;
    let mut core = configured();
    core.current_term_ = 7;
    core.vote_for_ = 1;
    core.current_leader_id_ = 1;
    core.is_leader_ = true;
    core.append_local(Cmd(42), true, false, 0, 8);
    core.append_local(Cmd(43), true, false, 0, 8);
    core.commit_index_ = 2;
    core.read_quorum_confirmed_term_ = 7;
    core.read_quorum_confirmed_round_ = 19;
    let durable = saved(&core);
    let observations = [
        MemberProgress { site: 2, next: 3, matched: 2 },
        MemberProgress { site: 3, next: 2, matched: 1 },
        MemberProgress { site: 0, next: 3, matched: 2 },
    ];
    core.install_voters(vec![0, 1, 2, 3], &observations);
    assert_eq!(saved(&core), durable);
    assert_eq!(core.peer_sites_, vec![0, 2, 3]);
    assert_eq!((0..3).map(|o| core.peers_.match_index(o)).collect::<Vec<_>>(), vec![2, 2, 1]);
    assert_eq!(core.read_quorum_confirmed_term_, 0);
    assert_eq!(core.read_quorum_confirmed_round_, 0);

    core.install_voters(vec![0, 2, 3], &observations);
    assert_eq!(saved(&core), durable);
    assert!(!core.is_leader_ && !core.gated_ && !core.election_in_progress_);
    assert_eq!(core.current_leader_id_, u16::MAX);
}

#[test]
fn restored_historical_vote_prevents_double_voting_in_the_same_term() {
    let mut core = configured_ungated();
    let initial = saved(&core);
    assert!(!core.restore(4, 9, 1, 0, 0, vec![entry(4, 42)], &mut CoreOutput::new()));
    assert_eq!(saved(&core), initial, "fixed-membership restore must keep its refusal");
    assert!(core.restore_with_membership_history(4, 9, 1, 0, 0,
        vec![entry(4, 42)], &mut CoreOutput::new()));
    assert_eq!(core.vote_for_, 9);
    assert_eq!(core.config_members_, vec![1, 2, 3]);
    let request = |can_term| Event::<Cmd, Batch>::RecvRequestVote {
        stopped: false, candidate_is_current_voter: true, lst_log_idx: 1,
        lst_log_term: 4, can_id: 2, can_term, failover: true, election_debug: false,
    };
    assert_eq!(core.step_checked(request(4), &mut CoreOutput::new()).unwrap().into_vote(), (4, 0));
    assert_eq!(core.vote_for_, 9);
    assert_eq!(core.step_checked(request(5), &mut CoreOutput::new()).unwrap().into_vote(), (5, 1));
    assert_eq!(core.vote_for_, 2);
}

#[test]
fn a_commit_report_can_only_advance_an_already_saved_matching_prefix() {
    use raft_core::membership::CommitInfo;
    let mut core = configured();
    assert!(core.share_commit().is_none());
    append(&mut core, 4, 2, (0, 0), &[(2, 11), (3, 22), (4, 33)], 1);
    let report = core.share_commit().unwrap();
    assert_eq!((report.term, report.index, report.entry_term), (4, 1, 2));
    let (campaign, _) = step::<Batch>(
        &mut core,
        Event::StartElection {
            timer_guarded: false,
            expected_generation: 0,
            now: 0,
            stopped: false,
        },
    );
    assert_eq!(campaign.into_campaign().term_, 5);
    let before = saved(&core);
    for (term, index, entry_term, same_prefix) in [
        (4, 2, 3, false), // different cumulative fingerprint
        (4, 2, 2, true),  // different entry term
        (6, 2, 3, true),  // sender term not yet observed
        (4, 4, 4, true),  // missing entry
        (4, 1, 2, true),  // already committed
    ] {
        let info = CommitInfo {
            term,
            index,
            entry_term,
        };
        let mut out = CoreOutput::new();
        assert!(!core.learn_commit(info, same_prefix, &mut out));
        assert!(out.is_empty());
        assert!(out.take_persist().is_none());
        assert_eq!(saved(&core), before);
    }
    let info = CommitInfo {
        term: 4,
        index: 2,
        entry_term: 3,
    };
    let mut out = CoreOutput::new();
    assert!(core.learn_commit(info, true, &mut out));
    assert_eq!(out.len(), 1);
    assert!(matches!(out.at(0).kind(), CoreActionKind::APPLY_RANGE));
    assert_eq!((out.at(0).from(), out.at(0).to()), (1, 2));
    let note = out.take_persist();
    let after = saved(&core);
    assert_eq!(applied(&before, &note, &after), after);
    assert_eq!(
        after,
        Saved {
            commit: 2,
            ..before
        }
    );
    assert!(core.election_in_progress_ && !core.is_leader_);
    assert_eq!(core.vote_for_, 1);
}
