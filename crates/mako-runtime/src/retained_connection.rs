//! Client ownership of SQL membership between transactions, without data pins.
use crate::{storage::ConnectionAuthority, wire::*};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use sto_core::protocol::scope_set::ScopeSet;
use sto_core::protocol::{journal::Outcome, remote::RemoteConnections};

enum Phase {
    Pending,
    Ready(Outcome),
    Failed(Error),
}
struct State {
    phase: Phase,
    resources: Option<(RemoteConnections, ConnectionAuthority)>,
}
pub struct RetainedConnection {
    scope: ScopeSet,
    state: Mutex<State>,
    timeout: Duration,
}
impl RetainedConnection {
    pub(crate) fn new(
        remotes: RemoteConnections,
        authority: ConnectionAuthority,
        timeout: Duration,
        scope: ScopeSet,
    ) -> Self {
        Self {
            scope,
            state: Mutex::new(State {
                phase: Phase::Pending,
                resources: Some((remotes, authority)),
            }),
            timeout: timeout.min(Duration::from_secs(10)),
        }
    }
    fn fail(state: &mut State, error: Error) -> Error {
        if let Phase::Failed(saved) = &state.phase {
            return saved.clone();
        }
        state.phase = Phase::Failed(error.clone());
        state.resources.take();
        error
    }
    pub fn invalidate(&self, error: Error) {
        Self::fail(&mut self.state.lock(), error);
    }
    pub(crate) fn abandon_pending(&self) {
        let mut state = self.state.lock();
        if matches!(state.phase, Phase::Pending) {
            Self::fail(
                &mut state,
                Error::new(
                    ErrorCode::Unknown,
                    "connection source completion was not confirmed",
                ),
            );
        }
    }
    pub(crate) fn activate(&self, outcome: Outcome) -> Result<()> {
        let mut state = self.state.lock();
        match &state.phase {
            Phase::Failed(error) => return Err(error.clone()),
            Phase::Ready(saved) if *saved == outcome => return Ok(()),
            Phase::Ready(_) => {
                return Err(Self::fail(
                    &mut state,
                    Error::new(
                        ErrorCode::Fatal,
                        "connection source changed its terminal outcome",
                    ),
                ))
            }
            Phase::Pending => (),
        }
        let (remotes, authority) = state.resources.as_ref().expect("live connection");
        let result = authority
            .check()
            .and_then(|()| remotes.all(ConnectionLeaseAction::Check, Instant::now() + self.timeout))
            .and_then(|()| remotes.all(ConnectionLeaseAction::Renew, Instant::now() + self.timeout))
            .and_then(|()| authority.check());
        match result {
            Ok(()) => {
                state.phase = Phase::Ready(outcome);
                Ok(())
            }
            Err(error) => Err(Self::fail(&mut state, error)),
        }
    }
    pub(crate) fn contains_scope(&self, scope: &sto_core::protocol::write_reservations::Scope) -> bool {
        self.scope.contains_scope(scope)
    }
    pub(crate) fn exclusion_sources(
        &self,
        scope: &ScopeSet,
        owners: &[u32],
    ) -> Result<BTreeMap<u32, ConnectionLeaseId>> {
        if self.scope != *scope {
            return Err(Error::new(
                ErrorCode::Invalid,
                "connection source scope changed",
            ));
        }
        let mut state = self.state.lock();
        Self::ready(&state)?;
        let sources = state
            .resources
            .as_ref()
            .expect("live connection")
            .0
            .source_leases(owners)?;
        Self::operate(
            &mut state,
            ConnectionLeaseAction::Check,
            Instant::now() + self.timeout,
        )?;
        Ok(sources)
    }
    pub fn check(&self) -> Result<()> {
        let mut state = self.state.lock();
        Self::ready(&state)?;
        Self::operate(
            &mut state,
            ConnectionLeaseAction::Check,
            Instant::now() + self.timeout,
        )
    }
    pub fn outcome(&self) -> Result<Outcome> {
        self.check()?;
        match &self.state.lock().phase {
            Phase::Ready(outcome) => Ok(*outcome),
            Phase::Failed(error) => Err(error.clone()),
            Phase::Pending => unreachable!("checked connection cannot become pending"),
        }
    }
    fn ready(state: &State) -> Result<()> {
        match &state.phase {
            Phase::Pending => Err(Error::new(
                ErrorCode::Busy,
                "connection completion is pending",
            )),
            Phase::Failed(error) => Err(error.clone()),
            Phase::Ready(_) => Ok(()),
        }
    }
    fn operate(state: &mut State, action: ConnectionLeaseAction, deadline: Instant) -> Result<()> {
        let (remotes, authority) = state.resources.as_ref().expect("live connection");
        authority
            .check()
            .and_then(|()| remotes.all(action, deadline))
            .and_then(|()| authority.check())
            .map_err(|error| Self::fail(state, error))
    }
    pub fn maintain(&self, deadline: Instant) -> Result<()> {
        let Some(mut state) = self.state.try_lock() else {
            return Ok(());
        };
        if matches!(state.phase, Phase::Pending) {
            return Ok(());
        } // original participant heartbeats
        Self::ready(&state)?;
        let (remotes, authority) = state.resources.as_ref().expect("live connection");
        authority.check()
            .and_then(|()| remotes.renew_with_budget(deadline))
            .and_then(|_| authority.check())
            .map_err(|error| Self::fail(&mut state, error))
    }
}
