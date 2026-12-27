#![cfg(feature = "protocol")]
//! Candidate retained-view histories. Physical snapshot retention is a separate
//! adapter obligation; this explores capture/check order against distributed
//! locks and partial installs, using the production certification predicate.
use std::collections::{HashSet, VecDeque};
use sto_core::protocol::verified::read_view::{same_view, Round};

#[test]
fn round_requires_every_capture_then_every_check_and_keeps_failures() {
    assert!(Round::new(0).is_none());
    assert!(Round::new(257).is_none());
    let mut round = Round::new(2).unwrap();
    assert!(round.record_capture(1));
    assert!(round.record_capture(0));
    assert!(!round.ready());
    assert!(round.begin_validation());
    assert!(round.record_check(0, true));
    assert!(!round.ready());
    assert!(round.record_check(1, true));
    assert!(round.ready());
    assert!(!round.record_capture(0));
    assert!(!round.ready());

    let mut early = Round::new(2).unwrap();
    assert!(early.record_capture(0));
    assert!(!early.begin_validation());
    assert!(!early.record_capture(1));
    assert!(!early.ready());

    for bad_member in [0, 2] {
        let mut failed = Round::new(2).unwrap();
        assert!(failed.record_capture(0));
        assert!(failed.record_capture(1));
        assert!(failed.begin_validation());
        assert!(!failed.record_check(bad_member, false));
        assert!(!failed.record_check(0, true));
        assert!(!failed.record_check(1, true));
        assert!(!failed.ready());
    }
    let mut foreign = Round::new(2).unwrap();
    assert!(foreign.record_capture(0));
    assert!(foreign.record_capture(1));
    assert!(foreign.begin_validation());
    assert!(!foreign.record_check(2, true));
    assert!(!foreign.ready());

    let mut duplicate = Round::new(2).unwrap();
    assert!(duplicate.record_capture(0));
    assert!(!duplicate.record_capture(0));
    assert!(!duplicate.begin_validation());
}

