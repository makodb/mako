//! Known terminal outcomes and the original base plus this attempt's effects.
use super::*;
use crate::{Outcome, ReadView};
use std::sync::Arc;
#[path = "retained_aliases.rs"]
mod aliases;

/// Completion consumes the writer even when it keeps a reader. A known abort
/// may return a reader alongside an operation error. Unknown completion has no
/// reader and retains the original transaction identity in its error.
pub struct RetainedCompletion {
    pub result: Result<()>,
    pub outcome: Option<Outcome>,
    pub reader: Option<RetainedSession>,
}

/// Read-only continuation with the same cursor identity and committed overlay.
/// A successor has a separate transaction identity and requires the native
/// provider to establish equivalence with this view and its committed effects.
pub struct RetainedSession {
    state: StagedSession,
    base: Arc<dyn ReadView>,
    alias_bases: BTreeMap<u64, Arc<dyn ReadView>>,
    base_scope: Option<SqlScopes>,
    alias_only: bool,
}
impl RetainedSession {
    /// Leave this reader intact while opening an equivalent new writer. Its base
    /// already contains the old committed effects, so the old overlay, marks and
    /// bounded cursor identities must not transfer to the new attempt.
    pub fn begin_successor(&mut self) -> Result<StagedSession> {
        self.begin_successor_mode(WriteMode::Shared)
    }
    pub fn begin_successor_mode(&mut self, mode: WriteMode) -> Result<StagedSession> {
        self.state.healthy()?;
        self.check_alias_successor()?;
        if let Some(scopes) = &self.state.scope {
            if scopes.as_slice().len() > 1 {
                return self.begin_successor_catalogs(SqlWriteModes::uniform(scopes, mode));
            }
        }
        let inner = self.base.begin_successor_mode(mode)?;
        let mut candidate =
            StagedSession::capture_scoped(inner, self.state.limits, self.state.scope.clone())?;
        if let Some(scopes) = &candidate.scope {
            candidate.catalog_modes = Some(SqlWriteModes::uniform(scopes, mode));
        } else {
            candidate.write_mode = Some(mode);
        }
        Ok(candidate)
    }
    pub fn begin_successor_catalogs(&mut self, modes: SqlWriteModes) -> Result<StagedSession> {
        self.state.healthy()?;
        self.check_alias_successor()?;
        let scopes = self.state.scope.as_ref().ok_or_else(|| {
            Error::unsupported("catalog successors require SQL scopes").with_transaction(self.id())
        })?;
        modes.check_scopes(scopes).map_err(|e| e.with_transaction(self.id()))?;
        let inner = self.base.begin_successor_catalogs(modes.clone())?;
        let mut candidate = StagedSession::capture_scoped(
            inner, self.state.limits, self.state.scope.clone(),
        )?;
        candidate.catalog_modes = Some(modes);
        Ok(candidate)
    }
    pub fn id(&self) -> TransactionId {
        self.state.id()
    }
    fn check_alias_successor(&self) -> Result<()> {
        if self.alias_bases.is_empty() { return Ok(()); }
        Err(Error::unsupported("alias successors require joint catalog admission")
            .with_transaction(self.id()))
    }
    pub fn generation(&self) -> u64 {
        self.state.generation()
    }
    pub fn check(&mut self) -> Result<()> {
        self.state.healthy()?;
        let result = std::iter::once(&self.base).chain(self.alias_bases.values())
            .try_for_each(|view| view.check())
            .map_err(|e| read_error(e).with_transaction(self.id()));
        if let Err(error) = &result {
            self.state.failed = Some(error.clone());
        }
        result
    }
    pub fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.legacy_access()?;
        self.check()?; // own committed values cannot bypass lost authority
        self.state.get(table, key)
    }
    pub fn get_alias(&mut self, alias: &crate::CatalogAlias, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.check()?;
        self.state.get_alias(alias, key)
    }
    pub fn scan_alias(
        &mut self, alias: &crate::CatalogAlias, lower: Bound, upper: Bound, reverse: bool, limit: usize,
    ) -> Result<Vec<Row>> {
        self.check()?;
        self.state.scan_alias(alias, lower, upper, reverse, limit)
    }
    pub fn alias_cursor(
        &mut self, alias: &crate::CatalogAlias, lower: Bound, upper: Bound, reverse: bool,
    ) -> Result<Cursor> {
        self.check()?;
        self.state.alias_cursor(alias, lower, upper, reverse)
    }
    pub fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.legacy_access()?;
        self.check()?;
        self.state.scan(table, lower, upper, reverse, limit)
    }
    pub fn cursor(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Cursor> {
        self.legacy_access()?;
        self.check()?;
        self.state.cursor(table, lower, upper, reverse)
    }
    pub fn page(&mut self, cursor: &mut Cursor, limits: PageLimits) -> Result<Page> {
        self.check()?;
        self.state.page(cursor, limits)
    }
    fn legacy_access(&self) -> Result<()> {
        if self.alias_only {
            return Err(Error::unsupported("alias-only retained reads require an exact alias handle").with_transaction(self.id()));
        }
        Ok(())
    }
}

