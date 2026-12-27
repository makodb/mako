use super::*;
use logical::{JournalContext, JournalMode, JournalTransaction};
use mako_kv::ConnectionLease;

pub(super) struct Membership {
    pub lease: Arc<dyn ConnectionLease>,
    pub source: TransactionId,
}
pub(super) struct JournalState {
    pub cached: JournalPolicy,
    pub effective: Option<JournalPolicy>,
    pub membership: Option<Membership>,
    pub schema_probe: bool,
    pub schema_seen: bool,
}
impl Default for JournalState {
    fn default() -> Self {
        Self {
            cached: JournalPolicy::Wal,
            effective: None,
            membership: None,
            schema_probe: false,
            schema_seen: false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Write,
    Immediate,
    Exclusive,
}
impl Access {
    pub fn mode(self, policy: JournalPolicy) -> Option<WriteMode> {
        match self {
            Self::Read => None,
            Self::Write if policy == JournalPolicy::Wal => Some(WriteMode::Shared),
            _ => Some(WriteMode::Reserved),
        }
    }
    pub fn excludes(self, policy: JournalPolicy) -> bool {
        self == Self::Exclusive && policy == JournalPolicy::Rollback
    }
}
impl CatalogState {
    pub(super) fn journal_name(&self) -> &'static str {
        match self.journal.cached {
            JournalPolicy::Wal => "wal",
            JournalPolicy::Rollback => self.rollback_mode.name(),
        }
    }
    pub(super) fn refresh_policy(&mut self, policy: JournalPolicy) {
        if self.journal.cached == JournalPolicy::Wal && policy == JournalPolicy::Rollback {
            self.rollback_mode = RollbackMode::Delete;
        }
        self.journal.cached = policy;
    }
}

impl Session {
    pub(super) fn cancel_candidate(
        &self,
        state: &mut State,
        writer: Writer,
        mut operation: mako_sql_storage::Error<Failure>,
    ) -> LimboError {
        use mako_sql_storage::Error as E;
        let id = writer.session.id();
        if let E::Backend(Failure::Kv(error)) = &mut operation {
            *error = error.clone().with_transaction(id);
        }
        if let Err(cleanup) = writer.session.rollback() {
            operation = E::Cleanup {
                operation: Box::new(operation),
                cleanup: Box::new(E::Backend(Failure::Kv(cleanup.with_transaction(id)))),
            };
        }
        state.storage_error(&operation);
        sql_error(operation)
    }

    pub(super) fn change_journal(
        &self,
        requested: Option<&str>,
        context: &mut JournalContext,
    ) -> Result<JournalMode> {
        let mut state = self.lock_state()?;
        self.change_journal_locked(&mut state, requested, context)
    }

