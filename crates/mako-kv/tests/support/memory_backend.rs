//! Test-only provider for the public KV contract, including the production SQL adapter.
//!
//! Snapshots copy a whole image and write validation uses a store-wide version.
//! This deliberately permits more conflicts than native Mako. It models no
//! network, persistence, authority changes or recovery. Only catalog aliases
//! support reader and idle connection exclusion. Checkpoints remain unsupported.
use mako_kv::{
    AliasCapture, Backend, Bound, CatalogAdmission, CatalogAlias, Checkpoint, ConnectionLease,
    Error, ErrorKind, MetadataRead, Outcome, ReadView, ReaderExclusion, Result, Row, Session,
    SqlScope, SqlScopes, SqlWriteModes, TransactionId, WriteAdmission, WriteMode,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use sto_core::protocol::{
    read_lease::Origin,
    reader_exclusion::{self, AliasReadAdmission, Exclusion, GateId, ReadSetAdmission, ReaderId},
    scope_set::ScopeSet,
    write_reservations::Scope,
};

type Rows = BTreeMap<(u64, Vec<u8>), Vec<u8>>;
type Changes = BTreeMap<(u64, u64, Vec<u8>), Option<Vec<u8>>>;
type Completion = Arc<Mutex<Result<Outcome>>>;
static INCARNATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct MemoryBackend(Arc<Mutex<State>>);
struct State {
    sql_tables: BTreeSet<u64>,
    incarnation: u64,
    sequence: u64,
    image: Snapshot,
    decisions: BTreeMap<TransactionId, Outcome>,
    claims: BTreeMap<(TransactionId, u64), Claim>,
    readers: reader_exclusion::Registry,
    connections: reader_exclusion::Registry,
    lose_commit_reply: bool,
    fail_reader_exclusion: bool,
    alias_validation: Result<bool>,
    alias_gets: usize,
    lose_rollback_reply: bool,
    unavailable: Vec<&'static str>,
}
#[derive(Clone, Default)]
struct Snapshot {
    rows: Arc<Rows>,
    version: u64,
}
struct Claim {
    scope: SqlScope,
    mode: WriteMode,
    gate: Option<GateId>,
    connection_gate: Option<GateId>,
}

// One model participant, with the same admission registry and lock ordering
// for snapshot capture, writer reservation and exclusion as a native owner.
fn origin(id: TransactionId) -> Origin {
    Origin {
        transaction: id,
        participant_lease: id.attempt,
        term: 0,
    }
}

fn native_scope(scope: &SqlScope) -> Scope {
    Scope::new(scope.table(), scope.prefix().to_vec()).expect("validated SQL scope")
}

struct ReaderPin {
    backend: MemoryBackend,
    owner: Origin,
    id: ReaderId,
}

impl Drop for ReaderPin {
    fn drop(&mut self) {
        let mut state = self.backend.0.lock().unwrap();
        assert!(state
            .readers
            .release_reader(self.id, self.owner, true)
            .unwrap());
    }
}

impl MemoryBackend {
    /// Select the provider's cache validation response and count actual reads.
    #[allow(dead_code, reason = "Used by SQL cursor tests.")]
    pub fn set_alias_validation(&self, response: Result<bool>) {
        self.0.lock().unwrap().alias_validation = response;
    }
    #[allow(dead_code, reason = "Used by SQL cursor tests.")]
    pub fn alias_gets(&self) -> usize {
        self.0.lock().unwrap().alias_gets
    }
    /// Test observation of live writer ownership, without changing admission.
    #[allow(dead_code, reason = "Used by backup ownership tests.")]
    pub fn active_writers(&self) -> Vec<(TransactionId, SqlScope)> {
        self.0
            .lock()
            .unwrap()
            .claims
            .iter()
            .map(|((id, _), claim)| (*id, claim.scope.clone()))
            .collect()
    }
    pub fn new(sql_tables: impl IntoIterator<Item = u64>) -> Self {
        let incarnation = INCARNATION.fetch_add(1, Ordering::Relaxed);
        let registry = || {
            let mut readers = reader_exclusion::Registry::new(
                0,
                incarnation,
                reader_exclusion::MAX_READERS,
                reader_exclusion::MAX_GATES,
            )
            .unwrap();
            readers.finish_recovery().unwrap();
            readers
        };
        Self(Arc::new(Mutex::new(State {
            sql_tables: sql_tables.into_iter().collect(),
            incarnation,
            readers: registry(),
            connections: registry(),
            sequence: 0,
            image: Snapshot::default(),
            decisions: BTreeMap::new(),
            claims: BTreeMap::new(),
            lose_commit_reply: false,
            fail_reader_exclusion: false,
            alias_validation: Ok(true),
            alias_gets: 0,
            lose_rollback_reply: false,
            unavailable: Vec::new(),
        })))
    }
    #[allow(
        dead_code,
        reason = "Fault injection is used by tests, not normal corpus execution."
    )]
    pub fn lose_next_commit_reply(&self) {
        self.0.lock().unwrap().lose_commit_reply = true;
    }
    /// Fail the next alias exclusion before granting any lock.
    #[allow(dead_code, reason = "Used by SQL precommit tests.")]
    pub fn fail_next_reader_exclusion(&self) {
        self.0.lock().unwrap().fail_reader_exclusion = true;
    }
    #[allow(dead_code, reason = "Used by SQL precommit tests.")]
    pub fn lose_next_rollback_reply(&self) {
        self.0.lock().unwrap().lose_rollback_reply = true;
    }
    /// A fixture must not count an unavailable provider contract as a SQL error.
    #[allow(dead_code, reason = "Used by the external C fixture consumer.")]
    pub fn unavailable_contracts(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().unavailable.clone()
    }
    fn unsupported(&self, message: &'static str) -> Error {
        self.0.lock().unwrap().unavailable.push(message);
        Error::unsupported(message)
    }
    fn open(&self, scopes: Option<SqlScopes>) -> Result<Box<dyn Session>> {
        let mut state = self.0.lock().unwrap();
        if scopes.as_ref().is_some_and(|scopes| {
            scopes
                .as_slice()
                .iter()
                .any(|scope| !state.sql_tables.contains(&scope.table()))
        }) {
            return Err(Error::invalid("SQL table is not configured"));
        }
        let id = state.next_id();
        Ok(Box::new(Attempt {
            backend: self.clone(),
            id,
            scopes,
            snapshot: None,
            aliases: BTreeMap::new(),
            writes: BTreeMap::new(),
            completion: Arc::new(Mutex::new(Err(Error::new(
                ErrorKind::Busy,
                "attempt is pending",
            )))),
            base_view: None,
            base_readers: Vec::new(),
            base_connection: None,
            finished: false,
            legacy_read: false,
        }))
    }
}
impl State {
    fn next_id(&mut self) -> TransactionId {
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("model identity capacity");
        TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: self.incarnation,
            attempt: self.sequence,
        }
    }
}
impl Backend for MemoryBackend {
    fn checkpoint_sql(&self, _: SqlScope) -> Result<Vec<Checkpoint>> {
        Err(self.unsupported("SQL recovery checkpoints are unsupported"))
    }
    fn begin(&self) -> Result<Box<dyn Session>> {
        self.open(None)
    }
    fn begin_sql(&self, table: u64) -> Result<Box<dyn Session>> {
        self.begin_sql_scoped(SqlScope::new(table, vec![])?)
    }
    fn begin_sql_scoped(&self, scope: SqlScope) -> Result<Box<dyn Session>> {
        self.open(Some(scope.into()))
    }
    fn begin_sql_scopes(&self, scopes: SqlScopes) -> Result<Box<dyn Session>> {
        self.open(Some(scopes))
    }
    fn read_sql_metadata(&self, scope: SqlScope, key: &[u8]) -> Result<MetadataRead> {
        check_point(&scope, scope.table(), key)?;
        let mut state = self.0.lock().unwrap();
        if !state.sql_tables.contains(&scope.table()) {
            return Err(Error::invalid("SQL table is not configured"));
        }
        // One atomic read and decision under the same model lock.
        let transaction = state.next_id();
        let value = state
            .image
            .rows
            .get(&(scope.table(), key.to_vec()))
            .cloned();
        state.decisions.insert(transaction, Outcome::Commit);
        Ok(MetadataRead { transaction, value })
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        self.0
            .lock()
            .unwrap()
            .decisions
            .get(&id)
            .copied()
            .ok_or_else(|| {
                Error::new(ErrorKind::UnknownCommit, "model decision is unknown")
                    .with_transaction(id)
            })
    }
}

