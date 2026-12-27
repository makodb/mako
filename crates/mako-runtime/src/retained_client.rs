//! Client ownership of one certified base view after its transaction completes.
use crate::{
    migration::{Kind, Schema},
    storage::Protection,
    wire::*,
};
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use sto_core::protocol::{journal::Outcome, remote::RemoteReadViews};

enum Phase {
    Pending,
    Ready(Outcome),
    Failed(Error),
}
struct State {
    phase: Phase,
    resources: Option<(RemoteReadViews, Protection)>,
    last_renewal: Instant,
}

/// Clones must share this object through Arc. Pending exports are unreadable;
/// only their source transaction can confirm completion. The original physical
/// base excludes that transaction's effects, which the SQL session overlays.
pub struct RetainedReadView {
    state: Mutex<State>,
    owner: u32,
    migration: bool,
    timeout: Duration,
    scope: Option<sto_core::protocol::scope_set::ScopeSet>,
}
impl RetainedReadView {
    pub(crate) fn new(
        remotes: RemoteReadViews,
        protection: Protection,
        owner: u32,
        migration: bool,
        timeout: Duration,
        scope: Option<sto_core::protocol::scope_set::ScopeSet>,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                phase: Phase::Pending,
                resources: Some((remotes, protection)),
                last_renewal: Instant::now(),
            }),
            owner,
            migration,
            timeout: timeout.min(Duration::from_secs(10)),
            scope,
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
    /// Failure is permanent, including when a later recovery learns the outcome.
    /// This also lets an outer owned-command layer invalidate a lost reply.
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
                    "read-view source completion was not confirmed",
                ),
            );
        }
    }
    /// Called only after all transaction completion acknowledgements. Checking
    /// every lease cannot change the already known transaction outcome.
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
                        "retained view changed its terminal outcome",
                    ),
                ))
            }
            Phase::Pending => (),
        }
        let (remotes, protection) = state.resources.as_ref().expect("live read view");
        let result = protection
            .check()
            .and_then(|()| remotes.all(ReadViewAction::Check, Instant::now() + self.timeout))
            .and_then(|()| remotes.all(ReadViewAction::Renew, Instant::now() + self.timeout))
            .and_then(|()| protection.check());
        match result {
            Ok(()) => {
                state.phase = Phase::Ready(outcome);
                state.last_renewal = Instant::now();
                Ok(())
            }
            Err(error) => Err(Self::fail(&mut state, error)),
        }
    }
    fn read<T>(
        &self,
        operation: impl FnOnce(&RemoteReadViews, &Protection) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.state.lock();
        match &state.phase {
            Phase::Pending => {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "read-view completion is pending",
                ))
            }
            Phase::Failed(error) => return Err(error.clone()),
            Phase::Ready(_) => (),
        }
        let renew = state.last_renewal.elapsed() >= Duration::from_secs(5);
        let (remotes, protection) = state.resources.as_ref().expect("live read view");
        let result = protection
            .check()
            .and_then(|()| {
                if renew {
                    remotes.all(ReadViewAction::Renew, Instant::now() + self.timeout)?;
                }
                operation(remotes, protection)
            })
            .and_then(|value| protection.check().map(|()| value));
        if renew && result.is_ok() {
            state.last_renewal = Instant::now();
        }
        result.map_err(|error| {
            if error.code == ErrorCode::Capacity {
                error
            } else {
                Self::fail(&mut state, error)
            }
        })
    }
    pub(crate) fn contains_scope(&self, scope: &sto_core::protocol::write_reservations::Scope) -> bool {
        self.scope.as_ref().is_some_and(|scopes| scopes.contains_scope(scope))
    }
    pub(crate) fn exclusion_sources(
        &self,
        scope: &sto_core::protocol::scope_set::ScopeSet,
        owners: &[u32],
    ) -> Result<std::collections::BTreeMap<u32, sto_core::protocol::read_lease::Id>> {
        if self.scope.as_ref() != Some(scope) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "completed source SQL scope changed",
            ));
        }
        let sources = self.read(|remotes, _| {
            remotes.all(ReadViewAction::Check, Instant::now() + self.timeout)?;
            Ok(remotes.source_leases())
        })?;
        if sources.keys().copied().collect::<Vec<_>>() != owners {
            // A refused candidate must not invalidate an otherwise usable source.
            return Err(Error::new(
                ErrorCode::Invalid,
                "completed source participants changed",
            ));
        }
        Ok(sources)
    }
    /// Report whether a newly captured transaction could match this completed
    /// base plus its own effects. Callers must still validate the successor.
    pub fn successor_state(&self) -> Result<sto_core::protocol::remote::SuccessorState> {
        self.read(|remotes, _| remotes.successor_state(Instant::now() + self.timeout))
    }
    pub fn catalog_publication(&self) -> Result<Option<Vec<sto_core::protocol::remote::CatalogPublication>>> {
        if self.outcome()? != Outcome::Commit { return Ok(None); }
        self.read(|remotes, _| remotes.catalog_publication(Instant::now() + self.timeout))
    }
    pub fn check(&self) -> Result<()> {
        self.read(|remotes, _| remotes.all(ReadViewAction::Check, Instant::now() + self.timeout))
    }
    pub fn outcome(&self) -> Result<Outcome> {
        self.check()?;
        match &self.state.lock().phase {
            Phase::Ready(outcome) => Ok(*outcome),
            Phase::Failed(error) => Err(error.clone()),
            Phase::Pending => unreachable!("a checked view cannot become pending again"),
        }
    }
    /// Maintenance never blocks behind a foreground RPC. Busy views are retried
    /// on the next round; each server still enforces its absolute lease deadline.
    pub fn maintain(&self, deadline: Instant) -> Result<()> {
        let Some(mut state) = self.state.try_lock() else {
            return Ok(());
        };
        match &state.phase {
            Phase::Pending => return Ok(()), // original participant heartbeats
            Phase::Failed(error) => return Err(error.clone()),
            Phase::Ready(_) => (),
        }
        let (remotes, protection) = state.resources.as_ref().expect("live read view");
        let result = protection
            .check()
            .and_then(|()| remotes.renew_with_budget(deadline))
            .and_then(|renewed| protection.check().map(|()| renewed));
        if matches!(result, Ok(true)) {
            state.last_renewal = Instant::now();
        }
        result.map(|_| ()).map_err(|error| Self::fail(&mut state, error))
    }
    fn target(
        &self,
        protection: &Protection,
        schema: &Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Target> {
        let mut target = schema.target(table, key, self.owner, false)?;
        let spec = schema.spec(table.table)?;
        if self.migration && spec.kind == Kind::Governed {
            let warehouse = table.warehouse.to_be_bytes();
            let coordinate = if spec.warehouse {
                warehouse.as_slice()
            } else {
                key
            };
            let route = protection.captured_route(table.table, coordinate)?;
            target.owner = route.owner;
            target.access.route = Some(route);
        }
        Ok(target)
    }
    pub fn get_routed(
        &self,
        schema: &Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        if self.scope.as_ref().is_some_and(|scopes| table.warehouse != 0 || !scopes.contains_key(table.table, key)) {
            return Err(Error::new(ErrorCode::Invalid, "retained read exceeds captured SQL scopes"));
        }
        if key.len() > MAX_KEY {
            return Err(Error::new(
                ErrorCode::Invalid,
                "read key exceeds native limit",
            ));
        }
        self.read(|remotes, protection| {
            let target = self.target(protection, schema, table, key)?;
            match remotes.call(
                target.owner,
                ReadViewAction::Get {
                    access: target.access,
                    key: key.to_vec(),
                },
                self.timeout,
            )? {
                ReadViewValue::Point { value, .. }
                    if value.as_ref().is_none_or(|v| v.len() <= MAX_VALUE) =>
                {
                    Ok(value)
                }
                _ => Err(Error::new(
                    ErrorCode::Transport,
                    "invalid retained point result",
                )),
            }
        })
    }
    pub fn scan_routed(
        &self,
        schema: &Schema,
        table: TableKey,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        if self.scope.as_ref().is_some_and(|scopes| table.warehouse != 0 || !scopes.contains_range(table.table, &lower, &upper)) {
            return Err(Error::new(ErrorCode::Invalid, "retained scan exceeds captured SQL scopes"));
        }
        let validation = ReadViewAction::Scan {
            access: Access { table, route: None },
            lower: lower.clone(),
            upper: upper.clone(),
            reverse,
            limit,
        };
        if !validation.valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid retained scan"));
        }
        self.read(|remotes, protection| {
            let (lo, hi) = crate::scan::bounds(lower.clone(), upper.clone());
            if hi.as_ref().is_some_and(|hi| lo >= *hi) {
                return Ok(Vec::new());
            }
            let spec = schema.spec(table.table)?;
            let segments = if self.migration && spec.kind == Kind::Governed && !spec.warehouse {
                protection
                    .segments(table.table, &lo, hi.as_deref(), reverse)?
                    .into_iter()
                    .map(|segment| {
                        let start = if segment.lower == lo {
                            lower.clone()
                        } else {
                            Bound::Included(segment.lower)
                        };
                        let end = if segment.upper == hi {
                            upper.clone()
                        } else {
                            segment.upper.map_or(Bound::Unbounded, Bound::Excluded)
                        };
                        (
                            segment.route.owner,
                            Access {
                                table,
                                route: Some(segment.route),
                            },
                            start,
                            end,
                        )
                    })
                    .collect::<Vec<_>>()
            } else {
                let target = self.target(protection, schema, table, &lo)?;
                vec![(target.owner, target.access, lower, upper)]
            };
            let mut output: Vec<Row> = Vec::new();
            let mut bytes = 0usize;
            let mut renewed = Instant::now();
            for (owner, access, lower, upper) in segments {
                if renewed.elapsed() >= Duration::from_secs(5) {
                    remotes.all(ReadViewAction::Renew, Instant::now() + self.timeout)?;
                    renewed = Instant::now();
                }
                let remaining = limit - output.len();
                let ReadViewValue::Rows(rows) = remotes.call(
                    owner,
                    ReadViewAction::Scan {
                        access,
                        lower: lower.clone(),
                        upper: upper.clone(),
                        reverse,
                        limit: remaining,
                    },
                    self.timeout,
                )?
                else {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing retained scan result",
                    ));
                };
                if rows.len() > remaining {
                    return Err(Error::new(ErrorCode::Transport, "oversized retained scan"));
                }
                for row in rows {
                    if row.key.len() > MAX_KEY
                        || row.value.len() > MAX_VALUE
                        || !contains(&row.key, &lower, &upper)
                        || output.last().is_some_and(|last| {
                            if reverse {
                                last.key <= row.key
                            } else {
                                last.key >= row.key
                            }
                        })
                    {
                        return Err(Error::new(
                            ErrorCode::Transport,
                            "invalid retained scan order or bounds",
                        ));
                    }
                    bytes = bytes
                        .saturating_add(row.key.len())
                        .saturating_add(row.value.len());
                    if bytes > sto_core::limits::MAX_TRANSACTION_BYTES {
                        return Err(Error::new(
                            ErrorCode::Capacity,
                            "retained scan exceeds collection budget",
                        ));
                    }
                    output.push(row);
                }
                if output.len() == limit {
                    break;
                }
            }
            Ok(output)
        })
    }
}
fn contains(key: &[u8], lower: &Bound, upper: &Bound) -> bool {
    (match lower {
        Bound::Unbounded => true,
        Bound::Included(v) => key >= v,
        Bound::Excluded(v) => key > v,
    }) && (match upper {
        Bound::Unbounded => true,
        Bound::Included(v) => key <= v,
        Bound::Excluded(v) => key < v,
    })
}