    fn change_journal_locked(
        &self,
        state: &mut State,
        requested: Option<&str>,
        context: &mut JournalContext,
    ) -> Result<JournalMode> {
        use mako_sql_storage::Error as E;
        state.healthy()?;
        let current = state.catalog(self.catalog_id).journal_name();
        let unchanged = |mode| JournalMode {
            mode,
            transaction: JournalTransaction::Unchanged,
        };
        // SQLite accepts case-insensitive prefixes in this order. The empty
        // string selects DELETE; unknown names query the current mode. This
        // normalization stays in the logical backend, outside native MVCC.
        let requested = requested.and_then(|request| {
            ["delete", "persist", "off", "truncate", "memory", "wal"]
                .into_iter()
                .find(|mode| {
                    mode.get(..request.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(request))
                })
        });
        // SQLite ignores recognized requests after a real modification, even
        // if that modification was later undone by a savepoint.
        let alias = state.catalog(self.catalog_id).alias.clone();
        if requested.is_some()
            && matches!(&state.source, Source::Active(writer) if writer.is_modified(alias.as_ref()))
        {
            return Ok(unchanged(current));
        }
        let rollback = requested.and_then(RollbackMode::parse);
        if state.catalog(self.catalog_id).journal.cached == JournalPolicy::Rollback {
            if let Some(mode) = rollback {
                state.catalog(self.catalog_id).rollback_mode = mode;
                return Ok(unchanged(mode.name()));
            }
        }
        let Some(requested) = requested else {
            return Ok(unchanged(current));
        };
        if requested.eq_ignore_ascii_case(current) {
            return Ok(unchanged(current));
        }
        let target = if requested.eq_ignore_ascii_case("wal") {
            JournalPolicy::Wal
        } else if rollback.is_some() {
            JournalPolicy::Rollback
        } else {
            return Ok(unchanged(current));
        };
        if !context.can_change_class {
            return Err(LimboError::InvalidArgument(
                if target == JournalPolicy::Wal {
                    "cannot change into wal mode from within a transaction"
                } else {
                    "cannot change out of wal mode from within a transaction"
                }
                .into(),
            ));
        }
        let mut writer = if context.continuing {
            // Extend the existing attempt before changing any more headers.
            // Do not refresh the cached mode or acquire a new WAL membership
            // on this alias until the transition has actually succeeded.
            if !matches!(state.source, Source::Active(_)) || alias.is_some() {
                return Err(LimboError::InternalError(
                    "journal transition requires a new alias on the original attempt".into(),
                ));
            }
            if !self.try_capture_added_catalog(state)? {
                return Err(self.capture_busy(state, target, context));
            }
            self.select_catalog(state)?;
            let Source::Active(writer) = std::mem::take(&mut state.source) else {
                unreachable!("selected journal alias retains its writer");
            };
            writer
        } else {
            if !matches!(state.source, Source::Empty) {
                return Err(LimboError::InternalError(
                    "journal transition retained an unaccounted transaction".into(),
                ));
            }
            self.database.begin_alias_storage().map_err(|error| {
                state.error(&error);
                if error.kind() == ErrorKind::Busy && error.transaction_id().is_some() {
                    self.capture_busy(state, target, context)
                } else {
                    kv_error(error)
                }
            })?
        };
        if let Some(member) = &state.catalog(self.catalog_id).journal.membership {
            if let Err(error) = writer.bind_connection(member.lease.clone()) {
                return Err(self.cancel_candidate(state, writer, E::Backend(Failure::Kv(error))));
            }
        }
        let actual = match self.database.catalog.journal_policy(&mut writer) {
            Ok(policy) => policy,
            Err(error) => return Err(self.cancel_candidate(state, writer, error)),
        };
        if actual == target {
            // A rolled-back transition can leave the cache different from the
            // header. Correcting it owns a read transaction until normal Halt.
            self.adopt_candidate(state, writer, Access::Read, true, false)?;
            if let Some(mode) = rollback {
                state.catalog(self.catalog_id).rollback_mode = mode;
            }
            state.begun = true;
            return Ok(JournalMode {
                mode: state.catalog(self.catalog_id).journal_name(),
                // Correcting this catalog's cache cannot downgrade a
                // writer already staged on an earlier catalog.
                transaction: if state.catalogs.values().any(|catalog| catalog.sql_write) {
                    JournalTransaction::Write
                } else {
                    JournalTransaction::Read
                },
            });
        }
        if self.readonly {
            return Err(self.cancel_candidate(
                state,
                writer,
                E::Backend(Failure::Sql(LimboError::ReadOnly)),
            ));
        }
        if let Err(error) = state.advance() {
            return Err(self.cancel_candidate(state, writer, E::Backend(Failure::Sql(error))));
        }
        if let Err(error) = writer.admit_write(WriteMode::Reserved) {
            return Err(self.cancel_candidate(state, writer, E::Backend(Failure::Kv(error))));
        }
        self.finish_transition(state, writer, target, rollback, context)
    }

    fn capture_busy(
        &self,
        state: &State,
        target: JournalPolicy,
        context: &mut JournalContext,
    ) -> LimboError {
        if target == JournalPolicy::Wal {
            let prior = match &state.source {
                Source::Active(writer) => Some(writer.session.id()),
                Source::Empty => None,
                Source::Retained(_) => unreachable!("journal requires an idle connection"),
            };
            context.pending = Some(Box::new(PendingCapture {
                owner: self.clone(),
                generation: state.generation,
                prior,
            }));
        }
        LimboError::Busy
    }

