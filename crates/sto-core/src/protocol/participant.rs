//! The same request lane runs over the native worker and the small test engine.
use crate::protocol::{
    admission::{Admission, Phase, Session},
    contracts::ParticipantEngine,
    wire::*,
};

pub struct Lane<E: ParticipantEngine> {
    session: Session,
    engine: E,
}
impl<E: ParticipantEngine> Lane<E> {
    pub fn new(engine: E) -> Self {
        Self {
            session: Session::default(),
            engine,
        }
    }
    pub fn claim(&mut self, nonce: u64, lease: u64) -> Result<u64> {
        self.session.claim(nonce, lease)
    }
    pub fn claim_attempt(
        &mut self,
        id: crate::protocol::journal::TransactionId,
        lease: u64,
    ) -> Result<u64> {
        self.session
            .claim_attempt(id.incarnation, id.attempt, lease)
    }
    /// Execution packets carry the receiver's lease. Recover the original
    /// coordinator incarnation only for packets on the bound lease.
    pub fn claimed_id(&self, request: &Request) -> Option<crate::protocol::journal::TransactionId> {
        Some(crate::protocol::journal::TransactionId {
            coordinator: request.stream.node,
            worker: request.stream.worker,
            incarnation: self.session.nonce(request.identity.incarnation)?,
            attempt: request.identity.attempt,
        })
    }
    pub fn phase(&self) -> Phase {
        self.session.phase()
    }
    pub fn engine(&self) -> &E {
        &self.engine
    }
    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }
    pub fn owns_transaction(&self, request: &TransactionRequest) -> bool {
        self.session.owns_transaction(request)
    }
    /// Used after the 2PC journal/engine has supplied the corresponding state.
    pub fn seal_external(&mut self) {
        self.session.seal_external();
    }
    pub fn finish_external(&mut self, outcome: crate::protocol::journal::Outcome) {
        self.session.finish_external(outcome);
    }
    pub fn process(&mut self, request: Request) -> Response {
        let admission = self.session.admit(&request, self.engine.minimum_term());
        if let Admission::Reply(response) = admission {
            return response;
        }
        if !self.engine.accepts(&request.action) {
            return Response::error(
                request.identity,
                ErrorCode::Busy,
                "transaction execution is frozen",
            );
        }
        let result = self
            .engine
            .execute(&request, matches!(admission, Admission::Begin));
        let response = Response {
            identity: request.identity,
            result,
        };
        let response = self.session.record(request, response);
        if crate::protocol::verified::admission::release_protection(self.session.phase()) {
            self.engine.release_terminal();
        } else if self.session.phase() == Phase::Unknown {
            self.engine.retain_uncertain();
        }
        response
    }
}
