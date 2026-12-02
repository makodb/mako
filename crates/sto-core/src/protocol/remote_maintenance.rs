//! A scheduling budget is not evidence that an original remote lease failed.
use super::*;

/// Visit original members within one shared budget. False means some requests
/// were not started. Actual request failures always win over budget exhaustion,
/// including a failed request followed by unvisited members.
pub(super) fn visit<T>(
    peers: impl ExactSizeIterator<Item = T>,
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut request: impl FnMut(T, Duration) -> Result<()>,
) -> Result<bool> {
    let count = peers.len();
    let mut failure = None;
    for (index, peer) in peers.enumerate() {
        let remaining = deadline.saturating_duration_since(now());
        let timeout = remaining / (count - index) as u32;
        if timeout.is_zero() {
            return failure.map_or(Ok(false), Err);
        }
        if let Err(error) = request(peer, timeout) {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(true), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_budget_defers_without_a_request() {
        let deadline = Instant::now();
        assert!(!visit(0..2, deadline, || deadline, |_, _| panic!("no budget")).unwrap());
    }

    #[test]
    fn budget_expiring_between_members_does_not_claim_full_renewal() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(2);
        let mut clock = [start, deadline].into_iter();
        let mut visited = Vec::new();
        assert!(!visit(
            0..2,
            deadline,
            || clock.next().unwrap(),
            |peer, timeout| {
                assert_eq!(timeout, Duration::from_secs(1));
                visited.push(peer);
                Ok(())
            }
        )
        .unwrap());
        assert_eq!(visited, [0]);
    }

    #[test]
    fn no_zero_timeout_request_when_budget_rounds_down() {
        let start = Instant::now();
        assert!(!visit(
            0..2,
            start + Duration::from_nanos(1),
            || start,
            |_, _| panic!("timeout rounds to zero")
        )
        .unwrap());
    }

    #[test]
    fn a_real_failure_survives_later_budget_exhaustion() {
        for code in [
            ErrorCode::Transport,
            ErrorCode::Conflict,
            ErrorCode::RouteChanged,
        ] {
            let start = Instant::now();
            let deadline = start + Duration::from_secs(2);
            let mut clock = [start, deadline].into_iter();
            let error = visit(
                0..2,
                deadline,
                || clock.next().unwrap(),
                |peer, _| {
                    assert_eq!(peer, 0);
                    Err(Error::new(code, "original failure"))
                },
            )
            .unwrap_err();
            assert_eq!(error.code, code);
            assert_eq!(error.message, "original failure");
        }
    }

    #[test]
    fn complete_round_still_reports_the_first_failed_member() {
        let now = Instant::now();
        let mut visited = Vec::new();
        let error = visit(
            0..3,
            now + Duration::from_secs(3),
            || now,
            |peer, _| {
                visited.push(peer);
                match peer {
                    0 => Err(Error::new(ErrorCode::Transport, "first")),
                    1 => Err(Error::new(ErrorCode::Conflict, "second")),
                    _ => Ok(()),
                }
            },
        )
        .unwrap_err();
        assert_eq!(visited, [0, 1, 2]);
        assert_eq!(error.code, ErrorCode::Transport);
        assert_eq!(error.message, "first");
    }

    #[test]
    fn complete_acknowledged_round_reports_full_renewal() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(2);
        let mut clock = [start, start + Duration::from_secs(1)].into_iter();
        let mut visited = Vec::new();
        assert!(visit(
            0..2,
            deadline,
            || clock.next().unwrap(),
            |peer, timeout| {
                assert_eq!(timeout, Duration::from_secs(1));
                visited.push(peer);
                Ok(())
            }
        )
        .unwrap());
        assert_eq!(visited, [0, 1]);
    }
}