#[test]
fn certification_rejects_changed_generation_epoch_and_pending_writers() {
    assert!(same_view(7, 7, 4, 4, 0));
    assert!(!same_view(7, 8, 4, 4, 0));
    assert!(!same_view(7, 7, 4, 5, 0));
    assert!(!same_view(7, 7, 4, 4, 1));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rule {
    Complete,
    EarlyChecks,
    IgnoreGeneration,
    IgnoreWriters,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct State {
    generation: [u64; 2],
    locked: u8,
    installed: u8,
    released: u8,
    writer: u8,
    captured: [Option<u64>; 2],
    checked: u8,
    checking: bool,
    cut: Option<[u64; 2]>,
}
impl State {
    fn initial() -> Self {
        Self {
            generation: [0; 2],
            locked: 0,
            installed: 0,
            released: 0,
            writer: 0,
            captured: [None; 2],
            checked: 0,
            checking: false,
            cut: None,
        }
    }
    fn candidate_round(&self) -> Round {
        let mut round = Round::new(2).unwrap();
        for member in 0..2 {
            if self.captured[member].is_some() {
                assert!(round.record_capture(member));
            }
        }
        if self.checking {
            assert!(round.begin_validation());
        }
        for member in 0..2 {
            if self.checked & (1 << member) != 0 {
                assert!(round.record_check(member, true));
            }
        }
        round
    }
    fn successors(&self, rule: Rule) -> Vec<(String, Self)> {
        let mut out = Vec::new();
        if self.writer < 2 {
            for member in 0..2 {
                let bit = 1 << member;
                if self.locked & bit == 0 && self.installed == 0 {
                    let mut next = self.clone();
                    next.locked |= bit;
                    out.push((format!("writer {} locks {member}", self.writer), next));
                }
                if self.locked == 3 && self.installed & bit == 0 {
                    let mut next = self.clone();
                    next.installed |= bit;
                    next.generation[member] += 1;
                    out.push((format!("writer {} installs {member}", self.writer), next));
                }
                if self.installed & bit != 0 && self.released & bit == 0 {
                    let mut next = self.clone();
                    next.released |= bit;
                    out.push((format!("writer {} releases {member}", self.writer), next));
                }
            }
            if self.released == 3 {
                let mut next = self.clone();
                next.writer += 1;
                next.locked = 0;
                next.installed = 0;
                next.released = 0;
                out.push(("next writer".into(), next));
            }
        }
        for member in 0..2 {
            if self.captured[member].is_none() && (!self.checking || rule == Rule::EarlyChecks) {
                let mut next = self.clone();
                next.captured[member] = Some(self.generation[member]);
                if next.captured.iter().all(Option::is_some) {
                    next.cut = Some(self.generation);
                }
                out.push((
                    format!("capture {member} at {}", self.generation[member]),
                    next,
                ));
            }
        }
        if !self.checking
            && (self.captured.iter().all(Option::is_some) || rule == Rule::EarlyChecks)
        {
            let mut next = self.clone();
            next.checking = true;
            out.push(("begin checks".into(), next));
        }
        if self.checking {
            for member in 0..2 {
                let bit = 1 << member;
                if self.checked & bit != 0 {
                    continue;
                }
                let Some(captured) = self.captured[member] else {
                    continue;
                };
                let writers = u64::from(self.locked & bit != 0 && self.released & bit == 0);
                let current = if rule == Rule::IgnoreGeneration {
                    captured
                } else {
                    self.generation[member]
                };
                let writers = if rule == Rule::IgnoreWriters {
                    0
                } else {
                    writers
                };
                if same_view(captured, current, 1, 1, writers) {
                    let mut next = self.clone();
                    next.checked |= bit;
                    out.push((format!("certify {member}"), next));
                }
                // Refusal is terminal and cannot produce a result. No successor
                // is needed to check successful retained-view histories.
            }
        }
        out
    }
}

fn explore(rule: Rule) -> (usize, usize, Option<Vec<String>>) {
    let initial = State::initial();
    let mut visited = HashSet::from([initial.clone()]);
    let mut queue = VecDeque::from([(initial, Vec::new())]);
    let mut completed = 0;
    while let Some((state, trace)) = queue.pop_front() {
        if rule == Rule::Complete {
            assert_eq!(state.candidate_round().ready(), state.checked == 3);
        }
        if state.checked == 3 {
            completed += 1;
            let view = state.captured.map(Option::unwrap);
            // Both writers atomically replace the two rows. A certified view
            // must match the common capture cut and one complete writer state.
            if Some(view) != state.cut || view[0] != view[1] {
                return (visited.len(), completed, Some(trace));
            }
            continue;
        }
        for (event, next) in state.successors(rule) {
            if visited.insert(next.clone()) {
                let mut next_trace = trace.clone();
                next_trace.push(event);
                queue.push_back((next, next_trace));
            }
        }
    }
    (visited.len(), completed, None)
}

#[test]
fn retained_view_capture_has_a_common_cut_across_partial_installs() {
    let (states, completed, failure) = explore(Rule::Complete);
    assert!(
        states > 100 && completed > 0,
        "nonempty exhaustive exploration"
    );
    assert_eq!(failure, None);
    println!("retained view: {states} states, {completed} successful captures");
}

#[test]
fn history_controls_expose_missing_capture_generation_or_writer_checks() {
    for rule in [
        Rule::EarlyChecks,
        Rule::IgnoreGeneration,
        Rule::IgnoreWriters,
    ] {
        let (_, _, trace) = explore(rule);
        assert!(
            trace.is_some(),
            "missing semantic counterexample for {rule:?}"
        );
        println!("{rule:?}: {}", trace.unwrap().join("; "));
    }
}

mod delivery {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use sto_core::protocol::{contracts::Transport, journal::MemoryLog, remote::Remotes, wire::*};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fault {
        None,
        Generation,
        Epoch,
        Writer,
        LostCapture,
        StaleCheck,
        WrongShape,
    }
    struct State {
        captured: [bool; 2],
        sequences: [u64; 2],
        trace: Vec<(usize, Action)>,
        facts: [Option<ReadViewCheck>; 2],
    }
    struct Network {
        fault: Fault,
        state: Mutex<State>,
    }
    impl Network {
        fn new(fault: Fault) -> Arc<Self> {
            Arc::new(Self {
                fault,
                state: Mutex::new(State {
                    captured: [false; 2],
                    sequences: [0; 2],
                    trace: Vec::new(),
                    facts: [None; 2],
                }),
            })
        }
    }
    impl Transport for Network {
        fn call(&self, endpoint: &str, message: Message, _: Duration) -> Result<Reply> {
            let member = match endpoint {
                "a" => 0,
                "b" => 1,
                _ => panic!("unconfigured peer"),
            };
            let mut state = self.state.lock().unwrap();
            match message {
                Message::OpenStream { .. } => Ok(Reply::OpenStream(Ok(100 + member as u64))),
                Message::Participant(request) => {
                    assert_eq!(request.identity.incarnation, 100 + member as u64);
                    state.sequences[member] += 1;
                    assert_eq!(request.identity.sequence, state.sequences[member]);
                    state.trace.push((member, request.action.clone()));
                    let result = match request.action {
                        Action::CaptureReadView { owner } | Action::CaptureScopedReadView { owner, .. } => {
                            assert_eq!(owner as usize, member);
                            state.captured[member] = true;
                            if member == 1 && self.fault == Fault::LostCapture {
                                return Err(Error::new(
                                    ErrorCode::Transport,
                                    "lost capture acknowledgement",
                                ));
                            }
                            Value::Done
                        }
                        Action::CheckReadView { owner } => {
                            assert_eq!(owner as usize, member);
                            assert_eq!(
                                state.captured, [true; 2],
                                "check preceded the capture barrier"
                            );
                            if let Some(check) = state.facts[member] {
                                Value::ReadView(check)
                            } else if member == 1 && self.fault == Fault::WrongShape {
                                Value::Done
                            } else {
                                Value::ReadView(ReadViewCheck {
                                    captured_generation: 7,
                                    current_generation: if member == 1
                                        && self.fault == Fault::Generation
                                    {
                                        8
                                    } else {
                                        7
                                    },
                                    captured_epoch: 3,
                                    current_epoch: if member == 1 && self.fault == Fault::Epoch {
                                        4
                                    } else {
                                        3
                                    },
                                    writers: u64::from(member == 1 && self.fault == Fault::Writer),
                                })
                            }
                        }
                        Action::Heartbeat { owner } => {
                            assert_eq!(owner as usize, member);
                            assert!(state.captured[member]);
                            Value::Done
                        }
                        Action::Abort => {
                            state.captured[member] = false;
                            Value::Done
                        }
                        _ => panic!("unexpected read-view operation"),
                    };
                    let mut identity = request.identity;
                    if member == 1
                        && self.fault == Fault::StaleCheck
                        && matches!(request.action, Action::CheckReadView { .. })
                    {
                        identity.sequence -= 1;
                    }
                    Ok(Reply::Participant(Response {
                        identity,
                        result: Ok(result),
                    }))
                }
                _ => panic!("unexpected read-view message"),
            }
        }
    }
    fn remotes(network: Arc<Network>) -> Remotes {
        Remotes::new(
            network,
            Arc::new(BTreeMap::from([(0, "a".into()), (1, "b".into())])),
            BTreeMap::new(),
            Stream { node: 0, worker: 0 },
            Identity {
                incarnation: 42,
                attempt: 1,
                sequence: 0,
                term: 0,
            },
            Arc::new(MemoryLog::new(0)),
            Duration::from_millis(10),
        )
    }
    #[test]
    fn scoped_capture_sends_the_same_scope_to_every_original_owner() {
        use sto_core::protocol::write_reservations::Scope;
        let network = Network::new(Fault::None);
        let mut remote = remotes(network.clone());
        let scope = Scope::new(7, vec![0, 0xff]).unwrap();
        assert_eq!(remote.capture_scoped_read_view(&scope).unwrap(), vec![0, 1]);
        assert_eq!(network.state.lock().unwrap().trace, vec![
            (0, Action::CaptureScopedReadView { owner: 0, scope: scope.clone() }),
            (1, Action::CaptureScopedReadView { owner: 1, scope }),
            (0, Action::CheckReadView { owner: 0 }),
            (1, Action::CheckReadView { owner: 1 }),
        ]);
        remote.abort().unwrap();
        assert_eq!(network.state.lock().unwrap().captured, [false; 2]);
    }
    #[test]
    fn complete_capture_checks_every_owner_then_keeps_the_same_membership() {
        let network = Network::new(Fault::None);
        let mut remote = remotes(network.clone());
        let owners = remote.capture_read_view().unwrap();
        assert_eq!(owners, vec![0, 1]);
        assert_eq!(
            network.state.lock().unwrap().trace,
            vec![
                (0, Action::CaptureReadView { owner: 0 }),
                (1, Action::CaptureReadView { owner: 1 }),
                (0, Action::CheckReadView { owner: 0 }),
                (1, Action::CheckReadView { owner: 1 }),
            ]
        );
        assert!(remote.read_view_is_current(&[]).is_err());
        assert!(remote.read_view_is_current(&[0]).is_err());
        assert!(remote.read_view_is_current(&owners).unwrap());
        remote.heartbeat().unwrap();
        remote.abort().unwrap();
        assert_eq!(network.state.lock().unwrap().captured, [false; 2]);
    }
    #[test]
    fn writer_admission_checks_all_original_owners_and_prioritizes_stale_over_pending() {
        use sto_core::protocol::write_reservations::Admission;
        let network = Network::new(Fault::None);
        let mut remote = remotes(network.clone());
        let owners = remote.capture_read_view().unwrap();
        let base = ReadViewCheck {
            captured_generation: 7,
            current_generation: 7,
            captured_epoch: 3,
            current_epoch: 3,
            writers: 0,
        };
        let pending = ReadViewCheck { writers: 1, ..base };
        let stale = ReadViewCheck {
            current_generation: 8,
            ..base
        };
        let epoch = ReadViewCheck {
            current_epoch: 4,
            ..base
        };
        for (facts, expected) in [
            ([base, base], Ok(Admission::Admitted)),
            ([pending, base], Ok(Admission::WriterBusy)),
            ([base, pending], Ok(Admission::WriterBusy)),
            ([pending, stale], Ok(Admission::SnapshotChanged)),
            ([stale, pending], Ok(Admission::SnapshotChanged)),
            ([pending, epoch], Err(ErrorCode::Conflict)),
            ([stale, epoch], Err(ErrorCode::Conflict)),
            ([base, base], Ok(Admission::Admitted)),
        ] {
            {
                let mut state = network.state.lock().unwrap();
                state.facts = facts.map(Some);
                state.trace.clear();
            }
            assert_eq!(
                remote.read_view_admission(&owners).map_err(|e| e.code),
                expected
            );
            assert_eq!(
                network.state.lock().unwrap().trace,
                vec![
                    (0, Action::CheckReadView { owner: 0 }),
                    (1, Action::CheckReadView { owner: 1 }),
                ]
            );
        }
        for wrong in [vec![], vec![0], vec![1, 0], vec![0, 0], vec![0, 1, 2]] {
            network.state.lock().unwrap().trace.clear();
            assert_eq!(
                remote.read_view_admission(&wrong).unwrap_err().code,
                ErrorCode::Invalid
            );
            assert!(network.state.lock().unwrap().trace.is_empty());
            assert_eq!(remote.owners(), owners);
        }
        remote.abort().unwrap();
    }
    #[test]
    fn a_changed_generation_incarnation_or_pending_writer_refuses_publication() {
        for fault in [Fault::Generation, Fault::Epoch, Fault::Writer] {
            let network = Network::new(fault);
            let mut remote = remotes(network.clone());
            assert_eq!(
                remote.capture_read_view().unwrap_err().code,
                ErrorCode::Busy,
                "{fault:?}"
            );
            remote.abort().unwrap();
            assert_eq!(network.state.lock().unwrap().captured, [false; 2]);
        }
    }
    #[test]
    fn lost_capture_and_mismatched_check_replies_keep_every_peer_for_cleanup() {
        for fault in [Fault::LostCapture, Fault::StaleCheck, Fault::WrongShape] {
            let network = Network::new(fault);
            let mut remote = remotes(network.clone());
            assert_eq!(
                remote.capture_read_view().unwrap_err().code,
                ErrorCode::Transport,
                "{fault:?}"
            );
            assert_eq!(remote.owners(), vec![0, 1]);
            remote.abort().unwrap();
            assert_eq!(network.state.lock().unwrap().captured, [false; 2]);
        }
    }
}