struct Alias {
    handle: CatalogAlias,
    reader: Arc<ReaderPin>,
    source: Option<Arc<ReaderPin>>,
    snapshot: Snapshot,
    successor: Option<Snapshot>,
    view: Option<Arc<View>>,
    connection: Arc<Membership>,
    bound_connection: Option<Arc<dyn ConnectionLease>>,
}
struct Attempt {
    backend: MemoryBackend,
    id: TransactionId,
    scopes: Option<SqlScopes>,
    snapshot: Option<Snapshot>,
    aliases: BTreeMap<u64, Alias>,
    writes: Changes,
    completion: Completion,
    base_view: Option<Arc<View>>,
    base_readers: Vec<Arc<ReaderPin>>,
    base_connection: Option<Arc<Membership>>,
    finished: bool,
    legacy_read: bool,
}
impl Attempt {
    fn snapshot(&self) -> Result<&Snapshot> {
        self.snapshot
            .as_ref()
            .ok_or_else(|| Error::invalid("capture must precede data access"))
    }
    fn point(&self, table: u64, key: &[u8]) -> Result<()> {
        self.snapshot()?;
        if let Some(scopes) = &self.scopes {
            let scope = scopes
                .as_slice()
                .iter()
                .find(|scope| scope.table() == table && key.starts_with(scope.prefix()))
                .ok_or_else(|| Error::invalid("point is outside SQL scopes"))?;
            check_point(scope, table, key)
        } else if self.backend.0.lock().unwrap().sql_tables.contains(&table) {
            Err(Error::invalid("ordinary KV cannot access SQL tables"))
        } else {
            check_key(key)
        }
    }
    fn alias(&self, handle: &CatalogAlias) -> Result<&Alias> {
        self.aliases
            .get(&handle.serial())
            .filter(|alias| alias.handle == *handle)
            .ok_or_else(|| Error::invalid("alias was not captured by this attempt"))
    }
    fn add_alias(&mut self, scope: SqlScope, inherited: Option<&View>) -> Result<AliasCapture> {
        self.snapshot()?;
        if self
            .scopes
            .as_ref()
            .is_none_or(|scopes| !scopes.as_slice().contains(&scope))
        {
            return Err(Error::invalid("alias requires an exact authorized scope"));
        }
        if self.aliases.len() >= sto_core::protocol::catalog_view::MAX_VIEWS {
            return Ok(AliasCapture::Capacity);
        }
        let handle = CatalogAlias::new(self.id, self.aliases.len() as u64 + 1, scope)?;
        let mut state = self.backend.0.lock().unwrap();
        let owner = origin(self.id);
        let id = match state
            .readers
            .acquire_alias_reader(owner, handle.serial(), native_scope(handle.scope()), true)
            .expect("valid model alias identity")
        {
            AliasReadAdmission::Blocked => return Ok(AliasCapture::Blocked),
            AliasReadAdmission::Capacity => return Ok(AliasCapture::Capacity),
            AliasReadAdmission::Granted(reader) => reader.id,
        };
        // Idle membership can outlive the data snapshot. Refusal in the
        // second registry must leave neither a partial pin nor an alias.
        let membership = match state
            .connections
            .acquire_alias_reader(owner, handle.serial(), native_scope(handle.scope()), true)
            .expect("valid model alias membership")
        {
            AliasReadAdmission::Granted(member) => member.id,
            refusal => {
                assert!(state.readers.release_reader(id, owner, true).unwrap());
                return Ok(if refusal == AliasReadAdmission::Blocked {
                    AliasCapture::Blocked
                } else {
                    AliasCapture::Capacity
                });
            }
        };
        let snapshot = inherited.map_or_else(|| state.image.clone(), |v| v.snapshot.clone());
        let successor = inherited.and_then(|v| v.successor.lock().unwrap().clone());
        drop(state);
        self.aliases.insert(
            handle.serial(),
            Alias {
                handle: handle.clone(),
                reader: Arc::new(ReaderPin {
                    backend: self.backend.clone(),
                    owner,
                    id,
                }),
                source: inherited.map(|v| v.readers[0].clone()),
                snapshot,
                successor,
                view: None,
                connection: Arc::new(Membership {
                    backend: self.backend.clone(),
                    owner,
                    id: membership,
                    scope: handle.scope().clone(),
                    completion: self.completion.clone(),
                }),
                bound_connection: None,
            },
        );
        Ok(AliasCapture::Ready(handle))
    }
    fn read(&self, serial: u64, snapshot: &Snapshot, table: u64, key: &[u8]) -> Option<Vec<u8>> {
        self.writes
            .get(&(serial, table, key.to_vec()))
            .cloned()
            .unwrap_or_else(|| snapshot.rows.get(&(table, key.to_vec())).cloned())
    }
    fn admit(&mut self, serial: u64, scope: SqlScope, mode: WriteMode) -> Result<WriteAdmission> {
        let snapshot = if serial == 0 {
            self.snapshot()?
        } else {
            let alias = &self.aliases[&serial];
            alias.successor.as_ref().unwrap_or(&alias.snapshot)
        };
        let mut state = self.backend.0.lock().unwrap();
        if let Some(prior) = state.claims.get(&(self.id, serial)) {
            if prior.mode == mode || prior.mode == WriteMode::Reserved {
                return Ok(WriteAdmission::Admitted);
            }
        }
        if snapshot.version != state.image.version {
            return Ok(WriteAdmission::SnapshotChanged);
        }
        if state.claims.iter().any(|(owner, claim)| {
            *owner != (self.id, serial)
                && overlaps(&claim.scope, &scope)
                && (owner.0 == self.id
                    || claim.mode == WriteMode::Reserved
                    || mode == WriteMode::Reserved)
        }) {
            return Ok(WriteAdmission::WriterBusy);
        }
        state.claims.insert(
            (self.id, serial),
            Claim {
                scope,
                mode,
                gate: None,
                connection_gate: None,
            },
        );
        if serial != 0 {
            let alias = self.aliases.get_mut(&serial).unwrap();
            if let Some(successor) = alias.successor.take() {
                alias.snapshot = successor;
            }
        }
        Ok(WriteAdmission::Admitted)
    }
    fn write(&mut self, serial: u64, table: u64, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        if value.is_some_and(|value| value.len() > sto_core::limits::MAX_VALUE) {
            return Err(Error::invalid("model value exceeds KV limit"));
        }
        let admitted = if serial == 0 {
            self.point(table, key)?;
            self.admit_write_mode(WriteMode::Shared)?
        } else {
            let handle = self.aliases[&serial].handle.clone();
            check_point(handle.scope(), table, key)?;
            self.admit_alias_write(&handle, WriteMode::Shared)?
        };
        admission_result(admitted)?;
        self.writes
            .insert((serial, table, key.to_vec()), value.map(<[u8]>::to_vec));
        Ok(())
    }
    fn finish(&mut self, commit: bool) -> Result<()> {
        let mut state = self.backend.0.lock().unwrap();
        let pending = commit
            && state.claims.iter().any(|((id, _), claim)| {
                *id == self.id
                    && (claim.gate.is_some_and(|gate| {
                        !state.readers.state(gate, origin(self.id)).unwrap().granted
                    }) || claim.connection_gate.is_some_and(|gate| {
                        !state
                            .connections
                            .state(gate, origin(self.id))
                            .unwrap()
                            .granted
                    }))
            });
        let conflict = commit
            && !self.writes.is_empty()
            && ((self.legacy_read || self.writes.keys().any(|(serial, _, _)| *serial == 0))
                && self.snapshot.as_ref().unwrap().version != state.image.version
                || self
                    .aliases
                    .values()
                    .any(|alias| alias.snapshot.version != state.image.version));
        let outcome = if commit && !conflict && !pending {
            Outcome::Commit
        } else {
            Outcome::Abort
        };
        let before = state.image.version;
        if outcome == Outcome::Commit && !self.writes.is_empty() {
            let rows = Arc::make_mut(&mut state.image.rows);
            for ((_, table, key), value) in &self.writes {
                match value {
                    Some(value) => {
                        rows.insert((*table, key.clone()), value.clone());
                    }
                    None => {
                        rows.remove(&(*table, key.clone()));
                    }
                }
            }
            state.image.version += 1;
        }
        state.decisions.insert(self.id, outcome);
        // Release gates only after the decision and effects are installed.
        // A lost reply must not leave an otherwise completed writer pending.
        let State {
            claims,
            readers,
            connections,
            ..
        } = &mut *state;
        claims.retain(|(id, _), claim| {
            if *id != self.id {
                return true;
            }
            if let Some(gate) = claim.connection_gate {
                assert!(connections.finish(gate, origin(*id), true).unwrap());
            }
            if let Some(gate) = claim.gate {
                assert!(readers.finish(gate, origin(*id), true).unwrap());
            }
            false
        });
        self.finished = true;
        let lost = if outcome == Outcome::Commit && std::mem::take(&mut state.lose_commit_reply) {
            Some("injected lost commit reply")
        } else if !commit && std::mem::take(&mut state.lose_rollback_reply) {
            Some("injected lost rollback reply")
        } else {
            None
        };
        let completed = if let Some(message) = lost {
            Err(Error::new(ErrorKind::UnknownCommit, message).with_transaction(self.id))
        } else {
            Ok(outcome)
        };
        *self.completion.lock().unwrap() = completed.clone();
        for (serial, view) in self.base_view.iter().map(|view| (0, view)).chain(
            self.aliases
                .iter()
                .filter_map(|(serial, alias)| alias.view.as_ref().map(|view| (*serial, view))),
        ) {
            // A read-only continuation retains the earlier transaction's own
            // committed effects for a later writer, while its exposed base
            // still excludes those effects for the staging overlay.
            let mut snapshot = view
                .successor
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| view.snapshot.clone());
            if outcome == Outcome::Commit {
                let rows = Arc::make_mut(&mut snapshot.rows);
                for ((target, table, key), value) in &self.writes {
                    if *target != serial {
                        continue;
                    }
                    match value {
                        Some(value) => {
                            rows.insert((*table, key.clone()), value.clone());
                        }
                        None => {
                            rows.remove(&(*table, key.clone()));
                        }
                    }
                }
            }
            if snapshot.version == before {
                snapshot.version = state.image.version;
            }
            *view.successor.lock().unwrap() = Some(snapshot);
        }
        completed?;
        if pending {
            Err(Error::new(ErrorKind::Busy, "reader exclusion is pending")
                .with_transaction(self.id))
        } else if conflict {
            Err(Error::new(ErrorKind::Busy, "model write validation failed")
                .with_transaction(self.id))
        } else {
            Ok(())
        }
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish(false);
        }
    }
}

