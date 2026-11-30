use crate::cursor::Cursor;
use crate::kv::{kv_error, sql_error, Failure, Reader, Writer};
use mako_kv::staged::{Limits, Savepoint, StagedSession};
use mako_kv::{
    Backend as KvBackend, Error, ErrorKind, Outcome, ReaderExclusion, SqlScope, TransactionId,
    WriteMode,
};
use mako_sql_storage::{Database as Catalog, JournalPolicy, Kind, Read, Rows};
use std::sync::{Arc, Mutex};
use turso_core::storage::logical::{self, Cookie, IOResult, IOResultOr, ReservationMode, Tree};
use turso_core::{ConnectOpts, LimboError, Result};

/// Opening can perform a schema read or metadata transaction before returning
/// a connection. Keep its original outcome identity available even on failure.
#[derive(Debug)]
pub struct OpenError {
    pub sql: LimboError,
    pub storage: Option<Error>,
}
impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.sql.fmt(f)
    }
}
impl std::error::Error for OpenError {}
impl OpenError {
    fn from_storage(error: mako_sql_storage::Error<Failure>) -> Self {
        let mut state = State::default();
        state.storage_error(&error);
        Self {
            sql: sql_error(error),
            storage: state.last_error,
        }
    }
}

/// Experimental SQL binding. The supplied physical table must be configured
/// with SQL ownership. All accesses use the shared KV SQL admission path.
#[derive(Clone)]
pub struct Database {
    pub(crate) backend: Arc<dyn KvBackend>,
    pub(crate) catalog: Catalog,
    pub(crate) table: u64,
}
impl Database {
    pub fn new(backend: Arc<dyn KvBackend>, table: u64, namespace: [u8; 16]) -> Self {
        Self {
            backend,
            catalog: Catalog::new(namespace),
            table,
        }
    }
    fn begin_storage(&self) -> mako_kv::Result<StagedSession> {
        StagedSession::begin_sql_scoped(
            self.backend.as_ref(),
            SqlScope::new(self.table, self.catalog.scope_prefix())?,
            Limits::default(),
        )
    }
    /// Initialize only metadata in an ordinary Mako transaction. Errors retain
    /// the original transaction identity. The caller must resolve an uncertain
    /// outcome rather than repeat initialization blindly.
    pub fn initialize(&self) -> std::result::Result<(), OpenError> {
        self.initialize_storage(None)
            .map_err(OpenError::from_storage)
    }
    /// Create with this SQL concurrency policy, or verify that an existing
    /// database already uses it. This does not switch an existing policy.
    pub fn initialize_with_policy(
        &self,
        policy: JournalPolicy,
    ) -> std::result::Result<(), OpenError> {
        self.initialize_storage(Some(policy))
            .map_err(OpenError::from_storage)
    }
    fn initialize_storage(
        &self,
        policy: Option<JournalPolicy>,
    ) -> mako_sql_storage::Result<(), Failure> {
        use mako_sql_storage::Error as StorageError;
        let backend_error = |e| StorageError::Backend(Failure::Kv(e));
        let mut writer = Writer::new(self.begin_storage().map_err(backend_error)?, self.table);
        let initialized = match policy {
            Some(policy) => self.catalog.initialize_with_policy(&mut writer, policy),
            None => self.catalog.initialize(&mut writer),
        };
        let result = initialized.and_then(|()| {
            // These defaults are properties of the SQLite dialect, not pages.
            if self
                .catalog
                .read_cookie(&mut writer, Cookie::DatabaseFormat as u32)?
                == 0
            {
                self.catalog
                    .write_cookie(&mut writer, Cookie::DatabaseFormat as u32, 4)?;
                self.catalog
                    .write_cookie(&mut writer, Cookie::DatabaseTextEncoding as u32, 1)?;
            }
            Ok(())
        });
        if let Err(operation) = result {
            return match writer.session.rollback() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(StorageError::Cleanup {
                    operation: Box::new(operation),
                    cleanup: Box::new(backend_error(cleanup)),
                }),
            };
        }
        writer.session.commit().map_err(backend_error)
    }
    fn read_policy(&self) -> mako_sql_storage::Result<JournalPolicy, Failure> {
        use mako_sql_storage::Error as StorageError;
        let backend_error = |e| StorageError::Backend(Failure::Kv(e));
        let mut reader = Writer::new(self.begin_storage().map_err(backend_error)?, self.table);
        let operation = self.catalog.journal_policy(&mut reader);
        match (operation, reader.session.rollback()) {
            (Ok(policy), Ok(())) => Ok(policy),
            (Err(operation), Ok(())) => Err(operation),
            (Ok(_), Err(cleanup)) => Err(backend_error(cleanup)),
            (Err(operation), Err(cleanup)) => Err(StorageError::Cleanup {
                operation: Box::new(operation),
                cleanup: Box::new(backend_error(cleanup)),
            }),
        }
    }
    pub fn connect(&self) -> std::result::Result<Connection, OpenError> {
        let policy = self.read_policy().map_err(OpenError::from_storage)?;
        let session = Arc::new(Session {
            database: self.clone(),
            policy,
            state: Arc::new(Mutex::new(State::default())),
        });
        let db = turso_core::Database::open_logical(
            Arc::new(Connector(session.clone())),
            Arc::new(turso_sqlite::SqliteDialect),
        )
        .map_err(|sql| OpenError { sql, storage: None })?;
        let frontend = db
            .connect(ConnectOpts::new(turso_core::SessionRole::Superuser))
            .map_err(|sql| OpenError {
                sql,
                storage: session
                    .state
                    .lock()
                    .expect("SQL session")
                    .last_error
                    .clone(),
            })?;
        Ok(Connection { frontend, session })
    }
    pub fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.backend.resolve(id)
    }
}

