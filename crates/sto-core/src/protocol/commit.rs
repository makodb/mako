//! Distributed OCC preparation and two-phase commit over named adapter effects.
//! No backend supplies an assumed whole-transaction commit operation.
use crate::protocol::verified::{driver, two_phase::Decision};
use crate::protocol::{
    journal::{Outcome, Transaction},
    wire::{Error, ErrorCode, Result},
};

/// Membership is fixed for the lifetime of this driver. Each index identifies
/// the same participant for locking, preparation and completion, including the
/// local coordinator. Implementations must not install during lock or prepare.
pub trait Effects {
    fn participants(&self) -> usize;
    /// Lock all of this member's frozen writes. No final read validation yet.
    fn lock(&mut self, member: usize) -> Result<()>;
    /// Select the common timestamp and save coordinator registration. Called
    /// only after every member's write locks are acknowledged.
    fn register(&mut self) -> Result<Transaction>;
    /// Validate the frozen observations/predicates and durably save the intent
    /// before returning Yes. Errors may follow a saved prepare record.
    fn prepare(&mut self, member: usize, transaction: &Transaction) -> Result<()>;
    /// Atomically establish or return the existing authoritative decision. An
    /// error leaves the decision unresolved and must not cause autonomous abort.
    fn decide(&mut self, transaction: &Transaction, proposed: Outcome) -> Result<Outcome>;
    /// Complete the saved decision, idempotently. Commit errors cannot rollback.
    fn complete(
        &mut self,
        member: usize,
        transaction: &Transaction,
        outcome: Outcome,
    ) -> Result<()>;
    /// Used only before any participant has been sent Prepare. Visit every
    /// member even if one cleanup fails. A failure leaves the attempt fenced.
    fn abort_unprepared(&mut self, member: usize) -> Result<()>;
}

/// A read uses the same lock barrier and logical time, but has neither
/// rows to publish nor a client result to recover.
pub trait ReadEffects: Effects {
    fn descriptor(&self) -> Result<Transaction>;
    fn validate_read(&mut self, member: usize, transaction: &Transaction) -> Result<()>;
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub transaction: Transaction,
    pub outcome: Outcome,
    pub acknowledged: bool,
    pub failure: Option<Error>,
    pub delivery_failure: Option<Error>,
}

fn unknown(error: Error) -> Error {
    Error::new(
        ErrorCode::Unknown,
        format!("2PC decision or completion unresolved: {error}"),
    )
}

/// Representation adapter for the verified driver. The descriptor stays owned
/// here and is passed unchanged to each later effect. Error conversion never
/// chooses the next protocol action; verified::driver owns that ordering.
struct Adapter<'a, E> {
    effects: &'a mut E,
    count: usize,
    transaction: Option<Transaction>,
    early_failure: Option<Error>,
    cleanup_failure: Option<Error>,
    decision_failure: Option<Error>,
    failure: Option<Error>,
    delivery_failure: Option<Error>,
}

fn terminal(decision: Decision) -> Outcome {
    match decision {
        Decision::Commit => Outcome::Commit,
        Decision::Abort => Outcome::Abort,
        Decision::Pending => unreachable!("verified driver requires a terminal decision"),
    }
}

impl<E: Effects> driver::Effects for Adapter<'_, E> {
    fn start(&mut self, count: usize) {
        debug_assert_eq!(self.count, count);
    }

    fn lock(&mut self, member: usize) -> bool {
        match self.effects.lock(member) {
            Ok(()) => true,
            Err(error) => {
                self.early_failure = Some(error);
                false
            }
        }
    }

    fn register(&mut self) -> bool {
        let registered = self.effects.register().and_then(|transaction| {
            transaction.validate()?;
            if transaction.members.len() != self.count {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "registered membership differs from lock barrier",
                ));
            }
            Ok(transaction)
        });
        match registered {
            Ok(transaction) => {
                self.transaction = Some(transaction);
                true
            }
            Err(error) => {
                self.early_failure = Some(error);
                false
            }
        }
    }

    fn prepare(&mut self, member: usize) -> bool {
        match self.effects.prepare(
            member,
            self.transaction.as_ref().expect("verified registration"),
        ) {
            Ok(()) => true,
            Err(error) => {
                self.failure = Some(error);
                false
            }
        }
    }

    fn decide(&mut self, proposed: Decision) -> Decision {
        match self.effects.decide(
            self.transaction.as_ref().expect("verified registration"),
            terminal(proposed),
        ) {
            Ok(outcome) => outcome.decision(),
            Err(error) => {
                self.decision_failure = Some(error);
                Decision::Pending
            }
        }
    }

    fn complete(&mut self, member: usize, decision: Decision) -> bool {
        match self.effects.complete(
            member,
            self.transaction.as_ref().expect("verified registration"),
            terminal(decision),
        ) {
            Ok(()) => true,
            Err(error) => {
                self.delivery_failure.get_or_insert_with(|| {
                    Error::new(
                        error.code,
                        format!("participant {member} completion: {error}"),
                    )
                });
                self.failure.get_or_insert(error);
                false
            }
        }
    }

    fn abort_unprepared(&mut self, member: usize) {
        if let Err(error) = self.effects.abort_unprepared(member) {
            self.cleanup_failure.get_or_insert(error);
        }
    }
}

