#[path = "attachment.rs"]
mod attachment;
pub use attachment::AttachmentOwner;
#[path = "blob.rs"]
mod blob;
pub(crate) use blob::BlobPin;
#[path = "catalogs.rs"]
mod catalogs;
#[path = "checkpoint.rs"]
mod checkpoint;
#[path = "import.rs"]
mod import;
#[path = "journal.rs"]
mod journal;
#[path = "page_size.rs"]
mod page_size;
#[path = "snapshot.rs"]
pub(crate) mod snapshot;
#[path = "vacuum.rs"]
mod vacuum;
use crate::cursor::Cursor;
use crate::kv::{kv_error, sql_error, Failure, Reader, Writer};
use journal::{Access, JournalState, Membership};
use mako_kv::staged::{Limits, Savepoint, StagedSession};
use mako_kv::{
    Backend as KvBackend, Error, ErrorKind, Outcome, ReaderExclusion, SqlScope, TransactionId,
    WriteMode,
};
use mako_sql_storage::{Database as Catalog, JournalPolicy, Kind, Read, Rows};
use page_size::FormatState;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use turso_core::storage::logical::{self, Cookie, IOResult, IOResultOr, ReservationMode, Tree};
use turso_core::{ConnectOpts, LimboError, Result};

#[cfg(all(test, feature = "test-hooks"))]
#[path = "../tests/support/cursor_cache.rs"]
pub(crate) mod cursor_tests;

#[cfg(test)]
#[path = "../tests/support/import_model.rs"]
mod import_model_tests;

