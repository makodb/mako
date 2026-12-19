//! Savepoint-aware private writes over one retained distributed read view.
//!
//! Begin this session at the first storage access, not at SQL BEGIN DEFERRED.
//! No mutations reach the participant until commit. Undo only changes private
//! effects; read dependencies and the original snapshot remain retained.
use crate::{
    Backend, Bound, Error, ErrorKind, Result, Row, Session, SqlScope, SqlScopes, TransactionId,
    SqlWriteModes, WriteMode,
};
use std::collections::BTreeMap;
mod retained;
mod aliases;
pub use retained::{RetainedCompletion, RetainedSession};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Target {
    Table(u64),
    Alias { serial: u64, table: u64 },
}
impl Target {
    fn table(self) -> u64 {
        match self { Self::Table(table) | Self::Alias { table, .. } => table }
    }
}
type Key = (Target, Vec<u8>);
type Value = Option<Vec<u8>>;

/// Limits on private state, independent of the final encoded prepare limit.
/// Byte charges include keys, values and fixed per-entry metadata. They do not
/// describe allocator overhead or transient returned rows. Native commit still
/// checks its own durable record budget before publishing any mutation.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub keys: usize,
    pub undo_entries: usize,
    pub savepoints: usize,
    pub bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            keys: 4096,
            undo_entries: 65536,
            savepoints: 1024,
            bytes: sto_core::limits::MAX_TRANSACTION_BYTES,
        }
    }
}

/// An opaque mark belongs to exactly one transaction. Rollback retains the
/// named mark and removes younger marks; release removes it and younger marks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Savepoint {
    transaction: TransactionId,
    sequence: u64,
}
struct Mark {
    token: Savepoint,
    undo: usize,
}
struct Undo {
    key: Key,
    previous: Option<Value>,
}

/// An owned continuation over one transaction and private-write generation.
/// Its bounds are private so callers cannot reuse a continuation for a different
/// query. After mutation or rollback, open a new cursor at the intended key.
pub struct Cursor {
    transaction: TransactionId,
    generation: u64,
    target: Target,
    lower: Bound,
    upper: Bound,
    reverse: bool,
    done: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PageLimits {
    pub rows: usize,
    pub bytes: usize,
}
impl Default for PageLimits {
    fn default() -> Self {
        Self {
            rows: 128,
            bytes: 1024 * 1024,
        }
    }
}
pub struct Page {
    pub rows: Vec<Row>,
    /// True only after observing exhaustion of both retained and private rows.
    pub done: bool,
}

pub struct StagedSession {
    inner: Option<Box<dyn Session>>,
    id: TransactionId,
    changes: BTreeMap<Key, Value>,
    // Previously committed alias values are read-only inputs, never redo.
    inherited: BTreeMap<Key, Value>,
    inherited_views: BTreeMap<u64, std::sync::Arc<dyn crate::ReadView>>,
    inherited_bytes: usize,
    legacy_reads: std::cell::Cell<bool>,
    undo: Vec<Undo>,
    marks: Vec<Mark>,
    next_mark: u64,
    generation: u64,
    bytes: usize,
    limits: Limits,
    write_mode: Option<WriteMode>,
    catalog_modes: Option<SqlWriteModes>,
    scope: Option<SqlScopes>,
    aliases: BTreeMap<u64, aliases::AliasState>,
    failed: Option<Error>,
}

impl StagedSession {
    /// Capture before exposing data. Cleanup failures retain the native outcome
    /// identity; they cannot be hidden by a capture or staging error.
    pub fn begin(backend: &dyn Backend, limits: Limits) -> Result<Self> {
        Self::capture(backend.begin()?, limits)
    }
    pub fn begin_sql_scoped(
        backend: &dyn Backend,
        scope: SqlScope,
        limits: Limits,
    ) -> Result<Self> {
        Self::begin_sql_scopes(backend, scope.into(), limits)
    }
    pub fn begin_sql_scopes(
        backend: &dyn Backend,
        scopes: SqlScopes,
        limits: Limits,
    ) -> Result<Self> {
        let inner = backend.begin_sql_scopes(scopes.clone())?;
        Self::capture_scoped(inner, limits, Some(scopes))
    }
    pub fn begin_connection(
        source: &dyn crate::ConnectionLease,
        scope: SqlScope,
        limits: Limits,
    ) -> Result<Self> {
        Self::begin_connection_scopes(source, scope.into(), limits)
    }
    pub fn begin_connection_scopes(
        source: &dyn crate::ConnectionLease,
        scopes: SqlScopes,
        limits: Limits,
    ) -> Result<Self> {
        Self::capture_scoped(source.begin_session()?, limits, Some(scopes))
    }
    fn capture_scoped(
        inner: Box<dyn Session>,
        limits: Limits,
        expected: Option<SqlScopes>,
    ) -> Result<Self> {
        if inner.sql_scopes() != expected {
            let id = inner.id();
            let error = Error::invalid("provider changed the SQL storage scope");
            return Err(inner.rollback().err().unwrap_or(error).with_transaction(id));
        }
        Self::capture(inner, limits)
    }
    pub(crate) fn capture(mut inner: Box<dyn Session>, limits: Limits) -> Result<Self> {
        let id = inner.id();
        let scope = inner.sql_scopes();
        if let Err(error) = inner.capture_read_view() {
            return Err(inner.rollback().err().unwrap_or(error).with_transaction(id));
        }
        if inner.sql_scopes() != scope {
            let error = Error::invalid("provider changed the SQL storage scopes during capture");
            return Err(inner.rollback().err().unwrap_or(error).with_transaction(id));
        }
        Ok(Self {
            inner: Some(inner),
            id,
            changes: BTreeMap::new(),
            inherited: BTreeMap::new(),
            inherited_views: BTreeMap::new(),
            inherited_bytes: 0,
            legacy_reads: std::cell::Cell::new(false),
            undo: Vec::new(),
            marks: Vec::new(),
            next_mark: 0,
            generation: 0,
            bytes: 0,
            limits,
            write_mode: None,
            catalog_modes: None,
            scope,
            aliases: BTreeMap::new(),
            failed: None,
        })
    }