struct BaseSession {
    id: TransactionId,
    view: Arc<dyn ReadView>,
    aliases: BTreeMap<u64, (crate::CatalogAlias, Arc<dyn ReadView>)>,
}
impl BaseSession {
    fn alias(&self, alias: &crate::CatalogAlias) -> Result<&Arc<dyn ReadView>> {
        self.aliases.get(&alias.serial())
            .filter(|(handle, _)| handle == alias)
            .map(|(_, view)| view)
            .ok_or_else(|| Error::invalid("alias is not owned by this completed reader")
                .with_transaction(self.id))
    }
}
impl Session for BaseSession {
    fn id(&self) -> TransactionId {
        self.id
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.view.get(table, key).map_err(read_error)
    }
    fn get_alias(&mut self, alias: &crate::CatalogAlias, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.alias(alias)?.get(alias.scope().table(), key).map_err(read_error)
    }
    fn scan_alias_page(
        &mut self, alias: &crate::CatalogAlias, lower: Bound, upper: Bound, reverse: bool,
    ) -> Result<Vec<Row>> {
        self.alias(alias)?.scan(alias.scope().table(), lower, upper, reverse, 1).map_err(read_error)
    }
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.view
            .scan(table, lower, upper, reverse, limit)
            .map_err(read_error)
    }
    fn put(&mut self, _: u64, _: &[u8], _: &[u8]) -> Result<()> {
        Err(Error::unsupported("completed reader is immutable"))
    }
    fn delete(&mut self, _: u64, _: &[u8]) -> Result<()> {
        Err(Error::unsupported("completed reader is immutable"))
    }
    // The physical transaction has already completed; dropping this owner only
    // releases its reader references, without another coordinator operation.
    fn commit(self: Box<Self>) -> Result<()> {
        Ok(())
    }
    fn rollback(self: Box<Self>) -> Result<()> {
        Ok(())
    }
}

impl StagedSession {
    pub fn commit_retaining(self) -> RetainedCompletion {
        self.finish_retaining(true)
    }
    pub fn rollback_retaining(self) -> RetainedCompletion {
        self.finish_retaining(false)
    }