fn capture_scopes(
    backend: &MemoryBackend,
    state: &mut State,
    id: TransactionId,
    scopes: &SqlScopes,
    pins: &mut Vec<Arc<ReaderPin>>,
) -> CatalogAdmission {
    let scopes = ScopeSet::new(scopes.as_slice().iter().map(native_scope).collect())
        .expect("validated SQL scope set");
    let owner = origin(id);
    match state
        .readers
        .acquire_readers(owner, &scopes, true)
        .expect("valid model reader identity")
    {
        ReadSetAdmission::Granted(readers) => {
            for reader in readers.into_iter().filter(|r| r.newly_acquired) {
                pins.push(Arc::new(ReaderPin {
                    backend: backend.clone(),
                    owner,
                    id: reader.id,
                }));
            }
            CatalogAdmission::Admitted
        }
        ReadSetAdmission::Blocked => CatalogAdmission::Blocked,
        ReadSetAdmission::Capacity => CatalogAdmission::Capacity,
    }
}

fn request_exclusion(
    registry: &mut reader_exclusion::Registry,
    held: &mut Option<GateId>,
    handle: &CatalogAlias,
    source: Option<reader_exclusion::Source>,
) -> Result<ReaderExclusion> {
    match registry
        .request_alias(
            origin(handle.transaction_id()),
            handle.serial(),
            native_scope(handle.scope()),
            source,
            true,
            true,
        )
        .map_err(|err| Error::invalid(err.to_string()).with_transaction(handle.transaction_id()))?
    {
        Exclusion::Granted(gate) => {
            *held = Some(gate);
            Ok(ReaderExclusion::Granted)
        }
        Exclusion::Pending(gate) => {
            *held = Some(gate);
            Ok(ReaderExclusion::Pending)
        }
        Exclusion::Blocked => Err(Error::new(ErrorKind::Busy, "competing exclusion")
            .with_transaction(handle.transaction_id())),
        Exclusion::Capacity => Ok(ReaderExclusion::Capacity),
    }
}

