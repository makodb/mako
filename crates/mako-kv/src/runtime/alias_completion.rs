//! Ownership of an inherited handle after its original lane acknowledges completion.
use super::*;

enum State {
    Pending,
    Ready(Outcome),
    Failed(Error),
}
pub(super) struct AliasCompletion {
    id: TransactionId,
    state: Mutex<State>,
}
impl AliasCompletion {
    pub(super) fn new(id: TransactionId) -> Self {
        Self {
            id,
            state: Mutex::new(State::Pending),
        }
    }
    pub(super) fn outcome(&self) -> Result<Outcome> {
        match &*self.state.lock().expect("alias completion") {
            State::Pending => Err(Error::new(
                ErrorKind::Busy,
                "inherited alias completion is pending",
            )
            .with_transaction(self.id)),
            State::Ready(outcome) => Ok(*outcome),
            State::Failed(error) => Err(error.clone()),
        }
    }
    pub(super) fn invalidate(&self, error: Error) {
        let mut state = self.state.lock().expect("alias completion");
        if !matches!(*state, State::Failed(_)) {
            *state = State::Failed(error);
        }
    }
    // Only NativeSession::finish calls this, after the original coordinator
    // returned a known terminal and its affine owner joined. It never resolves
    // a transaction, refreshes data, or activates an abandoned/uncertain handle.
    pub(super) fn confirm(&self, outcome: Outcome) {
        let mut state = self.state.lock().expect("alias completion");
        match &*state {
            State::Pending => *state = State::Ready(outcome),
            State::Ready(prior) if *prior != outcome => {
                *state = State::Failed(
                    Error::new(ErrorKind::IOError, "inherited alias outcome changed")
                        .with_transaction(self.id),
                );
            }
            _ => (),
        }
    }
}