    fn finish_retaining(mut self, commit: bool) -> RetainedCompletion {
        if let Err(error) = self.healthy() {
            return self.abort_without_view(error);
        }
        // Alias-only continuation retains its actual alias readers. Exporting
        // the unused original capture would introduce a redundant blocker for
        // its own successor. Explicit legacy reads/cursors keep that old base.
        let alias_only = !self.aliases.is_empty() && !self.legacy_reads.get();
        let original = if alias_only { None } else {
            match self.inner.as_mut().expect("active staged session").export_read_view() {
                Ok(view) => Some(view),
                Err(error) => return self.abort_without_view(error),
            }
        };
        let mut aliases = BTreeMap::new();
        for state in self.aliases.values() {
            let view = match self.inner.as_mut().expect("active staged session")
                .export_catalog_alias(&state.handle)
            {
                Ok(view) => view,
                Err(error) => return self.abort_without_view(error),
            };
            aliases.insert(state.handle.serial(), (state.handle.clone(), view));
        }
        let (base, base_scope) = if let Some(base) = original {
            (base, self.scope.clone())
        } else {
            let (alias, view) = aliases.values().next().expect("alias-only retained base");
            (view.clone(), Some(alias.scope().clone().into()))
        };
        let mut inner = self.inner.take().expect("active staged session");
        let mut stage_failure = None;
        if commit { stage_failure = self.flush_changes(inner.as_mut()).err(); }
        let committing = commit && stage_failure.is_none();
        let terminal = if committing {
            inner.commit()
        } else {
            inner.rollback()
        };
        let outcome = terminal_outcome(committing, &terminal);
        let mut result = match (terminal, stage_failure) {
            (Err(cleanup), Some(operation)) => Err(Error::new(
                cleanup.kind(),
                format!("staging failed: {operation}; cleanup failed: {cleanup}"),
            )),
            (Ok(()), Some(error)) | (Err(error), None) => Err(error),
            (Ok(()), None) => Ok(()),
        }
        .map_err(|e| e.with_transaction(self.id));
        if outcome.is_none() {
            return RetainedCompletion {
                result,
                outcome,
                reader: None,
            };
        }
        let retained = base.outcome().and_then(|saved| {
            if Some(saved) != outcome {
                return Err(Error::new(
                    ErrorKind::IOError,
                    "retained outcome does not match transaction completion",
                ));
            }
            for (_, view) in aliases.values() {
                if view.outcome()? != saved {
                    return Err(Error::new(ErrorKind::IOError,
                        "alias outcome does not match original transaction completion"));
                }
            }
            if saved == Outcome::Abort && !self.changes.is_empty() {
                self.advance()?;
                self.changes.clear();
            }
            Ok(())
        });
        if let Err(error) = retained {
            let kind = if outcome == Some(Outcome::Commit) {
                ErrorKind::CommittedFailure
            } else {
                ErrorKind::IOError
            };
            let message = match result {
                Ok(()) => format!("transaction completed but retained reader failed: {error}"),
                Err(operation) => {
                    format!("transaction failed: {operation}; retained reader failed: {error}")
                }
            };
            result = Err(Error::new(kind, message).with_transaction(self.id));
            return RetainedCompletion {
                result,
                outcome,
                reader: None,
            };
        }
        self.undo.clear();
        self.marks.clear();
        self.inherited_views.clear();
        self.write_mode = None;
        self.bytes = self
            .changes
            .iter()
            .map(|(key, value)| charge(key, value.as_deref()))
            .sum();
        self.inner = Some(Box::new(BaseSession {
            id: self.id,
            view: base.clone(),
            aliases: aliases.clone(),
        }));
        RetainedCompletion {
            result,
            outcome,
            reader: Some(RetainedSession {
                state: self, base, base_scope, alias_only,
                alias_bases: aliases.into_iter().map(|(serial, (_, view))| (serial, view)).collect(),
            }),
        }
    }
    fn abort_without_view(mut self, operation: Error) -> RetainedCompletion {
        let terminal = self.inner.take().expect("active staged session").rollback();
        let outcome = terminal_outcome(false, &terminal);
        let error = match terminal {
            Ok(()) => operation,
            Err(cleanup) => Error::new(
                cleanup.kind(),
                format!("operation failed: {operation}; cleanup failed: {cleanup}"),
            ),
        };
        let result = Err(error.with_transaction(self.id));
        RetainedCompletion {
            result,
            outcome,
            reader: None,
        }
    }
}

fn read_error(error: Error) -> Error {
    // This reader exists only after a known terminal. A later read failure
    // cannot change that completed transaction into an unknown write outcome.
    if error.kind() == ErrorKind::UnknownCommit {
        Error::new(ErrorKind::IOError, error.to_string())
    } else {
        error
    }
}

fn terminal_outcome(commit: bool, result: &Result<()>) -> Option<Outcome> {
    match result {
        Ok(()) => Some(if commit {
            Outcome::Commit
        } else {
            Outcome::Abort
        }),
        Err(error) => match error.kind() {
            ErrorKind::UnknownCommit => None,
            ErrorKind::CommittedFailure => Some(Outcome::Commit),
            _ => Some(Outcome::Abort),
        },
    }
}