/// Initialization can fail after starting a metadata transaction. Keep its
/// original outcome identity available even on failure.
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
    catalog_names: Arc<BTreeMap<String, CatalogBinding>>,
}
#[derive(Clone, Copy)]
struct CatalogBinding {
    table: u64,
    catalog: Catalog,
}
impl Database {
    pub fn new(backend: Arc<dyn KvBackend>, table: u64, namespace: [u8; 16]) -> Self {
        Self {
            backend,
            catalog: Catalog::new(namespace),
            table,
            catalog_names: Arc::new(BTreeMap::new()),
        }
    }
    /// Configure an exact SQL attachment name for an initialized Mako catalog.
    /// Names are case-sensitive and never open a local database file. Existing
    /// connections keep their configuration when a cloned Database is changed.
    /// Both catalogs must use the same backend handle so their SQL writes can
    /// share one transaction owner.
    pub fn with_catalog(
        mut self,
        name: impl Into<String>,
        database: &Database,
    ) -> mako_kv::Result<Self> {
        let name = name.into();
        if name.is_empty() || name == ":memory:" || name.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidArgument,
                "persistent catalog name is empty, private, or contains NUL",
            ));
        }
        if !Arc::ptr_eq(&self.backend, &database.backend) {
            return Err(Error::new(
                ErrorKind::InvalidArgument,
                "attached catalogs must share the original backend handle",
            ));
        }
        if let Some(prior) = self.catalog_names.get(&name) {
            if prior.table != database.table
                || prior.catalog.scope_prefix() != database.catalog.scope_prefix()
            {
                return Err(Error::new(
                    ErrorKind::InvalidArgument,
                    "configured catalog name already identifies another catalog",
                ));
            }
            return Ok(self);
        }
        Arc::make_mut(&mut self.catalog_names).insert(
            name,
            CatalogBinding {
                table: database.table,
                catalog: database.catalog,
            },
        );
        Ok(self)
    }
    fn begin_storage(&self) -> mako_kv::Result<StagedSession> {
        StagedSession::begin_sql_scoped(
            self.backend.as_ref(),
            SqlScope::new(self.table, self.catalog.scope_prefix())?,
            transaction_limits(),
        )
    }
    fn begin_alias_storage(&self) -> mako_kv::Result<Writer> {
        let scope = SqlScope::new(self.table, self.catalog.scope_prefix())?;
        Writer::capture(self.begin_storage()?, scope)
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
    pub fn connect(&self) -> std::result::Result<Connection, OpenError> {
        self.connect_access(false, false)
    }
    /// Open an immutable read-only SQL connection to an initialized namespace.
    /// SQL cannot turn this permission off with PRAGMA query_only.
    pub fn connect_readonly(&self) -> std::result::Result<Connection, OpenError> {
        self.connect_access(true, true)
    }
    /// Restrict only main when a URI narrows a read-write SQLite open.
    /// Configured attachments retain the caller's original permissions.
    pub fn connect_readonly_main(&self) -> std::result::Result<Connection, OpenError> {
        self.connect_access(true, false)
    }
    fn connect_access(
        &self,
        readonly: bool,
        attachments_readonly: bool,
    ) -> std::result::Result<Connection, OpenError> {
        // Turso loads the logical schema lazily. Capture format metadata now
        // so an idle connection keeps its opening value until real SQL access.
        let format = self.read_format().map_err(OpenError::from_storage)?;
        let session = Arc::new(Session {
            database: self.clone(),
            state: Arc::new(Mutex::new(State {
                attachments_readonly,
                catalogs: BTreeMap::from([(
                    0,
                    CatalogState {
                        readonly,
                        binding: Some(CatalogBinding {
                            table: self.table,
                            catalog: self.catalog,
                        }),
                        format,
                        ..CatalogState::default()
                    },
                )]),
                ..State::default()
            })),
            catalog_id: 0,
            readonly,
        });
        let db = turso_core::Database::open_logical(
            Arc::new(Connector(session.clone())),
            Arc::new(crate::sqlite::Sqlite),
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
        frontend.set_implicit_locale_collations(false);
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
    fn is_readonly(&self) -> bool {
        self.0.readonly
    }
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
    Off,
}
impl RollbackMode {
    fn parse(request: &str) -> Option<Self> {
        [
            Self::Delete,
            Self::Truncate,
            Self::Persist,
            Self::Memory,
            Self::Off,
        ]
        .into_iter()
        .find(|mode| request.eq_ignore_ascii_case(mode.name()))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Truncate => "truncate",
            Self::Persist => "persist",
            Self::Memory => "memory",
            Self::Off => "off",
        }
    }
}
#[derive(Default)]
struct CatalogState {
    readonly: bool,
    observers: Vec<std::sync::Weak<snapshot::Changes>>,
    binding: Option<CatalogBinding>,
    alias: Option<mako_kv::CatalogAlias>,
    sql_write: bool,
    exclusion_requested: bool,
    rollback_mode: RollbackMode,
    journal: JournalState,
    format: FormatState,
    vacuum_format: Option<FormatState>,
}
#[derive(Default)]
struct State {
    attachments_readonly: bool,
    begun: bool,
    active_import: Option<u64>,
    catalogs: BTreeMap<u64, CatalogState>,
    next_catalog: u64,
    source: Source,
    marks: Vec<(u64, Option<Savepoint>)>,
    next_mark: u64,
    generation: u64,
    blob_pins: Vec<std::sync::Weak<BlobPin>>,
    last_error: Option<Error>,
    fenced: Option<Error>,
}
impl State {
    fn no_import(&self) -> Result<()> {
        if self.active_import.is_some() {
            return Err(LimboError::Busy);
        }
        Ok(())
    }
    fn catalog(&mut self, id: u64) -> &mut CatalogState {
        self.catalogs.get_mut(&id).expect("registered SQL catalog")
    }
    fn healthy(&mut self) -> Result<()> {
        if let Some(error) = &self.fenced {
            return Err(kv_error(error.clone()));
        }
        let failure = self.catalogs.values().find_map(|catalog| {
            let member = catalog.journal.membership.as_ref()?;
            // Only the original exporting attempt can use pending membership.
            let pending_source = matches!(&self.source, Source::Active(writer)
                if writer.session.id() == member.source);
            if pending_source {
                None
            } else {
                member.lease.check().err()
            }
        });
        if let Some(error) = failure {
            self.error(&error);
            self.fenced = Some(error.clone());
            return Err(kv_error(error));
        }
        Ok(())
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
    state: Arc<Mutex<State>>,
    catalog_id: u64,
    readonly: bool,
}
pub(crate) enum View<'a> {
    Active(&'a mut Writer),
    Retained(&'a mut Reader),
}
/// A record can be reused only within this exact catalog capture and private
/// write history. Completion and successor admission also change this stamp.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReadStamp {
    alias: mako_kv::CatalogAlias,
    generation: u64,
    staged_generation: u64,
    retained: bool,
}
impl ReadStamp {
    pub fn can_reuse_record(&self) -> bool {
        // Keep the ordinary read path for private writes and completed views.
        // Untouched active views still require provider authority validation.
        !self.retained && self.staged_generation == 0
    }
}
impl View<'_> {
    pub fn validate_record_cache(&mut self) -> std::result::Result<bool, Failure> {
        match self {
            Self::Active(writer) => {
                let alias = writer.alias().clone();
                writer
                    .session
                    .validate_catalog_alias(&alias)
                    .map_err(Failure::Kv)
            }
            Self::Retained(_) => Ok(false),
        }
    }
}
impl Read for View<'_> {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Failure> {
        match self {
            Self::Active(s) => s.get(key),
            Self::Retained(s) => s.get(key),
        }
    }
    fn scan_prefix_batch(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        through: Option<&[u8]>,
    ) -> std::result::Result<Rows, Failure> {
        match self {
            Self::Active(s) => s.scan_prefix_batch(prefix, after, through),
            Self::Retained(s) => s.scan_prefix_batch(prefix, after, through),
        }
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> std::result::Result<Rows, Failure> {
        match self {
            Self::Active(s) => s.scan_prefix_after(prefix, after, limit),
            Self::Retained(s) => s.scan_prefix_after(prefix, after, limit),
        }
    }
}
impl Session {
    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        let state = self.state.lock().expect("SQL session");
        if !state.catalogs.contains_key(&self.catalog_id) {
            return Err(LimboError::InvalidArgument(
                "SQL catalog has been detached".into(),
            ));
        }
        Ok(state)
    }

    fn upgrade_retained(&self, state: &mut State, mode: WriteMode) -> Result<()> {
        let Source::Retained(reader) = &mut state.source else {
            unreachable!("retained source required")
        };
        let source_alias = reader.alias.clone();
        let candidate = reader
            .session
            .begin_alias_successor(&source_alias, mode)
            .map_err(|e| {
                state.error(&e);
                if e.kind() == ErrorKind::Busy {
                    LimboError::BusySnapshot
                } else {
                    kv_error(e)
                }
            })?;
        let alias = match candidate.successor_alias(&source_alias) {
            Ok(alias) => alias,
            Err(operation) => {
                let id = candidate.id();
                let error = match candidate.rollback() {
                    Ok(()) => operation,
                    Err(cleanup) => Error::new(
                        cleanup.kind(),
                        format!(
                            "SQL successor alias failed: {operation}; cleanup failed: {cleanup}"
                        ),
                    )
                    .with_transaction(id),
                };
                state.error(&error);
                return Err(kv_error(error));
            }
        };
        self.adopt_candidate(
            state,
            Writer::with_alias(candidate, alias),
            Access::Read,
            false,
            true,
        )
    }
    fn adopt_candidate(
        &self,
        state: &mut State,
        mut writer: Writer,
        access: Access,
        new_view: bool,
        write_format: bool,
    ) -> Result<()> {
        use mako_sql_storage::Error as E;
        let refresh = new_view
            && (!state.catalog(self.catalog_id).journal.schema_probe
                || !state.catalog(self.catalog_id).journal.schema_seen);
        let refresh_format = new_view
            && (!state.catalog(self.catalog_id).journal.schema_probe
                || !state.catalog(self.catalog_id).format.observed);
        let result = (|| -> mako_sql_storage::Result<_, Failure> {
            let kv = |e| E::Backend(Failure::Kv(e));
            let aliases = if new_view {
                Vec::new()
            } else {
                Self::successor_aliases(state, &writer.session).map_err(kv)?
            };
            let policy = if new_view {
                self.database.catalog.journal_policy(&mut writer)?
            } else {
                state
                    .catalog(self.catalog_id)
                    .journal
                    .effective
                    .expect("retained SQL policy")
            };
            if let Some(mode) = access.mode(policy) {
                writer.admit_write(mode).map_err(kv)?;
            }
            let exclusive = access.excludes(policy);
            if exclusive && writer.exclude_readers().map_err(kv)? != ReaderExclusion::Granted {
                return Err(kv(Error::new(
                    ErrorKind::TryAgain,
                    "SQL readers still active",
                )));
            }
            let membership = if refresh
                && policy == JournalPolicy::Wal
                && state.catalog(self.catalog_id).journal.membership.is_none()
            {
                Some(Membership {
                    lease: writer.export_connection().map_err(kv)?,
                    source: writer.session.id(),
                })
            } else {
                None
            };
            let mut format = state.catalog(self.catalog_id).format;
            if refresh_format {
                format.observe_storage(self.database.catalog, &mut writer)?;
            }
            if write_format {
                self.materialize_format(&mut writer, &mut format)?;
            }
            let marks = state
                .marks
                .iter()
                .map(|_| writer.session.savepoint().map_err(kv))
                .collect::<mako_sql_storage::Result<Vec<_>, Failure>>()?;
            Ok((policy, exclusive, membership, marks, format, aliases))
        })();
        let (policy, exclusive, membership, marks, format, aliases) = match result {
            Ok(prepared) => prepared,
            Err(error) => return Err(self.cancel_candidate(state, writer, error)),
        };
        // Publish connection state only after admission and all private marks
        // succeed. Refusal preserves an earlier reader and completed lease.
        let selected = writer.alias().clone();
        snapshot::inherit_images(state, &mut writer, &aliases);
        state.source = Source::Active(writer);
        for (id, alias) in aliases {
            state.catalog(id).alias = Some(alias);
        }
        state.catalog(self.catalog_id).alias = Some(selected);
        state.catalog(self.catalog_id).format = format;
        state.catalog(self.catalog_id).exclusion_requested = exclusive;
        state.catalog(self.catalog_id).journal.effective = Some(policy);
        if refresh {
            state.catalog(self.catalog_id).refresh_policy(policy);
        }
        if let Some(membership) = membership {
            state.catalog(self.catalog_id).journal.membership = Some(membership);
        }
        for ((_, token), mark) in state.marks.iter_mut().zip(marks) {
            *token = Some(mark);
        }
        Ok(())
    }
    fn begin_storage_access(&self, access: Access) -> Result<()> {
        let mut state = self.lock_state()?;
        self.begin_storage_access_locked(&mut state, access)
    }
    fn begin_storage_access_locked(&self, state: &mut State, access: Access) -> Result<()> {
        state.healthy()?;
        state.no_import()?;
        if self.readonly && access != Access::Read {
            return Err(LimboError::ReadOnly);
        }
        if access != Access::Read {
            if matches!(state.source, Source::Empty) {
                let candidate = self.database.begin_alias_storage().map_err(|e| {
                    state.error(&e);
                    kv_error(e)
                })?;
                self.adopt_candidate(state, candidate, access, true, true)?;
            } else {
                self.capture(state)?;
                // New candidates and retained-reader successors prepare their
                // format before publication. Only an already active reader
                // still needs materialization after its writer admission.
                let needs_format = !state.catalog(self.catalog_id).sql_write
                    && matches!(state.source, Source::Active(_));
                let policy = state
                    .catalog(self.catalog_id)
                    .journal
                    .effective
                    .expect("captured SQL policy");
                self.admit_mode(state, access.mode(policy).expect("writer access"))?;
                if access.excludes(policy) && !state.catalog(self.catalog_id).sql_write {
                    self.exclude(state)?;
                }
                if needs_format {
                    self.materialize_current_format(state)?;
                }
            }
            state.catalog(self.catalog_id).sql_write = true;
        }
        state.begun = true;
        Ok(())
    }
    fn admit_mode(&self, state: &mut State, mode: WriteMode) -> Result<()> {
        match &mut state.source {
            Source::Active(writer) => writer.admit_write(mode).map_err(|e| {
                state.error(&e);
                if e.kind() == ErrorKind::Busy {
                    LimboError::BusySnapshot
                } else {
                    kv_error(e)
                }
            }),
            Source::Retained(_) => self.upgrade_retained(state, mode),
            Source::Empty => Err(LimboError::InternalError(
                "writer upgrade requires a captured source".into(),
            )),
        }
    }
    fn exclude(&self, state: &mut State) -> Result<()> {
        let Source::Active(writer) = &mut state.source else {
            return Err(LimboError::InternalError(
                "SQL exclusion requires a writer candidate".into(),
            ));
        };
        match writer.exclude_readers() {
            Ok(admission) => {
                state.catalog(self.catalog_id).exclusion_requested = true;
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
    fn capture(&self, state: &mut State) -> Result<()> {
        state.healthy()?;
        state.no_import()?;
        if !state.begun {
            return Err(LimboError::InternalError(
                "logical transaction has not begun".into(),
            ));
        }
        if matches!(state.source, Source::Empty) {
            let candidate = self.database.begin_alias_storage().map_err(|e| {
                state.error(&e);
                kv_error(e)
            })?;
            self.adopt_candidate(state, candidate, Access::Read, true, false)?;
        }
        if state.catalog(self.catalog_id).alias.is_none() {
            if matches!(state.source, Source::Retained(_)) {
                self.continue_catalog_reader(state)?;
            }
            if !self.try_capture_added_catalog(state)? {
                return Err(LimboError::Busy);
            }
        }
        self.select_catalog(state)?;
        if state.catalog(self.catalog_id).journal.effective.is_none() {
            self.observe_added_catalog(state)?;
        }
        Ok(())
    }
    pub fn read<T>(
        &self,
        f: impl FnOnce(&mut View<'_>, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        self.read_stamped(|view, catalog, _| f(view, catalog))
            .map(|(value, _)| value)
    }
    pub fn read_stamped<T>(
        &self,
        f: impl FnOnce(&mut View<'_>, Catalog, &ReadStamp) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<(T, ReadStamp)> {
        let mut state = self.lock_state()?;
        self.capture(&mut state)?;
        let (alias, staged_generation, retained) = match &state.source {
            Source::Active(s) => (s.alias().clone(), s.session.generation(), false),
            Source::Retained(s) => (s.alias.clone(), s.session.generation(), true),
            Source::Empty => unreachable!("captured view"),
        };
        let stamp = ReadStamp {
            alias,
            generation: state.generation,
            staged_generation,
            retained,
        };
        let result = match &mut state.source {
            Source::Active(s) => f(&mut View::Active(s), self.database.catalog, &stamp),
            Source::Retained(s) => f(&mut View::Retained(s), self.database.catalog, &stamp),
            Source::Empty => unreachable!("captured view"),
        };
        result.map(|value| (value, stamp)).map_err(|e| {
            state.storage_error(&e);
            sql_error(e)
        })
    }
    pub fn write<T>(
        &self,
        f: impl FnOnce(&mut Writer, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        self.write_with_blob_invalidation(None, f)
    }
    pub(crate) fn write_row<T>(
        &self,
        tree: i64,
        rowid: Option<i64>,
        f: impl FnOnce(&mut Writer, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        self.write_with_blob_invalidation(Some((tree, rowid)), f)
    }
    fn write_with_blob_invalidation<T>(
        &self,
        row: Option<(i64, Option<i64>)>,
        f: impl FnOnce(&mut Writer, Catalog) -> mako_sql_storage::Result<T, Failure>,
    ) -> Result<T> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        if self.readonly {
            return Err(LimboError::ReadOnly);
        }
        state.advance()?;
        self.capture(&mut state)?;
        if !matches!(state.source, Source::Active(_)) {
            return Err(LimboError::InternalError(
                "logical write requires writer admission".into(),
            ));
        }
        if let Some((tree, rowid)) = row {
            // Notify under the same lock as the mutation. A BLOB byte write
            // uses write() and therefore leaves sibling BLOB pins valid.
            state.expire_blob_row(self.catalog_id, tree, rowid);
        }
        let Source::Active(s) = &mut state.source else {
            unreachable!("active source checked");
        };
        let result = f(s, self.database.catalog);
        result.map_err(|e| {
            state.storage_error(&e);
            sql_error(e)
        })
    }
    fn rollback_to_mark(&self, mark: u64, transaction_start: bool) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        state.advance()?;
        let i = state
            .marks
            .iter()
            .position(|(id, _)| *id == mark)
            .ok_or_else(|| LimboError::InternalError("SQL savepoint missing".into()))?;
        let rollback_observers = if transaction_start {
            snapshot::rollback_observers(&state)
        } else {
            Vec::new()
        };
        let token = state.marks[i].1;
        if let (Source::Active(s), Some(token)) = (&mut state.source, token) {
            s.session.rollback_to(token).map_err(kv_error)?;
        }
        for catalog in self.registered_catalogs(&state) {
            if state.catalog(catalog.catalog_id).format.materialized {
                catalog.materialize_current_format(&mut state)?;
            }
        }
        state.marks.truncate(i + 1);
        for observer in rollback_observers {
            observer.restart();
        }
        Ok(())
    }
    fn finish(&self, commit: bool, keep: bool) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        if commit {
            state.no_import()?;
        }
        if !commit {
            state.advance()?;
        }
        let pending_reader = state
            .catalogs
            .values()
            .any(|catalog| catalog.exclusion_requested)
            && !state.catalogs.values().any(|catalog| catalog.sql_write);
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
        if publish && matches!(state.source, Source::Active(_)) {
            for catalog in self.registered_catalogs(&state) {
                let cached = state.catalog(catalog.catalog_id);
                if !cached.sql_write {
                    continue;
                }
                let mode = cached.vacuum_format.unwrap_or(cached.format).auto_vacuum;
                catalog.select_catalog(&mut state)?;
                let Source::Active(writer) = &mut state.source else {
                    unreachable!("vacuum maintenance keeps the original writer");
                };
                catalog
                    .database
                    .catalog
                    .finish_auto_vacuum(writer, mode)
                    .map_err(|error| {
                        state.storage_error(&error);
                        sql_error(error)
                    })?;
            }
        }
        if keep {
            snapshot::prepare_retention(&mut state)?;
        }
        let publications = if publish {
            snapshot::track_publications(&mut state, keep)?
        } else {
            Vec::new()
        };
        let rollback_observers = snapshot::rollback_observers(&state);
        state.active_import = None;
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
                let alias = writer.alias().clone();
                let images = writer.images;
                let completed = if publish {
                    writer.session.commit_retaining()
                } else {
                    writer.session.rollback_retaining()
                };
                if let Some(session) = completed.reader {
                    state.source = Source::Retained(Reader {
                        session,
                        alias,
                        images,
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
        let generation = state.generation;
        for publication in publications {
            let reader = match &mut state.source {
                Source::Retained(reader) => Some(reader),
                _ => None,
            };
            publication.complete(publish && result.is_ok(), reader, generation);
        }
        if !publish || result.is_err() {
            for observer in rollback_observers {
                observer.restart();
            }
        }
        state.marks.clear();
        let empty = matches!(state.source, Source::Empty);
        state.begun = keep && !empty;
        for catalog in state.catalogs.values_mut() {
            if let Some(format) = catalog.vacuum_format.take() {
                if publish && result.is_ok() {
                    catalog.format = format;
                }
            }
            catalog.sql_write = false;
            catalog.format.materialized = false;
            catalog.exclusion_requested = false;
            if empty {
                catalog.journal.effective = None;
                catalog.alias = None;
            }
            if commit && result.is_ok() && catalog.journal.schema_probe {
                catalog.journal.schema_seen = true;
            }
            catalog.journal.schema_probe = false;
        }
        result.map_err(|e| {
            state.error(&e);
            kv_error(e)
        })?;
        state.healthy()
    }
}
impl logical::Catalog for Session {
    fn transaction_state(&self) -> logical::CatalogTransaction {
        use logical::CatalogTransaction;
        let state = self.state.lock().expect("SQL session");
        match state.catalogs.get(&self.catalog_id) {
            Some(catalog) if catalog.sql_write => CatalogTransaction::Write,
            Some(catalog) if catalog.alias.is_some() => CatalogTransaction::Read,
            _ => CatalogTransaction::None,
        }
    }

    fn reserve_writer(&self, mode: ReservationMode) -> Result<()> {
        self.begin_storage_access(match mode {
            ReservationMode::Immediate => Access::Immediate,
            ReservationMode::Exclusive => Access::Exclusive,
        })
    }

    fn checkpoint(&self, mode: turso_core::CheckpointMode) -> Result<()> {
        self.checkpoint_catalog(mode)
    }

    fn prepare_schema(&self) -> Result<Option<logical::AttachmentSchema>> {
        self.prepare_catalog_schema().map(Some)
    }

    fn detach(&self) -> Result<()> {
        self.detach_catalog()
    }

    fn page_size(&self, requested: Option<u32>) -> Result<u32> {
        self.cached_page_size(requested)
    }
    fn auto_vacuum(
        &self,
        requested: Option<logical::AutoVacuumMode>,
    ) -> Result<logical::AutoVacuumMode> {
        self.cached_auto_vacuum(requested)
    }
    fn page_count(&self) -> IOResultOr<u32> {
        Ok(IOResult::Done(
            self.read(|s, db| db.page_usage(s))?.allocated,
        ))
    }
    fn incremental_vacuum(&self) -> IOResultOr<bool> {
        Ok(IOResult::Done(
            self.write(|s, db| db.incremental_vacuum(s, 1))? != 0,
        ))
    }
    fn vacuum(
        &self,
        roots: &[(i64, Tree)],
        options: logical::VacuumOptions,
        before_rebuild: &dyn Fn(logical::VacuumStart) -> Result<()>,
        check_interrupt: &dyn Fn() -> Result<()>,
    ) -> IOResultOr<()> {
        Ok(IOResult::Done(self.vacuum_catalog(
            roots,
            options,
            before_rebuild,
            check_interrupt,
        )?))
    }
    fn max_page_count(&self, requested: u32) -> IOResultOr<u32> {
        Ok(IOResult::Done(self.maximum_page_count(requested)?))
    }
    fn integrity_check(&self, roots: &[(i64, Tree)]) -> IOResultOr<Option<String>> {
        Ok(IOResult::Done(self.check_integrity(roots, false)?))
    }
    fn integrity_check_selected(&self, roots: &[(i64, Tree)]) -> IOResultOr<Option<String>> {
        Ok(IOResult::Done(self.check_integrity(roots, true)?))
    }
    fn begin(&self, write: bool) -> IOResultOr<()> {
        self.begin_storage_access(if write { Access::Write } else { Access::Read })?;
        Ok(IOResult::Done(()))
    }
    fn begin_schema_probe(&self) -> IOResultOr<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        state.catalog(self.catalog_id).journal.schema_probe = true;
        state.begun = true;
        Ok(IOResult::Done(()))
    }
    fn journal_mode(
        &self,
        requested: Option<&str>,
        context: &mut logical::JournalContext,
    ) -> Result<logical::JournalMode> {
        self.change_journal(requested, context)
    }
    fn open_cursor(&self, tree: i64, kind: Tree) -> IOResultOr<Box<dyn logical::CursorTrait>> {
        let expected = match kind {
            Tree::Table { .. } => Kind::Table,
            Tree::Index { .. } | Tree::WithoutRowid { .. } => Kind::Index,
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
    fn open_record_stream(
        &self,
        tree: i64,
        index: bool,
    ) -> IOResultOr<Box<dyn logical::RecordStream>> {
        let table = !index;
        let expected = if table { Kind::Table } else { Kind::Index };
        let (kind, stamp) = self.read_stamped(|s, catalog, _| catalog.tree(tree).kind(s))?;
        if kind != expected {
            return Err(LimboError::Corrupt("SQL tree kind mismatch".into()).into());
        }
        Ok(IOResult::Done(Box::new(crate::cursor::RecordStream {
            session: Arc::new(self.clone()),
            tree,
            table,
            stream: mako_sql_storage::RecordStream::default(),
            stamp: Some(stamp),
            snapshot: None,
        })))
    }
    fn snapshot_identity(&self) -> IOResultOr<Arc<dyn logical::SnapshotIdentity>> {
        let (snapshot, _) = self
            .read_stamped(|view, database, stamp| self.snapshot_in_view(view, database, stamp))?;
        Ok(IOResult::Done(Arc::new(snapshot)))
    }
    fn track_changes(&self) -> Result<Option<Box<dyn logical::CatalogChanges>>> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        let changes = Arc::new(snapshot::Changes::default());
        let observers = &mut state.catalog(self.catalog_id).observers;
        observers.retain(|observer| observer.strong_count() != 0);
        observers.push(Arc::downgrade(&changes));
        Ok(Some(Box::new(snapshot::Tracker {
            backend: self.database.backend.clone(),
            changes,
        })))
    }
    fn export_metadata(&self) -> IOResultOr<logical::ImportMetadata> {
        Ok(IOResult::Done(self.export_catalog()?))
    }
    fn create_tree(&self, index: bool) -> IOResultOr<i64> {
        Ok(IOResult::Done(self.write(|s, db| {
            db.create_tree(s, if index { Kind::Index } else { Kind::Table })
                .map(|t| t.id())
        })?))
    }
    fn replace_contents(
        &self,
        metadata: &logical::ImportMetadata,
        source: &mut dyn logical::RecordImport,
    ) -> IOResultOr<()> {
        Ok(IOResult::Done(self.replace_catalog(metadata, source)?))
    }
    fn begin_import(
        &self,
        metadata: &logical::ImportMetadata,
    ) -> IOResultOr<Box<dyn logical::CatalogImport>> {
        Ok(IOResult::Done(Box::new(
            self.begin_catalog_import(metadata)?,
        )))
    }
    fn destroy_tree(&self, tree: i64) -> IOResultOr<()> {
        Ok(IOResult::Done(
            self.write_row(tree, None, |s, db| db.tree(tree).destroy(s))?,
        ))
    }
    fn clear_tree(&self, tree: i64) -> IOResultOr<u64> {
        Ok(IOResult::Done(
            self.write_row(tree, None, |s, db| db.tree(tree).clear(s))?,
        ))
    }
    fn read_cookie(&self, cookie: Cookie) -> IOResultOr<i64> {
        if matches!(
            cookie,
            Cookie::LargestRootPageNumber | Cookie::IncrementalVacuum
        ) {
            let mode = self.read(|s, db| db.auto_vacuum(s))?;
            let enabled = match cookie {
                Cookie::LargestRootPageNumber => mode != mako_sql_storage::AutoVacuum::None,
                _ => mode == mako_sql_storage::AutoVacuum::Incremental,
            };
            return Ok(IOResult::Done(i64::from(enabled)));
        }
        if matches!(cookie, Cookie::FreePageCount) {
            return Ok(IOResult::Done(
                self.read(|s, db| db.page_usage(s))?.free.into(),
            ));
        }
        Ok(IOResult::Done(
            self.read(|s, db| db.read_cookie(s, cookie as u32))?,
        ))
    }
    fn write_cookie(&self, cookie: Cookie, value: i64) -> IOResultOr<()> {
        if matches!(cookie, Cookie::IncrementalVacuum) {
            let mode = match value {
                0 => mako_sql_storage::AutoVacuum::Full,
                1 => mako_sql_storage::AutoVacuum::Incremental,
                _ => {
                    return Err(LimboError::InternalError(
                        "invalid incremental vacuum cookie".into(),
                    )
                    .into())
                }
            };
            self.write(|s, db| db.set_auto_vacuum(s, mode))?;
            self.lock_state()?
                .catalog(self.catalog_id)
                .format
                .auto_vacuum = mode;
            return Ok(IOResult::Done(()));
        }
        Ok(IOResult::Done(
            self.write(|s, db| db.write_cookie(s, cookie as u32, value))?,
        ))
    }
}

impl logical::Session for Session {
    fn check_connection(&self) -> Result<()> {
        self.lock_state()?.healthy()
    }

    fn release_main(&self) -> Result<()> {
        self.finish(false, false)?;
        let mut state = self.lock_state()?;
        // Keep the session handle valid for coordinating attached catalogs.
        // Drop the old main membership and exclude it from BEGIN IMMEDIATE.
        state
            .catalogs
            .insert(self.catalog_id, CatalogState::default());
        Ok(())
    }

    fn prepare_attachment(&self, name: &str) -> Result<Box<dyn logical::Attachment>> {
        self.prepare_catalog_attachment(name, false)
    }

    fn prepare_readonly_attachment(&self, name: &str) -> Result<Box<dyn logical::Attachment>> {
        self.prepare_catalog_attachment(name, true)
    }

    fn reserve(&self, mode: ReservationMode) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        let catalogs = self.registered_catalogs(&state);
        for catalog in catalogs {
            if catalog.readonly {
                state.begun = true;
                catalog.capture(&mut state)?;
            } else {
                catalog.begin_storage_access_locked(
                    &mut state,
                    match mode {
                        ReservationMode::Immediate => Access::Immediate,
                        ReservationMode::Exclusive => Access::Exclusive,
                    },
                )?;
            }
        }
        Ok(())
    }
    fn prepare_commit(&self) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        let catalogs = self.registered_catalogs(&state);
        for catalog in catalogs {
            let cached = state.catalog(catalog.catalog_id);
            if cached.journal.effective == Some(JournalPolicy::Rollback) && cached.sql_write {
                catalog.select_catalog(&mut state)?;
                catalog.exclude(&mut state)?;
            }
        }
        Ok(())
    }

    fn write_generation(&self) -> u64 {
        self.state.lock().expect("SQL session").generation
    }
    fn savepoint(&self) -> Result<u64> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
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
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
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
        self.rollback_to_mark(mark, false)
    }
    fn rollback_to_start(&self, mark: u64) -> Result<()> {
        self.rollback_to_mark(mark, true)
    }
    fn commit(&self, keep_read_view: bool) -> IOResultOr<()> {
        Ok(IOResult::Done(self.finish(true, keep_read_view)?))
    }
    fn rollback(&self, keep_read_view: bool) -> Result<()> {
        self.finish(false, keep_read_view)
    }
}

fn transaction_limits() -> Limits {
    // A SQL row can own several KV objects, including index entries and tree
    // nodes. Keep their count separate from the public KV client's default.
    // The private byte/undo limits and encoded native prepare limit still apply.
    Limits {
        keys: 65_536,
        ..Limits::default()
    }
}
