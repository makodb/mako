//! Leader-local admission settings and bounded waits for embedded callers.
use crate::{runtime::Message, AdmissionError, Host, HostError, MembershipChange, Proposal};
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Inclusive limits. Set either to zero to require the exact log tip.
///
/// Growing one voter to two makes the next write wait while the new voter
/// copies the gap. The defaults were measured to keep that wait at about
/// 0.1 s or less. Higher limits promote sooner and can pause writes longer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromotionLimits {
    pub max_entries: u64,
    pub max_bytes: u64,
}
impl Default for PromotionLimits {
    fn default() -> Self {
        Self {
            max_entries: 5_000,
            max_bytes: 2 << 20,
        }
    }
}

/// The leader's observation of a single learner. Only accepted replies in
/// this term count. For missing history compacted before the leader began
/// tracking this learner, the byte count is a lower bound until installation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearnerStatus {
    pub id: u16,
    pub matched: u64,
    pub last: u64,
    pub entries_behind: u64,
    pub bytes_behind: u128,
    pub offline: bool,
    pub snapshot_required: bool,
    pub installing_snapshot: bool,
    pub ready: bool,
}

impl std::fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LearnerNotCaughtUp(s) => write!(
                f,
                "learner {} is {} entries and {}{} bytes behind (matched {}, last {}, offline={}, snapshot_required={}, installing_snapshot={})",
                s.id, s.entries_behind, if s.snapshot_required { "at least " } else { "" },
                s.bytes_behind, s.matched, s.last, s.offline, s.snapshot_required, s.installing_snapshot
            ),
            _ => write!(f, "{self:?}"),
        }
    }
}

impl Host {
    /// Replace both limits together on this replica. Each leader applies its
    /// local settings at admission. Restart uses the supplied configuration.
    pub fn set_promotion_limits(&self, limits: PromotionLimits) -> Result<(), HostError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(Message::PromotionLimits(limits, tx))
            .map_err(|_| HostError::Unavailable("promotion settings queue unavailable".into()))?;
        rx.recv().map_err(|_| HostError::Unknown)?
    }

    /// Retry only a promotion known to have been refused before admission.
    /// Recheck both fences in the owner loop on each attempt. Never retry an
    /// uncertain append. The caller must use the same deadline for application.
    pub fn change_membership_at_until(
        &self,
        term: u64,
        index: u64,
        change: MembershipChange,
        deadline: Instant,
    ) -> Result<Proposal, AdmissionError> {
        let mut last = AdmissionError::Unavailable("membership deadline elapsed".into());
        while Instant::now() < deadline {
            match self.submit_membership(term, Some(index), change.clone(), Some(deadline)) {
                Err(
                    error @ (AdmissionError::LearnerNotCaughtUp(_)
                    | AdmissionError::MembershipPending),
                ) if matches!(change, MembershipChange::Promote(_)) => {
                    last = error;
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                // The final attempt may expire in the queue. Keep the gap
                // from the last refusal, but never mask an unknown append.
                Err(error @ AdmissionError::Unavailable(_)) if Instant::now() >= deadline => {
                    if !matches!(last, AdmissionError::LearnerNotCaughtUp(_)) {
                        last = error;
                    }
                    break;
                }
                result => return result,
            }
        }
        if matches!(last, AdmissionError::LearnerNotCaughtUp(_)) {
            return Err(last);
        }
        // Even the first attempt can spend its whole budget behind a write.
        // Use a published gap only for the same leader and configuration,
        // without waiting for another publication after the deadline.
        if let MembershipChange::Promote(id) = change {
            let Some(published) = self.shared.status.try_lock() else {
                return Err(last);
            };
            let status = &published.value;
            if status.leader_term() == Some(term) && status.membership.index == index {
                if let Some(gap) = status.learners.iter().find(|s| s.id == id && !s.ready) {
                    return Err(AdmissionError::LearnerNotCaughtUp(*gap));
                }
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::membership_core::{learner_ready, Readiness};

    fn at_limit() -> Readiness {
        let limits = PromotionLimits::default();
        Readiness {
            current: 11,
            captured: 11,
            reply_age_ns: Some(299),
            timeout_ns: 300,
            compacted: 0,
            next: u64::MAX,
            installing: false,
            admitted: 0,
            matched: u64::MAX - limits.max_entries,
            last: u64::MAX,
            bytes: limits.max_bytes.into(),
            max_entries: limits.max_entries,
            max_bytes: limits.max_bytes,
        }
    }

    #[test]
    fn promotion_limits_are_independent_inclusive_and_do_not_wrap() {
        let p = at_limit();
        assert_eq!((p.max_entries, p.max_bytes), (5_000, 2 << 20));
        assert!(learner_ready(p));
        assert!(learner_ready(Readiness {
            matched: p.matched + 1,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            matched: p.matched - 1,
            ..p
        }));
        assert!(learner_ready(Readiness {
            bytes: p.bytes - 1,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            bytes: p.bytes + 1,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            matched: 1,
            last: 0,
            ..p
        }));
        let max = Readiness {
            matched: 0,
            max_entries: u64::MAX,
            bytes: u64::MAX.into(),
            max_bytes: u64::MAX,
            ..p
        };
        assert!(learner_ready(max));
        assert!(!learner_ready(Readiness {
            bytes: max.bytes + 1,
            ..max
        }));
    }

    #[test]
    fn either_zero_limit_requires_the_tip_even_for_empty_entries() {
        let p = at_limit();
        for (max_entries, max_bytes) in [(0, 1), (1, 0), (0, 0)] {
            let exact = Readiness {
                max_entries,
                max_bytes,
                bytes: 0,
                matched: p.last,
                ..p
            };
            assert!(learner_ready(exact));
            assert!(!learner_ready(Readiness {
                matched: p.last - 1,
                ..exact
            }));
        }
    }

    #[test]
    fn stale_unanswered_and_incomplete_snapshot_probes_are_not_ready() {
        let p = at_limit();
        assert!(learner_ready(Readiness {
            admitted: p.matched,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            admitted: p.matched + 1,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            captured: p.current - 1,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            reply_age_ns: None,
            ..p
        }));
        assert!(!learner_ready(Readiness {
            reply_age_ns: Some(p.timeout_ns),
            ..p
        }));
        assert!(!learner_ready(Readiness {
            reply_age_ns: Some(u128::MAX),
            ..p
        }));
    }

    #[test]
    fn a_learner_that_needs_a_snapshot_is_not_ready_at_any_gap() {
        // Every other condition holds, with no gap at all and the widest limits.
        let p = Readiness {
            matched: 90,
            last: 90,
            next: 91,
            compacted: 90,
            bytes: 0,
            max_entries: u64::MAX,
            max_bytes: u64::MAX,
            ..at_limit()
        };
        assert!(learner_ready(p));
        for refused in [
            Readiness {
                installing: true,
                ..p
            },
            Readiness { next: 0, ..p },
            Readiness { next: 90, ..p },
            Readiness { compacted: 91, ..p },
            Readiness { matched: 89, ..p },
        ] {
            assert!(!learner_ready(refused));
        }
        assert!(!learner_ready(Readiness {
            compacted: 0,
            next: 0,
            matched: 0,
            last: 0,
            ..p
        }));
    }
}