    /// Add catalog ownership without changing private rows, savepoints or
    /// cursor generations. A refusal leaves the old exact set usable.
    pub fn extend_catalog_scopes(&mut self, desired: SqlScopes) -> Result<crate::CatalogAdmission> {
        self.healthy()?;
        let prior = self.scope.clone().ok_or_else(|| {
            Error::unsupported("catalog extension requires SQL scopes").with_transaction(self.id)
        })?;
        desired.check_extension_of(&prior).map_err(|e| e.with_transaction(self.id))?;
        let admission = self.call(|inner| {
            if inner.sql_scopes().as_ref() != Some(&prior) {
                return Err(Error::invalid("provider changed catalog ownership before extension"));
            }
            let admission = inner.extend_catalog_scopes(desired.clone())?;
            let expected = if admission == crate::CatalogAdmission::Admitted { &desired } else { &prior };
            if inner.sql_scopes().as_ref() != Some(expected) {
                return Err(Error::invalid("provider changed catalog ownership during extension"));
            }
            Ok(admission)
        })?;
        if admission == crate::CatalogAdmission::Admitted { self.scope = Some(desired); }
        Ok(admission)
    }

    pub fn id(&self) -> TransactionId {
        self.id
    }
    /// The exact authorized catalogs, including earlier successful extensions.
    /// This metadata does not establish transaction liveness or read freshness.
    pub fn catalog_scopes(&self) -> Option<&SqlScopes> {
        self.scope.as_ref()
    }
    pub fn export_connection(&mut self) -> Result<std::sync::Arc<dyn crate::ConnectionLease>> {
        self.healthy()?;
        if self.scope.is_none() {
            return Err(
                Error::unsupported("connection membership requires a SQL scope")
                    .with_transaction(self.id),
            );
        }
        self.call(|inner| inner.export_connection())
    }
    /// Monotone across attempted writes and rollback, including rejected writes.
    /// Cursors can use this to detect that their private contents need reseeking.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Admit an explicit SQL write begin before its first private mutation.
    /// This publishes no effects and does not reserve an exclusive writer lock.
    pub fn admit_write(&mut self) -> Result<()> {
        self.admit_write_mode(WriteMode::Shared)
    }
    /// Acquire or promote writer ownership. A typed refusal keeps the original
    /// reader, overlay and mode; savepoint rollback retains admitted ownership.
    pub fn admit_write_mode(&mut self, mode: WriteMode) -> Result<()> {
        self.healthy()?;
        if let Some(scopes) = &self.scope {
            return self.admit_catalog_writes(SqlWriteModes::uniform(scopes, mode));
        }
        if self
            .write_mode
            .is_some_and(|prior| prior == mode || prior == WriteMode::Reserved)
        {
            return Ok(());
        }
        let admission = self.call(|inner| inner.admit_write_mode(mode))?;
        crate::scope::admission_result(admission).map_err(|e| e.with_transaction(self.id))?;
        self.write_mode = Some(mode);
        Ok(())
    }
    /// Admit exact catalog modes as one operation. Successful prior reservations
    /// survive weaker requests and savepoint rollback. Typed refusal changes no
    /// modes, private rows or marks.
    pub fn admit_catalog_writes(&mut self, modes: SqlWriteModes) -> Result<()> {
        self.healthy()?;
        let scopes = self.scope.as_ref().ok_or_else(|| {
            Error::unsupported("catalog writer admission requires SQL scopes").with_transaction(self.id)
        })?;
        modes.check_scopes(scopes).map_err(|e| e.with_transaction(self.id))?;
        let desired = modes.with_prior(self.catalog_modes.as_ref())
            .map_err(|e| e.with_transaction(self.id))?;
        if self.catalog_modes.as_ref() == Some(&desired) { return Ok(()); }
        let admission = self.call(|inner| inner.admit_catalog_writes(modes))?;
        crate::scope::admission_result(admission).map_err(|e| e.with_transaction(self.id))?;
        self.catalog_modes = Some(desired);
        Ok(())
    }
    fn single_scope(&self) -> Result<SqlScope> {
        self.scope.as_ref().ok_or_else(|| {
            Error::unsupported("catalog exclusion requires SQL scopes")
        })?.single().cloned().map_err(|e| e.with_transaction(self.id))
    }
    /// Reserve and exclude readers of the singleton catalog. Multiple catalogs
    /// require an explicit scope before any mode can change.
    pub fn exclude_readers(&mut self) -> Result<crate::ReaderExclusion> {
        self.healthy()?;
        self.exclude_catalog_readers(self.single_scope()?)
    }
    pub fn exclude_catalog_readers(&mut self, scope: SqlScope) -> Result<crate::ReaderExclusion> {
        self.admit_catalog_writes((scope.clone(), WriteMode::Reserved).into())?;
        self.call(|inner| inner.exclude_catalog_readers(scope))
    }
    /// Hold reader and connection exclusion for the singleton catalog.
    pub fn exclude_connections(&mut self) -> Result<crate::ReaderExclusion> {
        self.healthy()?;
        self.exclude_catalog_connections(self.single_scope()?)
    }
    pub fn exclude_catalog_connections(&mut self, scope: SqlScope) -> Result<crate::ReaderExclusion> {
        self.admit_catalog_writes((scope.clone(), WriteMode::Reserved).into())?;
        self.call(|inner| inner.exclude_catalog_connections(scope))
    }
    fn check_point(&self, table: u64, key: &[u8]) -> Result<()> {
        if let Some(scope) = &self.scope {
            scope
                .check_point(table, key)
                .map_err(|e| e.with_transaction(self.id))?;
        }
        Ok(())
    }
    fn check_range(&self, table: u64, lower: &Bound, upper: &Bound) -> Result<()> {
        if let Some(scope) = &self.scope {
            scope
                .check_range(table, lower, upper)
                .map_err(|e| e.with_transaction(self.id))?;
        }
        Ok(())
    }
    fn healthy(&self) -> Result<()> {
        self.failed.clone().map_or(Ok(()), Err)?;
        self.inherited_views.values().try_for_each(|view| view.check())
            .map_err(|e| e.with_transaction(self.id))
    }
    fn advance(&mut self) -> Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::invalid("staged generation exhausted"))?;
        Ok(())
    }
    fn call<T>(&mut self, f: impl FnOnce(&mut dyn Session) -> Result<T>) -> Result<T> {
        self.healthy()?;
        let result = f(self.inner.as_mut().expect("active staged session").as_mut())
            .map_err(|error| error.with_transaction(self.id));
        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }
        result
    }
    pub fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.get_from(Target::Table(table), key)
    }
    fn get_from(&mut self, target: Target, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.healthy()?;
        self.check_target_point(target, key)?;
        valid_key(key)?;
        if matches!(target, Target::Table(_)) { self.legacy_reads.set(true); }
        let key_owned = (target, key.to_vec());
        if let Some(value) = self.changes.get(&key_owned).or_else(|| self.inherited.get(&key_owned)) {
            return Ok(value.clone());
        }
        self.base_get(target, key)
    }
    pub fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.mutate(table, key, Some(value))
    }
    pub fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.mutate(table, key, None)
    }
    fn mutate(&mut self, table: u64, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.mutate_target(Target::Table(table), key, value)
    }
    fn mutate_target(&mut self, target: Target, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.healthy()?;
        self.advance()?;
        self.check_target_point(target, key)?;
        if matches!(target, Target::Table(_)) && !self.aliases.is_empty() {
            return Err(Error::unsupported("use the catalog alias for staged mutations")
                .with_transaction(self.id));
        }
        valid_key(key)?;
        if value.is_some_and(|v| v.len() > sto_core::limits::MAX_VALUE) {
            return Err(Error::invalid("staged value exceeds native limit"));
        }
        // Admission replaces this alias's old committed overlay with the
        // equivalent native base before charging a new private mutation.
        if let Target::Alias { serial, .. } = target {
            let alias = self.aliases[&serial].handle.clone();
            self.admit_alias_write(&alias, WriteMode::Shared)?;
        }
        let key = (target, key.to_vec());
        let previous = self.changes.get(&key);
        let record_undo = !self.marks.is_empty();
        let old_charge = previous.map_or(0, |v| charge(&key, v.as_deref()));
        let undo_charge = if record_undo {
            charge(&key, previous.and_then(|v| v.as_deref()))
        } else {
            0
        };
        let bytes = self.bytes - old_charge;
        let bytes = bytes
            .saturating_add(charge(&key, value))
            .saturating_add(undo_charge);
        if (previous.is_none() && self.changes.len() + self.inherited.len() >= self.limits.keys)
            || (record_undo && self.undo.len() >= self.limits.undo_entries)
            || bytes.saturating_add(self.inherited_bytes) > self.limits.bytes
        {
            return Err(Error::invalid(format!(
                "staged effects exceed private state budget: keys {}/{}, undo entries {}/{}, bytes {}/{}",
                self.changes.len() + usize::from(previous.is_none()),
                self.limits.keys,
                self.undo.len() + usize::from(record_undo),
                self.limits.undo_entries,
                bytes,
                self.limits.bytes,
            )));
        }
        if matches!(target, Target::Alias { .. }) {
            // The exact alias was admitted above.
        } else if let Some(scopes) = &self.scope {
            let scope = scopes.scope_for_point(target.table(), &key.1)?.clone();
            self.admit_catalog_writes((scope, WriteMode::Shared).into())?;
        } else {
            self.admit_write()?;
        }
        if !self.changes.contains_key(&key) {
            // Resolve routing, validate the table, and retain the original point
            // or absence dependency before accepting a private mutation.
            self.base_get(target, &key.1)?;
        }
        if record_undo {
            self.undo.push(Undo {
                key: key.clone(),
                previous: self.changes.get(&key).cloned(),
            });
        }
        self.changes.insert(key, value.map(<[u8]>::to_vec));
        self.bytes = bytes;
        Ok(())
    }

    pub fn savepoint(&mut self) -> Result<Savepoint> {
        self.healthy()?;
        if self.marks.len() >= self.limits.savepoints {
            return Err(Error::invalid(
                "savepoint depth exceeds private state budget",
            ));
        }
        self.next_mark = self
            .next_mark
            .checked_add(1)
            .ok_or_else(|| Error::invalid("savepoint identities exhausted"))?;
        let token = Savepoint {
            transaction: self.id,
            sequence: self.next_mark,
        };
        self.marks.push(Mark {
            token,
            undo: self.undo.len(),
        });
        Ok(token)
    }
    fn mark(&self, token: Savepoint) -> Result<usize> {
        self.healthy()?;
        self.marks
            .iter()
            .position(|mark| mark.token == token)
            .ok_or_else(|| Error::invalid("savepoint is not active in this transaction"))
    }
    pub fn rollback_to(&mut self, token: Savepoint) -> Result<()> {
        let index = self.mark(token)?;
        self.advance()?;
        while self.undo.len() > self.marks[index].undo {
            let undo = self.undo.pop().expect("undo after mark");
            self.bytes -= charge(&undo.key, undo.previous.as_ref().and_then(|v| v.as_deref()));
            if let Some(value) = self.changes.remove(&undo.key) {
                self.bytes -= charge(&undo.key, value.as_deref());
            }
            if let Some(value) = undo.previous {
                self.bytes += charge(&undo.key, value.as_deref());
                self.changes.insert(undo.key, value);
            }
        }
        self.marks.truncate(index + 1);
        Ok(())
    }
    pub fn release(&mut self, token: Savepoint) -> Result<()> {
        let index = self.mark(token)?;
        self.marks.truncate(index);
        if self.marks.is_empty() {
            for undo in self.undo.drain(..) {
                self.bytes -= charge(&undo.key, undo.previous.as_ref().and_then(|v| v.as_deref()));
            }
        }
        Ok(())
    }

    pub fn cursor(&self, table: u64, lower: Bound, upper: Bound, reverse: bool) -> Result<Cursor> {
        self.target_cursor(Target::Table(table), lower, upper, reverse)
    }
    fn target_cursor(&self, target: Target, lower: Bound, upper: Bound, reverse: bool) -> Result<Cursor> {
        self.healthy()?;
        self.check_target_range(target, &lower, &upper)?;
        if matches!(target, Target::Table(_)) { self.legacy_reads.set(true); }
        for bound in [&lower, &upper] {
            match bound {
                Bound::Included(key) | Bound::Excluded(key) => valid_key(key)?,
                Bound::Unbounded => (),
            }
        }
        Ok(Cursor {
            transaction: self.id,
            generation: self.generation,
            target,
            lower,
            upper,
            reverse,
            done: false,
        })
    }

    /// Produce a bounded page without silently truncating the range. Successful
    /// calls advance only past returned rows. A budget error leaves the cursor
    /// unchanged and allows retry with a larger page budget. Native failures
    /// retain their usual attempt failure and cleanup requirements.
    pub fn page(&mut self, cursor: &mut Cursor, limits: PageLimits) -> Result<Page> {
        self.healthy()?;
        if cursor.transaction != self.id || cursor.generation != self.generation {
            return Err(Error::invalid(
                "cursor belongs to another transaction or private-write generation",
            ));
        }
        if limits.rows == 0
            || limits.rows > 4096
            || limits.bytes == 0
            || limits.bytes > sto_core::limits::MAX_TRANSACTION_BYTES
        {
            return Err(Error::invalid("invalid cursor page budget"));
        }
        if cursor.done {
            return Ok(Page {
                rows: Vec::new(),
                done: true,
            });
        }
        let mut lower = cursor.lower.clone();
        let mut upper = cursor.upper.clone();
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        let done = loop {
            // One visible row of lookahead distinguishes a full final page from
            // a truncated page. Refetching it uses the same retained snapshot.
            let Some(row) = self
                .scan_from(
                    cursor.target,
                    lower.clone(),
                    upper.clone(),
                    cursor.reverse,
                    1,
                )?
                .pop()
            else {
                break true;
            };
            if rows.len() == limits.rows {
                break false;
            }
            let size = row.key.len().saturating_add(row.value.len());
            if size > limits.bytes - bytes {
                if rows.is_empty() {
                    return Err(Error::new(
                        ErrorKind::Incomplete,
                        "next row exceeds cursor page byte budget",
                    ));
                }
                break false;
            }
            bytes += size;
            if cursor.reverse {
                upper = Bound::Excluded(row.key.clone());
            } else {
                lower = Bound::Excluded(row.key.clone());
            }
            rows.push(row);
        };
        cursor.lower = lower;
        cursor.upper = upper;
        cursor.done = done;
        Ok(Page { rows, done })
    }

    /// Merge private mutations with the retained ordered view. Tombstones do
    /// not consume the requested row limit. Private rows carry zero commit metadata.
    /// Base pages are byte-bounded and live only inside this call. A collection
    /// budget failure cannot poison the underlying attempt before the caller
    /// narrows a scan. A short base page does not imply EOF.
    pub fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.scan_from(Target::Table(table), lower, upper, reverse, limit)
    }
    fn scan_from(
        &mut self,
        target: Target,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.collect_range(target, lower, upper, reverse, limit, None)
    }

    fn collect_range(
        &mut self,
        target: Target,
        mut lower: Bound,
        mut upper: Bound,
        reverse: bool,
        limit: usize,
        batch_bytes: Option<usize>,
    ) -> Result<Vec<Row>> {
        self.healthy()?;
        self.check_target_range(target, &lower, &upper)?;
        let mut rows = Vec::new();
        if matches!(target, Target::Table(_)) { self.legacy_reads.set(true); }
        let mut bytes = 0usize;
        let mut base = None;
        let mut pending = std::collections::VecDeque::new();
        let mut base_done = false;
        while rows.len() < limit {
            if base.is_none() && !base_done {
                if pending.is_empty() {
                    pending = self.base_page(target, lower.clone(), upper.clone(), reverse)?.into();
                    base_done = pending.is_empty();
                }
                base = pending.pop_front();
            }
            let staged = self.next_effect(target, &lower, &upper, reverse);
            let choose_staged = staged.is_some_and(|((_, key), _)| {
                base.as_ref().is_none_or(|row: &Row| {
                    if reverse {
                        *key >= row.key
                    } else {
                        *key <= row.key
                    }
                })
            });
            let (key, row) = if choose_staged {
                let ((_, key), value) = staged.expect("chosen staged row");
                if base.as_ref().is_some_and(|row| row.key == *key) {
                    base.take();
                }
                (
                    key.clone(),
                    value.as_ref().map(|value| Row {
                        key: key.clone(),
                        value: value.clone(),
                        commit_time: sto_core::clock::distributed::CommitTime::ZERO,
                    }),
                )
            } else if let Some(row) = base.take() {
                (row.key.clone(), Some(row))
            } else {
                break;
            };
            if reverse {
                upper = Bound::Excluded(key);
            } else {
                lower = Bound::Excluded(key);
            }
            if let Some(row) = row {
                bytes = bytes
                    .saturating_add(row.key.len())
                    .saturating_add(row.value.len());
                if batch_bytes.is_some_and(|max| bytes > max) {
                    if rows.is_empty() {
                        return Err(Error::new(
                            ErrorKind::Incomplete,
                            "next row exceeds alias batch byte budget",
                        ));
                    }
                    // Resume after the last returned key, including when this
                    // row came from a private overwrite of a base key.
                    break;
                }
                if bytes > sto_core::limits::MAX_TRANSACTION_BYTES {
                    return Err(Error::new(
                        ErrorKind::Incomplete,
                        "staged scan exceeds collection budget; use narrower bounds",
                    ));
                }
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// Flush the surviving effects once into the original attempt, then use its
    /// normal atomic commit. A failure consumes this attempt; UnknownCommit must
    /// be resolved by id and must never cause replay of the staged mutations.
    pub fn commit(mut self) -> Result<()> {
        if let Err(error) = self.healthy() {
            return Err(self.abort_error(error));
        }
        let mut inner = self.inner.take().expect("active staged session");
        if let Err(error) = self.flush_changes(inner.as_mut()) {
            return Err(inner.rollback().err().unwrap_or(error).with_transaction(self.id));
        }
        inner
            .commit()
            .map_err(|error| error.with_transaction(self.id))
    }
    fn abort_error(&mut self, error: Error) -> Error {
        self.inner
            .take()
            .expect("active staged session")
            .rollback()
            .err()
            .unwrap_or(error)
            .with_transaction(self.id)
    }
    pub fn rollback(mut self) -> Result<()> {
        self.inner
            .take()
            .expect("active staged session")
            .rollback()
            .map_err(|error| error.with_transaction(self.id))
    }
}
impl Drop for StagedSession {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let _ = inner.rollback();
        }
    }
}
fn valid_key(key: &[u8]) -> Result<()> {
    if key.len() > sto_core::limits::MAX_KEY {
        Err(Error::invalid("staged key exceeds native limit"))
    } else {
        Ok(())
    }
}
fn charge(key: &Key, value: Option<&[u8]>) -> usize {
    128 + key.1.len() + value.map_or(0, <[u8]>::len)
}
fn contains(key: &[u8], lower: &Bound, upper: &Bound) -> bool {
    let lo = match lower {
        Bound::Unbounded => true,
        Bound::Included(v) => key >= v,
        Bound::Excluded(v) => key > v,
    };
    let hi = match upper {
        Bound::Unbounded => true,
        Bound::Included(v) => key <= v,
        Bound::Excluded(v) => key < v,
    };
    lo && hi
}