impl<E: ReadEffects> driver::ReadEffects for Adapter<'_, E> {
    fn read_time(&mut self) -> bool {
        match self.effects.descriptor() {
            Ok(transaction) if transaction.members.len() == self.count => {
                self.transaction = Some(transaction);
                true
            }
            result => {
                self.early_failure = Some(result.err().unwrap_or_else(|| {
                    Error::new(
                        ErrorCode::Invalid,
                        "read membership differs from lock barrier",
                    )
                }));
                false
            }
        }
    }

    fn validate_read(&mut self, member: usize) -> bool {
        match self.effects.validate_read(
            member,
            self.transaction.as_ref().expect("verified read time"),
        ) {
            Ok(()) => true,
            Err(error) => {
                self.early_failure = Some(error);
                false
            }
        }
    }
}

impl<'a, E: Effects> Adapter<'a, E> {
    fn new(effects: &'a mut E) -> Self {
        Self {
            count: effects.participants(),
            effects,
            transaction: None,
            early_failure: None,
            cleanup_failure: None,
            decision_failure: None,
            failure: None,
            delivery_failure: None,
        }
    }
}

/// A failed cleanup still fences the stream. No read has an unknown decision.
#[derive(Debug)]
pub enum ReadFailure {
    Validation(Error),
    Cleanup(Error),
}

pub fn read_only<E: ReadEffects>(effects: &mut E) -> std::result::Result<(), ReadFailure> {
    let mut adapter = Adapter::new(effects);
    let count = adapter.count;
    let ok = driver::read_only(&mut adapter, count);
    if let Some(error) = adapter.cleanup_failure {
        return Err(ReadFailure::Cleanup(error));
    }
    if !ok {
        return Err(ReadFailure::Validation(
            adapter.early_failure.unwrap_or_else(|| {
                Error::new(ErrorCode::Invalid, "invalid read participant count")
            }),
        ));
    }
    Ok(())
}

/// Completion reports an irrevocable outcome separately from delivery failure.
/// The caller must not retry the transaction body after Commit or Unknown.
pub fn coordinate<E: Effects>(effects: &mut E) -> Result<Completion> {
    let mut adapter = Adapter::new(effects);
    let count = adapter.count;
    match driver::coordinate(&mut adapter, count) {
        driver::RunResult::InvalidCount => Err(Error::new(
            ErrorCode::Invalid,
            "invalid 2PC participant count",
        )),
        driver::RunResult::UnpreparedFailure => Err(adapter
            .cleanup_failure
            .map(unknown)
            .or(adapter.early_failure)
            .expect("verified failed lock or registration")),
        driver::RunResult::DecisionUnknown => Err(unknown(
            adapter.decision_failure.expect("unknown decision reply"),
        )),
        driver::RunResult::DecisionConflict => Err(unknown(Error::new(
            ErrorCode::Invalid,
            "decision conflicts with retained votes",
        ))),
        driver::RunResult::Completed {
            decision,
            acknowledged,
        } => Ok(Completion {
            transaction: adapter.transaction.expect("verified registration"),
            outcome: terminal(decision),
            acknowledged,
            failure: adapter.failure,
            delivery_failure: adapter.delivery_failure,
        }),
    }
}