impl Session for Attempt {
    fn track_catalog_publication(
        &mut self,
        handle: &CatalogAlias,
    ) -> Result<Option<Arc<dyn mako_kv::CatalogPublication>>> {
        if self.alias(handle)?.successor.is_some() {
            return Ok(None);
        }
        let base = self.catalog_snapshot(handle)?;
        self.export_catalog_alias(handle)?;
        Ok(Some(Arc::new(Publication {
            base,
            view: self.aliases[&handle.serial()]
                .view
                .as_ref()
                .unwrap()
                .clone(),
        })))
    }
    fn set_read_snapshot(&mut self, _: sto_core::protocol::wire::ReadSnapshot) -> Result<()> {
        Err(self.backend.unsupported("historical reads are unsupported"))
    }
    fn admit_catalog_writes(&mut self, modes: SqlWriteModes) -> Result<WriteAdmission> {
        if let (Some(scopes), [(scope, mode)]) = (self.sql_scopes(), modes.as_slice()) {
            if scopes.as_slice() == [scope.clone()] {
                return self.admit_write_mode(*mode);
            }
        }
        Err(self
            .backend
            .unsupported("catalog writer admission is unsupported"))
    }
    fn exclude_readers(&mut self) -> Result<ReaderExclusion> {
        Err(self
            .backend
            .unsupported("scoped reader exclusion is unsupported"))
    }
    fn exclude_catalog_readers(&mut self, _: SqlScope) -> Result<ReaderExclusion> {
        self.exclude_readers()
    }
    fn exclude_alias_readers(&mut self, handle: &CatalogAlias) -> Result<ReaderExclusion> {
        let alias = self.alias(handle)?;
        let mut state = self.backend.0.lock().unwrap();
        let State {
            readers,
            claims,
            fail_reader_exclusion,
            ..
        } = &mut *state;
        let claim = claims
            .get_mut(&(self.id, handle.serial()))
            .filter(|claim| claim.mode == WriteMode::Reserved)
            .ok_or_else(|| {
                Error::invalid("alias exclusion requires its Reserved writer")
                    .with_transaction(self.id)
            })?;
        if std::mem::take(fail_reader_exclusion) {
            return Err(
                Error::new(ErrorKind::IOError, "injected reader exclusion failure")
                    .with_transaction(self.id),
            );
        }
        let scope = native_scope(handle.scope());
        // Inheritance verifies the exact source backend, scope and completed
        // outcome. Keep its pin alive across retries, even after caller drop.
        let source = alias.source.as_ref().map(|pin| {
            readers
                .completed_source(pin.id, pin.owner, &scope, true, true)
                .expect("retained completed model reader")
        });
        request_exclusion(readers, &mut claim.gate, handle, source)
    }
    fn exclude_connections(&mut self) -> Result<ReaderExclusion> {
        Err(self
            .backend
            .unsupported("connection exclusion is unsupported"))
    }
    fn exclude_catalog_connections(&mut self, _: SqlScope) -> Result<ReaderExclusion> {
        self.exclude_connections()
    }
    fn exclude_alias_connections(&mut self, handle: &CatalogAlias) -> Result<ReaderExclusion> {
        let alias = self.alias(handle)?;
        let mut state = self.backend.0.lock().unwrap();
        let State {
            claims,
            readers,
            connections,
            ..
        } = &mut *state;
        let claim = claims
            .get_mut(&(self.id, handle.serial()))
            .filter(|claim| claim.mode == WriteMode::Reserved)
            .ok_or_else(|| {
                Error::invalid("alias connection exclusion requires its Reserved writer")
                    .with_transaction(self.id)
            })?;
        let gate = claim
            .gate
            .ok_or_else(|| Error::invalid("reader exclusion required").with_transaction(self.id))?;
        if !readers.state(gate, origin(self.id)).unwrap().granted {
            return Err(Error::new(ErrorKind::Busy, "reader exclusion is pending")
                .with_transaction(self.id));
        }
        let scope = native_scope(handle.scope());
        let source = alias.bound_connection.as_ref().map(|source| {
            let member = (source.as_ref() as &dyn std::any::Any)
                .downcast_ref::<Membership>()
                .expect("validated model membership");
            connections
                .completed_source(member.id, member.owner, &scope, true, true)
                .expect("retained completed model membership")
        });
        request_exclusion(connections, &mut claim.connection_gate, handle, source)
    }
    fn id(&self) -> TransactionId {
        self.id
    }
    fn sql_scope(&self) -> Option<SqlScope> {
        self.scopes
            .as_ref()
            .and_then(|scopes| match scopes.as_slice() {
                [scope] => Some(scope.clone()),
                _ => None,
            })
    }
    fn sql_scopes(&self) -> Option<SqlScopes> {
        self.scopes.clone()
    }
    fn capture_read_view(&mut self) -> Result<()> {
        if self.snapshot.is_none() {
            let mut state = self.backend.0.lock().unwrap();
            if let Some(scopes) = &self.scopes {
                let result = capture_scopes(
                    &self.backend,
                    &mut state,
                    self.id,
                    scopes,
                    &mut self.base_readers,
                );
                if result != CatalogAdmission::Admitted {
                    // Match native scoped capture. Only a blocked reader is
                    // eligible for a journal busy callback.
                    let kind = if result == CatalogAdmission::Blocked {
                        ErrorKind::Busy
                    } else {
                        ErrorKind::InvalidArgument
                    };
                    return Err(
                        Error::new(kind, "SQL read view unavailable").with_transaction(self.id)
                    );
                }
            }
            self.snapshot = Some(state.image.clone());
        }
        Ok(())
    }
    fn read_view_is_current(&mut self) -> Result<bool> {
        Ok(self.snapshot()?.version == self.backend.0.lock().unwrap().image.version)
    }
    fn admit_write_mode(&mut self, mode: WriteMode) -> Result<WriteAdmission> {
        if let Some(scope) = self.sql_scope() {
            self.admit(0, scope, mode)
        } else if self.scopes.is_some() {
            Err(self
                .backend
                .unsupported("legacy multi-catalog write admission"))
        } else if mode == WriteMode::Reserved {
            Err(self.backend.unsupported("unscoped reservation"))
        } else {
            self.read_view_is_current().map(|current| {
                if current {
                    WriteAdmission::Admitted
                } else {
                    WriteAdmission::SnapshotChanged
                }
            })
        }
    }
    fn extend_catalog_scopes(&mut self, desired: SqlScopes) -> Result<CatalogAdmission> {
        let previous = self
            .scopes
            .as_ref()
            .ok_or_else(|| Error::invalid("ordinary session has no SQL scopes"))?;
        let mut state = self.backend.0.lock().unwrap();
        if previous
            .as_slice()
            .iter()
            .any(|scope| !desired.as_slice().contains(scope))
            || desired
                .as_slice()
                .iter()
                .any(|scope| !state.sql_tables.contains(&scope.table()))
        {
            return Err(Error::invalid("invalid SQL scope extension"));
        }
        if self.snapshot.is_some() {
            let admission = capture_scopes(
                &self.backend,
                &mut state,
                self.id,
                &desired,
                &mut self.base_readers,
            );
            if admission != CatalogAdmission::Admitted {
                return Ok(admission);
            }
        }
        self.scopes = Some(desired);
        Ok(CatalogAdmission::Admitted)
    }
    fn capture_catalog_alias(&mut self, scope: SqlScope) -> Result<AliasCapture> {
        self.add_alias(scope, None)
    }
    fn inherit_catalog_alias(
        &mut self,
        scope: SqlScope,
        source: Arc<dyn ReadView>,
    ) -> Result<AliasCapture> {
        source.check()?;
        let view = (source.as_ref() as &dyn std::any::Any)
            .downcast_ref::<View>()
            .ok_or_else(|| Error::invalid("foreign model reader type"))?;
        if !Arc::ptr_eq(&self.backend.0, &view.backend.0)
            || view.scopes.as_slice() != [scope.clone()]
        {
            return Err(Error::invalid("reader belongs to another backend or scope"));
        }
        self.add_alias(scope, Some(view))
    }
    fn validate_catalog_alias(&mut self, alias: &CatalogAlias) -> Result<bool> {
        self.alias(alias)?;
        self.backend.0.lock().unwrap().alias_validation.clone()
    }
    fn catalog_snapshot(&mut self, handle: &CatalogAlias) -> Result<mako_kv::CatalogSnapshot> {
        let alias = self.alias(handle)?;
        mako_kv::CatalogSnapshot::new(
            handle.scope().clone(),
            vec![(
                0,
                self.backend.0.lock().unwrap().incarnation,
                1,
                alias.snapshot.version,
            )],
        )
    }
    fn admit_alias_write(
        &mut self,
        handle: &CatalogAlias,
        mode: WriteMode,
    ) -> Result<WriteAdmission> {
        self.alias(handle)?;
        self.admit(handle.serial(), handle.scope().clone(), mode)
    }
    fn get_alias(&mut self, handle: &CatalogAlias, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let alias = self.alias(handle)?;
        check_point(handle.scope(), handle.scope().table(), key)?;
        self.backend.0.lock().unwrap().alias_gets += 1;
        Ok(self.read(
            handle.serial(),
            &alias.snapshot,
            handle.scope().table(),
            key,
        ))
    }
    fn put_alias(&mut self, alias: &CatalogAlias, key: &[u8], value: &[u8]) -> Result<()> {
        self.alias(alias)?;
        self.write(alias.serial(), alias.scope().table(), key, Some(value))
    }
    fn delete_alias(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<()> {
        self.alias(alias)?;
        self.write(alias.serial(), alias.scope().table(), key, None)
    }
    fn scan_alias_page(
        &mut self,
        handle: &CatalogAlias,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        let alias = self.alias(handle)?;
        check_range(handle.scope(), handle.scope().table(), &lower, &upper)?;
        scan(
            &alias.snapshot,
            &self.writes,
            (handle.serial(), handle.scope().table()),
            lower,
            upper,
            reverse,
            1,
        )
    }
    fn export_catalog_alias(&mut self, handle: &CatalogAlias) -> Result<Arc<dyn ReadView>> {
        self.alias(handle)?;
        if self
            .writes
            .keys()
            .any(|(serial, _, _)| *serial == handle.serial())
        {
            return Err(Error::invalid("export must precede native writes"));
        }
        let alias = self.aliases.get_mut(&handle.serial()).unwrap();
        Ok(alias
            .view
            .get_or_insert_with(|| {
                Arc::new(View {
                    backend: self.backend.clone(),
                    readers: vec![alias.reader.clone()],
                    snapshot: alias.snapshot.clone(),
                    scopes: handle.scope().clone().into(),
                    completion: self.completion.clone(),
                    successor: Mutex::new(alias.successor.clone()),
                })
            })
            .clone())
    }
    fn export_read_view(&mut self) -> Result<Arc<dyn ReadView>> {
        if !self.writes.is_empty() {
            return Err(Error::invalid("export must precede native writes"));
        }
        let scopes = self
            .scopes
            .clone()
            .ok_or_else(|| self.backend.unsupported("unscoped model retained views"))?;
        let snapshot = self.snapshot()?.clone();
        Ok(self
            .base_view
            .get_or_insert_with(|| {
                Arc::new(View {
                    backend: self.backend.clone(),
                    readers: self.base_readers.clone(),
                    snapshot,
                    scopes,
                    completion: self.completion.clone(),
                    successor: Mutex::new(None),
                })
            })
            .clone())
    }
    fn export_alias_connection(
        &mut self,
        handle: &CatalogAlias,
    ) -> Result<Arc<dyn ConnectionLease>> {
        self.alias(handle)?;
        if !self.writes.is_empty() {
            return Err(Error::invalid(
                "membership export must precede native writes",
            ));
        }
        Ok(self.aliases[&handle.serial()].connection.clone())
    }
    fn export_connection(&mut self) -> Result<Arc<dyn ConnectionLease>> {
        self.snapshot()?;
        if !self.writes.is_empty() {
            return Err(Error::invalid(
                "membership export must precede native writes",
            ));
        }
        let scope = self
            .sql_scope()
            .ok_or_else(|| self.backend.unsupported("membership requires one scope"))?;
        if let Some(member) = &self.base_connection {
            return Ok(member.clone());
        }
        let owner = origin(self.id);
        let id = match self
            .backend
            .0
            .lock()
            .unwrap()
            .connections
            .acquire_reader(owner, native_scope(&scope), true)
            .expect("valid model base membership")
        {
            reader_exclusion::ReadAdmission::Granted(id) => id,
            _ => {
                return Err(
                    Error::new(ErrorKind::TryAgain, "SQL membership unavailable")
                        .with_transaction(self.id),
                )
            }
        };
        let member = Arc::new(Membership {
            backend: self.backend.clone(),
            owner,
            id,
            scope,
            completion: self.completion.clone(),
        });
        self.base_connection = Some(member.clone());
        Ok(member)
    }
    fn bind_alias_connection(
        &mut self,
        handle: &CatalogAlias,
        source: Arc<dyn ConnectionLease>,
    ) -> Result<()> {
        if let Some(prior) = &self.alias(handle)?.bound_connection {
            return if Arc::ptr_eq(prior, &source) {
                Ok(())
            } else {
                Err(Error::invalid("alias connection source changed").with_transaction(self.id))
            };
        }
        source.check()?;
        let membership = (source.as_ref() as &dyn std::any::Any)
            .downcast_ref::<Membership>()
            .ok_or_else(|| Error::invalid("foreign model membership type"))?;
        if !Arc::ptr_eq(&self.backend.0, &membership.backend.0)
            || membership.scope != *handle.scope()
            || self
                .backend
                .0
                .lock()
                .unwrap()
                .claims
                .contains_key(&(self.id, handle.serial()))
        {
            return Err(Error::invalid(
                "membership requires same backend/scope and precedes writer admission",
            ));
        }
        self.aliases
            .get_mut(&handle.serial())
            .unwrap()
            .bound_connection = Some(source);
        Ok(())
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.point(table, key)?;
        self.legacy_read = true;
        Ok(self.read(0, self.snapshot()?, table, key))
    }
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.write(0, table, key, Some(value))
    }
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.write(0, table, key, None)
    }
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        if let Some(scopes) = &self.scopes {
            check_scoped_range(scopes, table, &lower, &upper)?;
        } else if self.backend.0.lock().unwrap().sql_tables.contains(&table) {
            return Err(Error::invalid("ordinary KV cannot scan SQL tables"));
        }
        self.legacy_read = true;
        scan(
            self.snapshot()?,
            &self.writes,
            (0, table),
            lower,
            upper,
            reverse,
            limit,
        )
    }
    fn commit(mut self: Box<Self>) -> Result<()> {
        self.finish(true)
    }
    fn rollback(mut self: Box<Self>) -> Result<()> {
        self.finish(false)
    }
}

