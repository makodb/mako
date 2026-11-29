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