pub struct Connection {
    frontend: Arc<turso_core::Connection>,
    session: Arc<Session>,
}
impl Connection {
    pub fn frontend(&self) -> &Arc<turso_core::Connection> {
        &self.frontend
    }
    /// Includes the original identity for an uncertain completion. Resolving it
    /// does not reactivate a lost read view or permit replay on this connection.
    pub fn last_storage_error(&self) -> Option<Error> {
        self.session
            .state
            .lock()
            .expect("SQL session")
            .last_error
            .clone()
    }
}
impl std::ops::Deref for Connection {
    type Target = Arc<turso_core::Connection>;
    fn deref(&self) -> &Self::Target {
        &self.frontend
    }
}
struct Connector(Arc<Session>);
impl logical::Backend for Connector {
    fn connect(&self) -> Result<Arc<dyn logical::Session>> {
        Ok(self.0.clone())
    }
}

#[derive(Default)]
enum Source {
    #[default]
    Empty,
    Active(Writer),
    Retained(Reader),
}
#[derive(Clone, Copy, Default)]
enum RollbackMode {
    #[default]
    Delete,
    Truncate,
    Persist,
    Memory,
}
impl RollbackMode {
    fn parse(request: &str) -> Option<Self> {
        [Self::Delete, Self::Truncate, Self::Persist, Self::Memory]
            .into_iter()
            .find(|mode| request.eq_ignore_ascii_case(mode.name()))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Truncate => "truncate",
            Self::Persist => "persist",
            Self::Memory => "memory",
        }
    }
}
#[derive(Default)]
struct State {
    begun: bool,
    sql_write: bool,
    exclusion_requested: bool,
    rollback_mode: RollbackMode,
    source: Source,
    marks: Vec<(u64, Option<Savepoint>)>,
    next_mark: u64,
    generation: u64,
    last_error: Option<Error>,
    fenced: Option<Error>,
}
impl State {
    fn healthy(&self) -> Result<()> {
        self.fenced.clone().map_or(Ok(()), |e| Err(kv_error(e)))
    }
    fn advance(&mut self) -> Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| LimboError::InternalError("SQL write generation exhausted".into()))?;
        Ok(())
    }
    fn error(&mut self, error: &Error) {
        // A cleanup error must not replace a possibly committed operation's
        // identity or turn a known commit into an ordinary retryable failure.
        if self.fenced.is_some() {
            return;
        }
        self.last_error = Some(error.clone());
        if matches!(
            error.kind(),
            ErrorKind::UnknownCommit | ErrorKind::CommittedFailure
        ) {
            self.fenced = Some(error.clone());
        }
    }
    fn storage_error(&mut self, error: &mako_sql_storage::Error<Failure>) {
        match error {
            mako_sql_storage::Error::Backend(Failure::Kv(error)) => self.error(error),
            mako_sql_storage::Error::Cleanup { operation, cleanup } => {
                self.storage_error(operation);
                self.storage_error(cleanup);
            }
            _ => (),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    database: Database,
    policy: JournalPolicy,
    state: Arc<Mutex<State>>,
}
pub(crate) enum View<'a> {
    Active(&'a mut Writer),
    Retained(&'a mut Reader),
}
impl Read for View<'_> {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Failure> {
        match self {
            Self::Active(s) => s.get(key),
            Self::Retained(s) => s.get(key),
        }
    }
    fn scan_prefix(&mut self, prefix: &[u8], limit: usize) -> std::result::Result<Rows, Failure> {
        match self {
            Self::Active(s) => s.scan_prefix(prefix, limit),
            Self::Retained(s) => s.scan_prefix(prefix, limit),
        }
    }
}
impl Session {
    fn upgrade_retained(&self, state: &mut State, mode: WriteMode) -> mako_kv::Result<()> {
        let Source::Retained(reader) = &mut state.source else {
            unreachable!("retained source required")
        };
        let candidate = reader.session.begin_successor_mode(mode)?;
        self.adopt_candidate(state, candidate, None, false)
    }
    fn adopt_candidate(
        &self,
        state: &mut State,
        mut candidate: StagedSession,
        mode: Option<WriteMode>,
        exclusive: bool,
    ) -> mako_kv::Result<()> {
        let id = candidate.id();
        // Bind marks and replace the source only after admission and mark
        // creation succeed. A refusal must leave any prior reader intact.
        let marks: mako_kv::Result<Vec<_>> = (|| {
            if let Some(mode) = mode {
                candidate.admit_write_mode(mode)?;
            }
            if exclusive && candidate.exclude_readers()? != ReaderExclusion::Granted {
                return Err(Error::new(ErrorKind::TryAgain, "SQL readers still active"));
            }
            state.marks.iter().map(|_| candidate.savepoint()).collect()
        })();
        let marks = match marks {
            Ok(marks) => marks,
            Err(operation) => {
                return Err(match candidate.rollback() {
                    Ok(()) => operation.with_transaction(id),
                    Err(cleanup) => Error::new(
                        cleanup.kind(),
                        format!("writer candidate failed: {operation}; cleanup failed: {cleanup}"),
                    )
                    .with_transaction(id),
                });
            }
        };
        state.source = Source::Active(Writer::new(candidate, self.database.table));
        state.exclusion_requested = exclusive;
        for ((_, token), mark) in state.marks.iter_mut().zip(marks) {
            *token = Some(mark);
        }
        Ok(())
    }
    fn begin_storage_mode(&self, requested: Option<WriteMode>) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        if let Some(mode) = requested {
            self.admit_mode(&mut state, mode)?;
            state.sql_write = true;
        }
        state.begun = true;
        Ok(())
    }
    fn admit_mode(&self, state: &mut State, mode: WriteMode) -> Result<()> {
        let fresh = matches!(state.source, Source::Empty);
        let result = match &mut state.source {
            Source::Active(writer) => writer.session.admit_write_mode(mode),
            Source::Retained(_) => self.upgrade_retained(state, mode),
            Source::Empty => self
                .database
                .begin_storage()
                .and_then(|candidate| self.adopt_candidate(state, candidate, Some(mode), false)),
        };
        result.map_err(|e| {
            state.error(&e);
            if !fresh && e.kind() == ErrorKind::Busy {
                LimboError::BusySnapshot
            } else {
                kv_error(e)
            }
        })
    }
    fn exclude(&self, state: &mut State) -> Result<()> {
        let Source::Active(writer) = &mut state.source else {
            return Err(LimboError::InternalError(
                "SQL exclusion requires a writer candidate".into(),
            ));
        };
        match writer.session.exclude_readers() {
            Ok(admission) => {
                state.exclusion_requested = true;
                if admission == ReaderExclusion::Granted {
                    Ok(())
                } else {
                    Err(LimboError::Busy)
                }
            }
            Err(error) => {
                state.error(&error);
                Err(kv_error(error))
            }
        }
    }
    fn reserve_exclusive(&self) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        if state.sql_write {
            // SQLite does not strengthen reader exclusion when the connection
            // was already in WRITE before a nested BEGIN EXCLUSIVE.
            self.admit_mode(&mut state, WriteMode::Reserved)?;
        } else if matches!(state.source, Source::Empty) {
            // A fresh refusal must release the candidate, including partial
            // owner gates. Existing readers instead retain Pending below.
            let result = self.database.begin_storage().and_then(|candidate| {
                self.adopt_candidate(&mut state, candidate, Some(WriteMode::Reserved), true)
            });
            if let Err(error) = result {
                state.error(&error);
                return Err(kv_error(error));
            }
        } else {
            self.admit_mode(&mut state, WriteMode::Reserved)?;
            self.exclude(&mut state)?;
        }
        state.begun = true;
        state.sql_write = true;
        Ok(())
    }
    fn capture(&self, state: &mut State) -> Result<()> {
        state.healthy()?;
        if !state.begun {
            return Err(LimboError::InternalError(
                "logical transaction has not begun".into(),
            ));
        }
        if matches!(state.source, Source::Empty) {
            let result = self
                .database
                .begin_storage()
                .and_then(|candidate| self.adopt_candidate(state, candidate, None, false));
            if let Err(e) = result {
                state.error(&e);
                return Err(kv_error(e));
            }
        }
        Ok(())
    }
    pub fn read<T>(
        &self,
        f: impl FnOnce(&mut View<'_>, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        let mut state = self.state.lock().expect("SQL session");
        self.capture(&mut state)?;
        let result = match &mut state.source {
            Source::Active(s) => f(&mut View::Active(s), self.database.catalog),
            Source::Retained(s) => f(&mut View::Retained(s), self.database.catalog),
            Source::Empty => unreachable!("captured view"),
        };
        result.map_err(|e| {
            state.storage_error(&e);
            sql_error(e)
        })
    }
    pub fn write<T>(
        &self,
        f: impl FnOnce(&mut Writer, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        let mut state = self.state.lock().expect("SQL session");
        state.advance()?;
        self.capture(&mut state)?;
        let Source::Active(s) = &mut state.source else {
            return Err(LimboError::InternalError(
                "logical write requires writer admission".into(),
            ));
        };
        let result = f(s, self.database.catalog);
        result.map_err(|e| {
            state.storage_error(&e);
            sql_error(e)
        })
    }
    fn finish(&self, commit: bool, keep: bool) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        if !commit {
            state.advance()?;
        }
        let pending_reader = state.exclusion_requested && !state.sql_write;
        if pending_reader && keep {
            // Read-only completion does not release SQLite's pending lock
            // while an unfinished reader still uses it. Keep the private
            // candidate; the final reader close will abort it below.
            if let Some(mark) = state.marks.iter().find_map(|(_, token)| *token) {
                let Source::Active(writer) = &mut state.source else {
                    return Err(LimboError::InternalError(
                        "SQL pending reader lost its candidate".into(),
                    ));
                };
                if let Err(error) = writer.session.release(mark) {
                    state.error(&error);
                    return Err(kv_error(error));
                }
            }
            state.marks.clear();
            state.begun = true;
            return Ok(());
        }
        let publish = commit && !pending_reader;
        let source = std::mem::take(&mut state.source);
        let result = match source {
            Source::Empty => Ok(()),
            Source::Retained(reader) => {
                if keep {
                    state.source = Source::Retained(reader);
                }
                Ok(())
            }
            Source::Active(writer) if keep => {
                let completed = if publish {
                    writer.session.commit_retaining()
                } else {
                    writer.session.rollback_retaining()
                };
                if let Some(session) = completed.reader {
                    state.source = Source::Retained(Reader {
                        session,
                        table: self.database.table,
                    });
                }
                completed.result
            }
            Source::Active(writer) => {
                if publish {
                    writer.session.commit()
                } else {
                    writer.session.rollback()
                }
            }
        };
        state.marks.clear();
        state.sql_write = false;
        state.exclusion_requested = false;
        state.begun = keep && !matches!(state.source, Source::Empty);
        result.map_err(|e| {
            state.error(&e);
            kv_error(e)
        })
    }
}
impl logical::Session for Session {
    fn begin(&self, write: bool) -> IOResultOr<()> {
        let mode = match self.policy {
            JournalPolicy::Wal => WriteMode::Shared,
            JournalPolicy::Rollback => WriteMode::Reserved,
        };
        self.begin_storage_mode(write.then_some(mode))?;
        Ok(IOResult::Done(()))
    }
    fn reserve(&self, mode: ReservationMode) -> Result<()> {
        if self.policy == JournalPolicy::Rollback && mode == ReservationMode::Exclusive {
            self.reserve_exclusive()
        } else {
            self.begin_storage_mode(Some(WriteMode::Reserved))
        }
    }
    fn prepare_commit(&self) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        if self.policy == JournalPolicy::Rollback && state.sql_write {
            self.exclude(&mut state)?;
        }
        Ok(())
    }
    fn journal_mode(&self, requested: Option<&str>) -> Result<&'static str> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        let current = match self.policy {
            JournalPolicy::Wal => "wal",
            JournalPolicy::Rollback => state.rollback_mode.name(),
        };
        let sqlite_mode = requested.is_some_and(|request| {
            ["delete", "truncate", "persist", "wal", "memory", "off"]
                .iter()
                .any(|mode| request.eq_ignore_ascii_case(mode))
        });
        // SQLite ignores recognized changes after a real page modification,
        // including after savepoint undo. Writer admission alone is not dirty.
        if sqlite_mode && matches!(&state.source, Source::Active(writer) if writer.is_modified()) {
            return Ok(current);
        }
        if self.policy == JournalPolicy::Rollback {
            if let Some(mode) = requested.and_then(RollbackMode::parse) {
                state.rollback_mode = mode;
                return Ok(mode.name());
            }
        }
        if requested.is_some_and(|requested| {
            [
                "delete",
                "truncate",
                "persist",
                "memory",
                "off",
                "wal",
                "mvcc",
                "experimental_mvcc",
            ]
            .iter()
            .any(|mode| requested.eq_ignore_ascii_case(mode))
                && !requested.eq_ignore_ascii_case(current)
        }) {
            return Err(LimboError::InvalidArgument(
                "Mako SQL does not yet support changing this database's journal policy".into(),
            ));
        }
        // SQLite ignores an unrecognized mode and returns the current one.
        // Same-policy requests do not open or finish a transaction.
        Ok(current)
    }
    fn open_cursor(&self, tree: i64, kind: Tree) -> IOResultOr<Box<dyn logical::CursorTrait>> {
        let expected = match kind {
            Tree::Table { .. } => Kind::Table,
            Tree::Index { .. } => Kind::Index,
        };
        let stored = self.read(|s, catalog| catalog.tree(tree).kind(s))?;
        if stored != expected {
            return Err(LimboError::Corrupt("SQL tree kind mismatch".into()).into());
        }
        Ok(IOResult::Done(Box::new(Cursor::new(
            Arc::new(self.clone()),
            tree,
            kind,
        ))))
    }
    fn create_tree(&self, index: bool) -> IOResultOr<i64> {
        Ok(IOResult::Done(self.write(|s, db| {
            db.create_tree(s, if index { Kind::Index } else { Kind::Table })
                .map(|t| t.id())
        })?))
    }
    fn destroy_tree(&self, tree: i64) -> IOResultOr<()> {
        Ok(IOResult::Done(
            self.write(|s, db| db.tree(tree).destroy(s))?,
        ))
    }
    fn clear_tree(&self, tree: i64) -> IOResultOr<u64> {
        Ok(IOResult::Done(self.write(|s, db| db.tree(tree).clear(s))?))
    }
    fn read_cookie(&self, cookie: Cookie) -> IOResultOr<i64> {
        Ok(IOResult::Done(
            self.read(|s, db| db.read_cookie(s, cookie as u32))?,
        ))
    }
    fn write_cookie(&self, cookie: Cookie, value: i64) -> IOResultOr<()> {
        Ok(IOResult::Done(
            self.write(|s, db| db.write_cookie(s, cookie as u32, value))?,
        ))
    }
    fn write_generation(&self) -> u64 {
        self.state.lock().expect("SQL session").generation
    }
    fn savepoint(&self) -> Result<u64> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        state.next_mark = state
            .next_mark
            .checked_add(1)
            .ok_or_else(|| LimboError::InternalError("SQL marks exhausted".into()))?;
        let id = state.next_mark;
        let mark = match &mut state.source {
            Source::Active(s) => Some(s.session.savepoint().map_err(kv_error)?),
            _ => None,
        };
        state.marks.push((id, mark));
        Ok(id)
    }
    fn release(&self, mark: u64) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        let i = state
            .marks
            .iter()
            .position(|(id, _)| *id == mark)
            .ok_or_else(|| LimboError::InternalError("SQL savepoint missing".into()))?;
        let token = state.marks[i].1;
        if let (Source::Active(s), Some(token)) = (&mut state.source, token) {
            s.session.release(token).map_err(kv_error)?;
        }
        state.marks.truncate(i);
        Ok(())
    }
    fn rollback_to(&self, mark: u64) -> Result<()> {
        let mut state = self.state.lock().expect("SQL session");
        state.healthy()?;
        state.advance()?;
        let i = state
            .marks
            .iter()
            .position(|(id, _)| *id == mark)
            .ok_or_else(|| LimboError::InternalError("SQL savepoint missing".into()))?;
        let token = state.marks[i].1;
        if let (Source::Active(s), Some(token)) = (&mut state.source, token) {
            s.session.rollback_to(token).map_err(kv_error)?;
        }
        state.marks.truncate(i + 1);
        Ok(())
    }
    fn commit(&self, keep_read_view: bool) -> IOResultOr<()> {
        Ok(IOResult::Done(self.finish(true, keep_read_view)?))
    }
    fn rollback(&self, keep_read_view: bool) -> Result<()> {
        self.finish(false, keep_read_view)
    }
}