// Base and alias exports hold the same reader beyond transaction completion.
// Membership alone never owns a reader.
struct View {
    backend: MemoryBackend,
    readers: Vec<Arc<ReaderPin>>,
    snapshot: Snapshot,
    scopes: SqlScopes,
    completion: Completion,
    successor: Mutex<Option<Snapshot>>,
}
struct Publication {
    base: mako_kv::CatalogSnapshot,
    view: Arc<View>,
}
impl mako_kv::CatalogPublication for Publication {
    fn base(&self) -> &mako_kv::CatalogSnapshot {
        &self.base
    }
    fn committed(&self) -> Result<Option<mako_kv::CatalogSnapshot>> {
        if self.view.outcome()? != Outcome::Commit {
            return Ok(None);
        }
        let state = self.view.backend.0.lock().unwrap();
        let successor = self.view.successor.lock().unwrap();
        let Some(successor) = successor.as_ref() else {
            return Ok(None);
        };
        if successor.version != state.image.version {
            return Ok(None);
        }
        let [scope] = self.view.scopes.as_slice() else {
            return Err(Error::invalid("publication requires exactly one catalog"));
        };
        mako_kv::CatalogSnapshot::new(
            scope.clone(),
            vec![(0, state.incarnation, 1, successor.version)],
        )
        .map(Some)
    }
}
impl ReadView for View {
    fn begin_successor(&self) -> Result<Box<dyn Session>> {
        Err(self
            .backend
            .unsupported("completed-reader write upgrades are unsupported"))
    }
    fn begin_successor_mode(&self, mode: WriteMode) -> Result<Box<dyn Session>> {
        match mode {
            WriteMode::Shared => self.begin_successor(),
            WriteMode::Reserved => Err(self
                .backend
                .unsupported("reserved successors are unsupported")),
        }
    }
    fn begin_successor_catalogs(&self, _: SqlWriteModes) -> Result<Box<dyn Session>> {
        Err(self
            .backend
            .unsupported("catalog writer successors are unsupported"))
    }
    fn check(&self) -> Result<()> {
        self.completion.lock().unwrap().clone().map(|_| ())
    }
    fn outcome(&self) -> Result<Outcome> {
        self.completion.lock().unwrap().clone()
    }
    fn begin_alias_session(&self) -> Result<Box<dyn Session>> {
        self.check()?;
        self.backend.begin_sql_scopes(self.scopes.clone())
    }
    fn get(&self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.check()?;
        let scope = self
            .scopes
            .as_slice()
            .iter()
            .find(|scope| check_point(scope, table, key).is_ok())
            .ok_or_else(|| Error::invalid("point is outside exported scopes"))?;
        check_point(scope, table, key)?;
        Ok(self.snapshot.rows.get(&(table, key.to_vec())).cloned())
    }
    fn scan(
        &self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.check()?;
        check_scoped_range(&self.scopes, table, &lower, &upper)?;
        scan(
            &self.snapshot,
            &Changes::new(),
            (0, table),
            lower,
            upper,
            reverse,
            limit,
        )
    }
}
struct Membership {
    backend: MemoryBackend,
    owner: Origin,
    id: ReaderId,
    scope: SqlScope,
    completion: Completion,
}
impl Drop for Membership {
    fn drop(&mut self) {
        let mut state = self.backend.0.lock().unwrap();
        assert!(state
            .connections
            .release_reader(self.id, self.owner, true)
            .unwrap());
    }
}
impl ConnectionLease for Membership {
    fn check(&self) -> Result<()> {
        self.completion.lock().unwrap().clone().map(|_| ())
    }
    fn outcome(&self) -> Result<Outcome> {
        self.completion.lock().unwrap().clone()
    }
    fn begin_session(&self) -> Result<Box<dyn Session>> {
        self.check()?;
        self.backend.begin_sql_scoped(self.scope.clone())
    }
}

