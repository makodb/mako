//! Sequential participant identity and terminal receipts. This is application
//! protocol state only; it neither reads a tree nor implements transaction CC.
use crate::protocol::journal::TransactionId;
use crate::protocol::wire::{Action, Error, ErrorCode, Request, Response, Result, Value};

use crate::protocol::verified::admission::{
    self as core, Claim, Decision, Header, Operation, Refusal,
};
use crate::protocol::verified::sessions;
pub use core::Phase;

fn operation(action: &Action) -> Operation {
    match action {
        Action::Install { .. } => Operation::Install,
        Action::Abort => Operation::Abort,
        Action::Validate => Operation::Validate,
        _ => Operation::Ordinary,
    }
}
fn header(request: &Request) -> Header {
    Header {
        incarnation: request.identity.incarnation,
        attempt: request.identity.attempt,
        sequence: request.identity.sequence,
        term: request.identity.term,
        node: request.stream.node,
        worker: request.stream.worker,
    }
}
pub enum Admission {
    Begin,
    Continue,
    Reply(Response),
}
pub struct Session {
    binding: Option<(u64, u64)>,
    // Zero preserves the unnumbered, monotone stream contract.
    number: u64,
    /// The numbered transaction this lease belongs to. Its binding is one run
    /// of it, so a server which runs a request again gets a fresh lease.
    claimed: Option<TransactionId>,
    phase: Phase,
    last: Option<Request>,
    response: Option<Response>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            binding: None,
            number: 0,
            claimed: None,
            phase: Phase::Idle,
            last: None,
            response: None,
        }
    }
}
impl Session {
    /// Execution packets carry only the lease. Name the transaction it was
    /// claimed for.
    pub(crate) fn claimed(&self, lease: u64) -> Option<TransactionId> {
        self.claimed
            .filter(|_| self.binding.is_some_and(|(_, current)| current == lease))
    }