    fn finish_transition(
        &self,
        state: &mut State,
        mut writer: Writer,
        target: JournalPolicy,
        rollback: Option<RollbackMode>,
        context: &mut JournalContext,
    ) -> Result<JournalMode> {
        use mako_sql_storage::Error as E;
        match writer.exclude_readers() {
            Ok(ReaderExclusion::Granted) => (),
            Ok(ReaderExclusion::Pending) if target == JournalPolicy::Wal => {
                // Keep the same pending gate across callback execution and
                // backoff. New readers must not starve the journal writer.
                context.pending = Some(Box::new(PendingTransition {
                    owner: self.clone(),
                    generation: state.generation,
                    writer,
                }));
                return Err(LimboError::Busy);
            }
            refusal => {
                let error = refusal.err().unwrap_or_else(|| {
                    Error::new(ErrorKind::TryAgain, "SQL reader exclusion unavailable")
                });
                return Err(self.cancel_candidate(state, writer, E::Backend(Failure::Kv(error))));
            }
        }
        let mut format = state.catalog(self.catalog_id).format;
        let result = (|| -> mako_sql_storage::Result<(), Failure> {
            let kv = |e| E::Backend(Failure::Kv(e));
            if target == JournalPolicy::Rollback
                && writer.exclude_connections().map_err(kv)? != ReaderExclusion::Granted
            {
                return Err(kv(Error::new(
                    ErrorKind::TryAgain,
                    "SQL WAL connections still active",
                )));
            }
            self.materialize_format(&mut writer, &mut format)?;
            self.database
                .catalog
                .set_journal_policy(&mut writer, target)
        })();
        if let Err(error) = result {
            return Err(self.cancel_candidate(state, writer, error));
        }
        // The bound writer owns the source membership through terminal
        // completion. A successful transition disengages the connection, even
        // if a later interrupt or explicit rollback undoes the header.
        state.catalog(self.catalog_id).journal.membership.take();
        state.catalog(self.catalog_id).journal.cached = target;
        state.catalog(self.catalog_id).journal.effective = Some(JournalPolicy::Rollback);
        if let Some(mode) = rollback {
            state.catalog(self.catalog_id).rollback_mode = mode;
        }
        state.catalog(self.catalog_id).alias = Some(writer.alias().clone());
        state.source = Source::Active(writer);
        state.catalog(self.catalog_id).format = format;
        state.begun = true;
        state.catalog(self.catalog_id).sql_write = true;
        state.catalog(self.catalog_id).exclusion_requested = true;
        Ok(JournalMode {
            mode: state.catalog(self.catalog_id).journal_name(),
            transaction: JournalTransaction::Write,
        })
    }
}

// An initial blocked read has already been rolled back. During a
// multi-catalog change the VM still owns the earlier headers, so retry
// only this catalog and only against that same transaction.
struct PendingCapture {
    owner: Session,
    generation: u64,
    prior: Option<TransactionId>,
}

impl logical::JournalWait for PendingCapture {
    fn resume(self: Box<Self>, context: &mut JournalContext) -> Result<JournalMode> {
        let mut state = self.owner.lock_state()?;
        let same_owner = match (&state.source, self.prior) {
            (Source::Empty, None) => true,
            (Source::Active(writer), Some(id)) => writer.session.id() == id,
            _ => false,
        };
        if !context.can_change_class
            || context.continuing != self.prior.is_some()
            || state.generation != self.generation
            || !same_owner
        {
            return Err(LimboError::Busy);
        }
        self.owner
            .change_journal_locked(&mut state, Some("wal"), context)
    }

    fn cancel(self: Box<Self>) -> Result<()> {
        // No private candidate. Normal VM abort rolls back earlier headers.
        Ok(())
    }
}

struct PendingTransition {
    owner: Session,
    generation: u64,
    writer: Writer,
}

impl logical::JournalWait for PendingTransition {
    fn resume(self: Box<Self>, context: &mut JournalContext) -> Result<JournalMode> {
        let Self {
            owner,
            generation,
            writer,
        } = *self;
        let mut state = owner.state.lock().expect("SQL session");
        let check = state.healthy().and_then(|()| {
            if context.can_change_class
                && state.catalogs.contains_key(&owner.catalog_id)
                && state.generation == generation
                && matches!(state.source, Source::Empty)
            {
                Ok(())
            } else {
                Err(LimboError::Busy)
            }
        });
        if let Err(error) = check {
            return Err(owner.cancel_candidate(
                &mut state,
                writer,
                mako_sql_storage::Error::Backend(Failure::Sql(error)),
            ));
        }
        owner.finish_transition(&mut state, writer, JournalPolicy::Wal, None, context)
    }

    fn cancel(self: Box<Self>) -> Result<()> {
        let mut state = self.owner.state.lock().expect("SQL session");
        self.writer.session.rollback().map_err(|error| {
            state.error(&error);
            kv_error(error)
        })
    }
}