fn overlaps(left: &SqlScope, right: &SqlScope) -> bool {
    left.table() == right.table()
        && (left.prefix().starts_with(right.prefix()) || right.prefix().starts_with(left.prefix()))
}
fn check_key(key: &[u8]) -> Result<()> {
    if key.len() > sto_core::limits::MAX_KEY {
        Err(Error::invalid("key exceeds KV limit"))
    } else {
        Ok(())
    }
}
fn check_point(scope: &SqlScope, table: u64, key: &[u8]) -> Result<()> {
    check_key(key)?;
    if scope.table() != table || !key.starts_with(scope.prefix()) {
        Err(Error::invalid("point is outside scope"))
    } else {
        Ok(())
    }
}
fn check_range(scope: &SqlScope, table: u64, lower: &Bound, upper: &Bound) -> Result<()> {
    let mut end = scope.prefix().to_vec();
    while end.last() == Some(&255) {
        end.pop();
    }
    let end = if let Some(last) = end.last_mut() {
        *last += 1;
        Some(end)
    } else {
        None
    };
    let low = match lower {
        Bound::Unbounded => scope.prefix().is_empty(),
        Bound::Included(key) | Bound::Excluded(key) => check_point(scope, table, key).is_ok(),
    };
    let high = match upper {
        Bound::Unbounded => end.is_none(),
        Bound::Included(key) => check_point(scope, table, key).is_ok(),
        Bound::Excluded(key) => check_point(scope, table, key).is_ok() || end.as_ref() == Some(key),
    };
    if scope.table() != table || !low || !high {
        Err(Error::invalid("range is outside scope"))
    } else {
        Ok(())
    }
}
fn check_scoped_range(scopes: &SqlScopes, table: u64, lower: &Bound, upper: &Bound) -> Result<()> {
    if scopes
        .as_slice()
        .iter()
        .any(|scope| check_range(scope, table, lower, upper).is_ok())
    {
        Ok(())
    } else {
        Err(Error::invalid("range must lie within one exported scope"))
    }
}
fn admission_result(admission: WriteAdmission) -> Result<()> {
    match admission {
        WriteAdmission::Admitted => Ok(()),
        WriteAdmission::SnapshotChanged => {
            Err(Error::new(ErrorKind::Busy, "model snapshot is stale"))
        }
        _ => Err(Error::new(ErrorKind::TryAgain, "model writer is occupied")),
    }
}
fn scan(
    snapshot: &Snapshot,
    changes: &Changes,
    target: (u64, u64),
    lower: Bound,
    upper: Bound,
    reverse: bool,
    limit: usize,
) -> Result<Vec<Row>> {
    let (serial, table) = target;
    if !(1..=4096).contains(&limit) {
        return Err(Error::invalid("scan limit is outside 1..=4096"));
    }
    // The staged adapter requests one base row per page. Borrow the immutable
    // image and seek directly to the bounds instead of copying every table
    // and scanning from the beginning on each continuation.
    use std::ops::Bound as RangeBound;
    let lower = match lower {
        Bound::Unbounded => RangeBound::Included((table, Vec::new())),
        Bound::Included(key) => RangeBound::Included((table, key)),
        Bound::Excluded(key) => RangeBound::Excluded((table, key)),
    };
    let upper = match upper {
        Bound::Unbounded => table.checked_add(1).map_or(RangeBound::Unbounded, |next| {
            RangeBound::Excluded((next, Vec::new()))
        }),
        Bound::Included(key) => RangeBound::Included((table, key)),
        Bound::Excluded(key) => RangeBound::Excluded((table, key)),
    };
    // Inverted and doubly excluded equal bounds were empty in the model.
    // BTreeMap::range would panic on those inputs.
    match (&lower, &upper) {
        (RangeBound::Excluded(lo), RangeBound::Excluded(hi)) if lo == hi => return Ok(Vec::new()),
        (
            RangeBound::Included(lo) | RangeBound::Excluded(lo),
            RangeBound::Included(hi) | RangeBound::Excluded(hi),
        ) if lo > hi => return Ok(Vec::new()),
        _ => {}
    }
    let mut rows = std::borrow::Cow::Borrowed(snapshot.rows.as_ref());
    for ((target, changed_table, key), value) in changes {
        if *target != serial || *changed_table != table {
            continue;
        }
        match value {
            Some(value) => {
                rows.to_mut().insert((table, key.clone()), value.clone());
            }
            None => {
                rows.to_mut().remove(&(table, key.clone()));
            }
        }
    }
    let range = rows.range((lower, upper));
    let iter: Box<dyn Iterator<Item = _>> = if reverse {
        Box::new(range.rev())
    } else {
        Box::new(range)
    };
    let mut bytes = 0;
    Ok(iter
        .take(limit)
        .take_while(|((_, key), value)| {
            bytes += key.len() + value.len() + 32;
            bytes <= sto_core::limits::MAX_MESSAGE_BYTES
        })
        .map(|((_, key), value)| Row {
            key: key.clone(),
            value: value.clone(),
            commit_time: sto_core::clock::distributed::CommitTime::new(
                sto_core::clock::MakoTimestamp::new((1 << 48) + snapshot.version, 0, 1).unwrap(),
                sto_core::clock::distributed::DistributedTerm::new(1).unwrap(),
            ),
        })
        .collect())
}