    pub fn owns_transaction(&self, request: &crate::protocol::wire::TransactionRequest) -> bool {
        self.binding.is_some_and(|(nonce, lease)| {
            lease == request.lease
                && self
                    .claimed
                    .map_or(nonce == request.id.incarnation, |id| id == request.id)
        }) && self.last.as_ref().is_some_and(|last| {
            last.stream.node == request.id.coordinator
                && last.stream.worker == request.id.worker
                && last.identity.incarnation == request.lease
                && last.identity.attempt == request.id.attempt
                && last.identity.term == request.term
        })
    }
    pub fn seal_external(&mut self) {
        self.phase = Phase::Sealed;
    }
    pub fn finish_external(&mut self, outcome: crate::protocol::journal::Outcome) {
        self.phase = match outcome {
            crate::protocol::journal::Outcome::Commit => Phase::Committed,
            crate::protocol::journal::Outcome::Abort => Phase::Aborted,
        };
    }
    /// Replace only a physically cleaned-up stream. The receiver mints a fresh
    /// lease, so a delayed OPEN cannot make its old data packets current again.
    /// Repeating the current OPEN returns the same lease after a lost reply.
    pub fn claim(&mut self, nonce: u64, fresh_lease: u64) -> Result<u64> {
        self.claim_attempt(nonce, None, fresh_lease)
    }
    pub(crate) fn claim_attempt(
        &mut self,
        nonce: u64,
        claimed: Option<TransactionId>,
        fresh_lease: u64,
    ) -> Result<u64> {
        let number = claimed.map_or(0, |id| id.attempt);
        let decision = if self.number == 0 && number == 0 {
            core::claim(self.phase, self.binding, nonce, fresh_lease)
        } else {
            sessions::claim_attempt(
                self.phase,
                self.binding,
                self.number,
                nonce,
                number,
                fresh_lease,
            )
        };
        match decision {
            Claim::Existing(lease) => return Ok(lease),
            Claim::Invalid => return Err(Error::new(ErrorCode::Invalid, "invalid stream claim")),
            Claim::Unknown => {
                return Err(Error::new(
                    ErrorCode::Unknown,
                    "stream has an unresolved outcome",
                ))
            }
            Claim::Busy => {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "stream has a retained transaction",
                ))
            }
            Claim::Collision => {
                return Err(Error::new(ErrorCode::Capacity, "stream lease collision"))
            }
            Claim::New => (),
        }
        self.binding = Some((nonce, fresh_lease));
        self.number = number;
        self.claimed = claimed;
        self.phase = Phase::Idle;
        self.last = None;
        self.response = None;
        Ok(fresh_lease)
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn active(&self) -> bool {
        core::active(self.phase)
    }

    pub fn admit(&self, request: &Request, minimum_term: u32) -> Admission {
        let decision = core::admit(
            self.phase,
            self.binding
                .filter(|_| sessions::on_lease(self.number, request.identity.attempt))
                .map(|(_, lease)| lease),
            self.last.as_ref().map(header),
            header(request),
            operation(&request.action),
            minimum_term,
            request.action.valid(),
            self.last.as_ref() == Some(request) && self.response.is_some(),
        );
        let rejected = if matches!(request.action, Action::Install { .. }) {
            ErrorCode::Unknown
        } else {
            ErrorCode::Conflict
        };
        let refusal = match decision {
            Decision::Begin => return Admission::Begin,
            Decision::Continue => return Admission::Continue,
            Decision::Replay => {
                return Admission::Reply(self.response.as_ref().expect("exact receipt").clone())
            }
            Decision::AbortedReplay => {
                return Admission::Reply(Response {
                    identity: request.identity,
                    result: Ok(Value::Done),
                })
            }
            Decision::Reject(reason) => reason,
        };
        let (code, message) = match refusal {
            Refusal::Lease => (rejected, "participant stream lease is absent or retired"),
            Refusal::Invalid => (rejected, "invalid or stale participant request"),
            Refusal::Unknown => (ErrorCode::Unknown, "participant outcome is unresolved"),
            Refusal::Stream => (rejected, "stream does not own this lane"),
            Refusal::Sequence => (rejected, "stale or mismatched duplicate"),
            Refusal::TerminalAborted => (rejected, "attempt is terminal"),
            Refusal::TerminalCommitted => (ErrorCode::Unknown, "attempt is terminal"),
            Refusal::NeedsValidation => {
                (ErrorCode::Unknown, "install requires validated participant")
            }
            Refusal::Sealed => (rejected, "participant is sealed"),
            Refusal::PriorActive => (rejected, "prior attempt has not released this lane"),
            Refusal::MissingParticipant => {
                (ErrorCode::Unknown, "install has no retained participant")
            }
        };
        Admission::Reply(Response::error(request.identity, code, message))
    }

    /// Record only after physical effects and terminal cleanup. An INSTALL
    /// failure is never retryable, even if its underlying error was a conflict.
    pub fn record(&mut self, request: Request, mut response: Response) -> Response {
        debug_assert_eq!(request.identity, response.identity);
        self.phase = core::completed(
            operation(&request.action),
            response.result.is_ok(),
            matches!(&response.result, Err(e) if matches!(e.code, ErrorCode::Unknown | ErrorCode::CommittedFailure)),
        );
        if matches!(request.action, Action::Install { .. }) {
            if let Err(error) = &mut response.result {
                error.code = ErrorCode::Unknown;
            }
        }
        self.last = Some(request);
        self.response = Some(response.clone());
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::wire::{Access, Identity, Stream, TableKey};
    fn opened() -> Session {
        let mut session = Session::default();
        session.claim(100, 7).unwrap();
        session
    }
    fn request(sequence: u64, action: Action) -> Request {
        Request {
            stream: Stream { node: 0, worker: 0 },
            identity: Identity {
                incarnation: 7,
                attempt: 1,
                sequence,
                term: 0,
            },
            action,
        }
    }
    fn read(sequence: u64) -> Request {
        request(
            sequence,
            Action::Get {
                access: Access {
                    table: TableKey {
                        table: 1,
                        warehouse: 0,
                    },
                    route: None,
                },
                key: b"key".to_vec(),
            },
        )
    }
    fn record(session: &mut Session, request: Request) {
        let response = Response {
            identity: request.identity,
            result: Ok(Value::Done),
        };
        session.record(request, response);
    }
    #[test]
    fn numbered_claims_allow_inverted_attempts_only_on_a_fresh_lease() {
        let mut session = Session::default();
        let id = |attempt| {
            Some(TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 100,
                attempt,
                token: [3, 4],
            })
        };
        assert_eq!(session.claim_attempt(100, id(2), 7).unwrap(), 7);
        assert_eq!(session.claim_attempt(100, id(2), 8).unwrap(), 7);
        assert_eq!(session.claimed(7), id(2));
        assert_eq!(session.claimed(8), None);
        // A packet for a different attempt cannot borrow the same lease.
        assert!(matches!(session.admit(&read(1), 0), Admission::Reply(r) if r.result.is_err()));
        let mut two = read(1);
        two.identity.attempt = 2;
        assert!(matches!(session.admit(&two, 0), Admission::Begin));
        record(&mut session, two.clone());
        assert_eq!(
            session.claim_attempt(100, id(1), 8).unwrap_err().code,
            ErrorCode::Busy
        );
        session.seal_external();
        assert_eq!(
            session.claim_attempt(100, id(1), 8).unwrap_err().code,
            ErrorCode::Busy
        );
        session.finish_external(crate::protocol::journal::Outcome::Commit);
        assert_eq!(
            session.claim_attempt(100, id(1), 7).unwrap_err().code,
            ErrorCode::Capacity
        );
        assert_eq!(session.claim_attempt(100, id(1), 8).unwrap(), 8);
        assert!(matches!(session.admit(&two, 0), Admission::Reply(r) if r.result.is_err()));
        let mut one = read(1);
        one.identity.incarnation = 8;
        assert!(matches!(session.admit(&one, 0), Admission::Begin));
        // The same number in another run cannot continue the packets of the
        // first. It waits for their cleanup, then has a lease of its own.
        record(&mut session, one.clone());
        assert_eq!(
            session.claim_attempt(101, id(1), 9).unwrap_err().code,
            ErrorCode::Busy
        );
        let mut abort = request(2, Action::Abort);
        abort.identity.incarnation = 8;
        record(&mut session, abort);
        assert_eq!(session.claim_attempt(100, id(1), 9).unwrap(), 8);
        assert_eq!(session.claim_attempt(101, id(1), 9).unwrap(), 9);
        assert!(matches!(session.admit(&one, 0), Admission::Reply(r) if r.result.is_err()));
        one.identity.incarnation = 9;
        assert!(matches!(session.admit(&one, 0), Admission::Begin));
    }
    #[test]
    fn duplicates_require_identical_payload_and_stale_packets_cannot_adopt_a_new_attempt() {
        let mut session = opened();
        assert!(matches!(session.admit(&read(1), 0), Admission::Begin));
        record(&mut session, read(1));
        assert!(matches!(session.admit(&read(1), 0), Admission::Reply(r) if r.result.is_ok()));
        assert!(
            matches!(session.admit(&request(1, Action::Abort), 0), Admission::Reply(r) if r.result.is_err())
        );
        let mut next = read(2);
        next.identity.attempt += 1;
        assert!(matches!(session.admit(&next, 0), Admission::Reply(r) if r.result.is_err()));
        record(&mut session, request(2, Action::Abort));
        assert!(matches!(session.admit(&next, 0), Admission::Begin));
        record(&mut session, next);
        assert!(
            matches!(session.admit(&request(3, Action::Abort), 0), Admission::Reply(r) if r.result.is_err())
        );
    }
    #[test]
    fn install_requires_validation_and_unknown_fences_even_newer_terms() {
        let mut session = opened();
        record(&mut session, read(1));
        let install = request(
            3,
            Action::Install {
                timestamp: crate::clock::MakoTimestamp::new(2, 0, 1).unwrap(),
            },
        );
        assert!(
            matches!(session.admit(&install, 0), Admission::Reply(r) if matches!(&r.result, Err(e) if e.code == ErrorCode::Unknown))
        );
        record(&mut session, request(2, Action::Validate));
        assert!(matches!(session.admit(&install, 0), Admission::Continue));
        let response = Response::error(
            install.identity,
            ErrorCode::Transport,
            "reply lost after install",
        );
        let terminal = session.record(install.clone(), response);
        assert!(matches!(&terminal.result, Err(e) if e.code == ErrorCode::Unknown));
        assert!(matches!(session.admit(&install, 0), Admission::Reply(r) if r == terminal));
        let mut newer = read(4);
        newer.identity.term = 1;
        assert!(
            matches!(session.admit(&newer, 0), Admission::Reply(r) if matches!(&r.result, Err(e) if e.code == ErrorCode::Unknown))
        );
    }
    #[test]
    fn committed_receipt_survives_retries_and_abort_cannot_relabel_it() {
        let mut session = opened();
        record(&mut session, request(1, Action::Validate));
        let install = request(
            2,
            Action::Install {
                timestamp: crate::clock::MakoTimestamp::new(9, 0, 1).unwrap(),
            },
        );
        record(&mut session, install.clone());
        assert!(matches!(session.admit(&install, 0), Admission::Reply(r) if r.result.is_ok()));
        assert!(
            matches!(session.admit(&request(3, Action::Abort), 0), Admission::Reply(r) if matches!(&r.result, Err(e) if e.code == ErrorCode::Unknown))
        );
    }
    #[test]
    fn higher_term_cancels_uninstalled_attempt_and_abort_creates_cancellation_fence() {
        let mut session = opened();
        record(&mut session, read(1));
        let mut fresh = request(1, Action::Abort);
        fresh.identity.term = 1;
        assert!(matches!(session.admit(&fresh, 0), Admission::Begin));
        record(&mut session, fresh.clone());
        fresh.identity.sequence += 1;
        assert!(matches!(session.admit(&fresh, 1), Admission::Reply(r) if r.result.is_ok()));
        assert!(matches!(session.admit(&read(2), 1), Admission::Reply(r) if r.result.is_err()));
    }

    #[test]
    fn stream_handoff_requires_cleanup_and_stale_open_cannot_revive_old_packets() {
        let mut session = opened();
        assert_eq!(session.claim(100, 8).unwrap(), 7); // Lost OPEN reply.
        record(&mut session, read(1));
        assert_eq!(session.claim(200, 9).unwrap_err().code, ErrorCode::Busy);
        record(&mut session, request(2, Action::Abort));
        assert_eq!(session.claim(200, 9).unwrap(), 9);
        let mut current = read(1);
        current.identity.incarnation = 9;
        assert!(matches!(session.admit(&current, 0), Admission::Begin));
        assert!(matches!(session.admit(&read(3),0),Admission::Reply(r) if r.result.is_err()));
        // A delayed OPEN from the retired client gets a new lease, not its
        // old one. Its old writes and abort packets remain stale.
        assert_eq!(session.claim(100, 10).unwrap(), 10);
        assert!(matches!(session.admit(&read(3),0),Admission::Reply(r) if r.result.is_err()));
        assert!(matches!(session.admit(&current,0),Admission::Reply(r) if r.result.is_err()));
        let mut active = read(1);
        active.identity.incarnation = 10;
        record(&mut session, active);
        let mut install = request(
            2,
            Action::Install {
                timestamp: crate::clock::MakoTimestamp::new(2, 0, 1).unwrap(),
            },
        );
        install.identity.incarnation = 10;
        session.record(
            install.clone(),
            Response::error(install.identity, ErrorCode::Unknown, "uncertain"),
        );
        assert_eq!(session.claim(300, 11).unwrap_err().code, ErrorCode::Unknown);
        assert_eq!(session.claim(100, 11).unwrap(), 10);
        assert!(
            matches!(session.admit(&install,0),Admission::Reply(r) if matches!(&r.result,Err(e) if e.code == ErrorCode::Unknown))
        );
    }
}
