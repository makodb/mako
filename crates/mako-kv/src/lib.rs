//! Shared client transactions over Mako's distributed coordinator.
//!
//! This contract preserves the existing Rocks adapter's OCC behavior. Reads
//! record dependencies; commit performs global write-lock acquisition, read
//! validation and durable 2PC. It does not yet promise an opaque snapshot before
//! commit by default. Explicit retained views capture all configured owners
//! before returning data and keep their original snapshots through completion.
#![forbid(unsafe_code)]

mod error;
mod error_kind;
mod catalog_alias;
pub use catalog_alias::{AliasCapture, CatalogAlias, CatalogPublication, CatalogSnapshot};
mod replication;
pub use replication::{MembershipChange, ReplicaPeer, ReplicaStatus, ReplicationOptions};
pub mod queued;
#[cfg(feature = "rocksdb-engine")]
pub mod runtime;
mod scope;
mod write_modes;
pub mod staged;

pub use error::{Error, Result};
pub use error_kind::ErrorKind;
pub use scope::{SqlScope, SqlScopes};
pub use sto_core::protocol::journal::{Outcome, TransactionId};
pub use sto_core::protocol::reader_exclusion::Admission as ReaderExclusion;
pub use sto_core::protocol::scope_set::Admission as CatalogAdmission;
pub use sto_core::protocol::wire::{Bound, Row};
pub use sto_core::protocol::write_reservations::{Admission as WriteAdmission, Mode as WriteMode};
pub use write_modes::SqlWriteModes;

/// Immutable certified base retained after a known transaction outcome. A
/// pending handle refuses reads; an uncertain completion permanently fails it.
/// It excludes the exporting transaction's own writes. Drop the last Arc to
/// release ownership. Runtime implementations maintain finite leases while idle.
pub trait ReadView: std::any::Any + Send + Sync {
    fn check(&self) -> Result<()>;
    /// Confirmed outcome of the exporting transaction, while its view is live.
    fn outcome(&self) -> Result<Outcome>;
    /// Open one fresh attempt in this completed view's runtime and exact scopes.
    /// Alias sources must be inherited before exposure; no writer is admitted.
    fn begin_alias_session(&self) -> Result<Box<dyn Session>> {
        Err(Error::unsupported("joint alias sessions are unsupported"))
    }
    /// Open a new captured and write-admitted transaction in this view's runtime
    /// and table scope. Its base must equal this snapshot plus the exporting
    /// transaction's confirmed committed effects. Foreign publications refuse
    /// with Busy; temporary writer contention returns TryAgain. Neither refreshes
    /// this reader. Failed candidate cleanup retains the candidate's identity.
    fn begin_successor(&self) -> Result<Box<dyn Session>> {
        Err(Error::unsupported(
            "completed-reader write upgrades are unsupported",
        ))
    }
    /// Acquire the requested final writer mode before exposing the candidate.
    /// Refusal leaves this reader intact; it never promotes an exposed writer.
    fn begin_successor_mode(&self, mode: WriteMode) -> Result<Box<dyn Session>> {
        match mode {
            WriteMode::Shared => self.begin_successor(),
            WriteMode::Reserved => Err(Error::unsupported("reserved successors are unsupported")),
        }
    }
    /// Capture and admit all requested catalog modes before returning a new
    /// candidate. Failure leaves this completed reader intact. Providers must
    /// refuse unsupported collections before starting partial admission.
    fn begin_successor_catalogs(&self, _modes: SqlWriteModes) -> Result<Box<dyn Session>> {
        Err(Error::unsupported(
            "catalog writer successors are unsupported",
        ))
    }
    fn get(&self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>>;
    /// Bounded to 1..=4096 rows and the native collection byte budget.
    fn scan(
        &self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>>;
}

/// SQL connection membership between transactions. It holds no row snapshot,
/// coordinator lane or migration pin. Pending handles refuse use; uncertain
/// source completion and lost authority permanently fail the original handle.
/// Runtime providers maintain finite server leases until the last Arc drops.
pub trait ConnectionLease: std::any::Any + Send + Sync {
    /// Capture a fresh transaction in this connection's exact runtime/scope,
    /// bound to its completed membership. This does not reuse the old snapshot
    /// or admit a writer. A failed candidate leaves a valid source usable.
    fn begin_session(&self) -> Result<Box<dyn Session>> {
        Err(Error::unsupported(
            "connection-bound sessions are unsupported",
        ))
    }
    fn check(&self) -> Result<()>;
    fn outcome(&self) -> Result<Outcome>;
}

/// One point value published only after its ordinary transaction commits.
/// It carries no reusable SQL view, connection membership or admission claim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetadataRead {
    pub transaction: TransactionId,
    pub value: Option<Vec<u8>>,
}

/// One shard's durable recovery checkpoint. These are Mako log positions,
/// not SQLite WAL frames. Cuts from different shards are not one atomic image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub owner: u32,
    pub index: u64,
    pub term: u64,
}

/// Shared coordinator resources. Connecting a client must not bypass the
/// distributed transaction path or open a second engine transaction.
pub trait Backend: Send + Sync {
    /// Authority and recovery are ready. Occupied lanes can still return Busy.
    fn ready(&self) -> bool {
        true
    }
    /// Return one exclusively owned attempt, or fail without starting work.
    fn begin(&self) -> Result<Box<dyn Session>>;
    /// Explicit SQL storage admission, restricted to one configured SQL-owned
    /// physical table. Ordinary begin must not expose those internal objects.
    /// This is API ownership, not authentication of privileged in-process code.
    fn begin_sql(&self, _table: u64) -> Result<Box<dyn Session>> {
        Err(Error::unsupported("SQL table ownership is unsupported"))
    }
    /// Restrict SQL storage to this exact table/prefix. The returned session
    /// must report the same immutable sql_scope for private staging checks.
    fn begin_sql_scoped(&self, _scope: SqlScope) -> Result<Box<dyn Session>> {
        Err(Error::unsupported("scoped SQL storage is unsupported"))
    }
    /// Read one SQL format-metadata key for connection initialization. The
    /// caller owns the format and must not use this for SQL row evaluation.
    /// Check SQL table ownership and the exact prefix, then certify the point
    /// through an ordinary transaction before returning its value. SQL reader
    /// exclusion does not apply to this short metadata observation. It cannot
    /// export a snapshot, acquire membership, stage writes or admit a writer.
    /// Authority, routing, migration and outcome uncertainty still apply.
    fn read_sql_metadata(&self, _scope: SqlScope, _key: &[u8]) -> Result<MetadataRead> {
        Err(Error::unsupported(
            "certified SQL metadata reads are unsupported",
        ))
    }
    /// Start one attempt authorized for every exact catalog scope. Providers
    /// must return the same canonical set and capture one common certified view.
    /// The default preserves existing single-scope implementations and refuses
    /// multiple scopes before starting any work.
    fn begin_sql_scopes(&self, scopes: SqlScopes) -> Result<Box<dyn Session>> {
        if let [scope] = scopes.as_slice() {
            self.begin_sql_scoped(scope.clone())
        } else {
            Err(Error::unsupported("multiple SQL scopes are unsupported"))
        }
    }
    /// Durably checkpoint the captured participant topology after validating
    /// SQL ownership. Checkpoints cover whole shards, including shared recovery
    /// metadata; the scope authorizes this request but is not a storage cut.
    /// Preserve live transactions and retained readers. Do not commit or replay
    /// caller writes. Success confirms every returned cut; failure may follow
    /// partial maintenance and must not be reported as an unknown SQL commit.
    /// This is recovery-log compaction, not a portable or atomic cluster backup.
    fn checkpoint_sql(&self, _scope: SqlScope) -> Result<Vec<Checkpoint>> {
        Err(Error::unsupported("SQL recovery checkpoints are unsupported"))
    }
    /// Resolve the saved decision and finish every participant before success.
    fn resolve(&self, id: TransactionId) -> Result<Outcome>;
}

/// Methods record read/range dependencies and see their own writes. Writing
/// attempts use global write-lock acquisition, read validation and durable 2PC.
/// A certified view with no private writes can complete against its retained
/// snapshot through the same durable decision protocol. A failed/uncertain
/// cleanup retains protection and prevents stream reuse.
pub trait Session: Send {
    /// Export optional publication evidence before flushing private writes.
    /// Unsupported/inherited bases return None. Errors preserve the attempt's
    /// normal cleanup obligations. Only a known commit can certify a successor.
    fn track_catalog_publication(
        &mut self,
        _alias: &CatalogAlias,
    ) -> Result<Option<std::sync::Arc<dyn CatalogPublication>>> {
        Ok(None)
    }
    /// Immutable log authority captured when this attempt begins. Each native
    /// effect and proposal retains that fence. Providers without term fencing
    /// return None; the persistent local log reports its fixed term.
    fn authority(&self) -> Option<u64> {
        None
    }
    /// Select relaxed committed history at an HLC boundary. This is distinct
    /// from a certified read view, rejects writes and finishes with rollback.
    fn set_read_snapshot(&mut self, _: sto_core::protocol::wire::ReadSnapshot) -> Result<()> {
        Err(Error::unsupported("historical reads are unsupported"))
    }
    fn id(&self) -> TransactionId;
    /// Immutable SQL ownership, including an empty prefix for a whole table.
    /// Wrappers must forward this metadata so private overlays can enforce it.
    fn sql_scope(&self) -> Option<SqlScope> {
        None
    }
    /// Immutable ownership for a multi-catalog SQL attempt. Existing providers
    /// inherit the exact singleton reported by sql_scope.
    fn sql_scopes(&self) -> Option<SqlScopes> {
        self.sql_scope().map(SqlScopes::from)
    }
    /// Add exact SQL catalogs to this original captured attempt. This only
    /// extends authorization: it does not refresh any physical snapshot. A
    /// typed refusal preserves ownership, writer modes and existing exports.
    /// Old exported handles never gain access to the new catalogs. Errors
    /// require cleanup using this attempt's original identity.
    fn extend_catalog_scopes(&mut self, _desired: SqlScopes) -> Result<CatalogAdmission> {
        Err(Error::unsupported(
            "live SQL catalog extension is unsupported",
        ))
    }
    /// Capture a new immutable base for one exact authorized scope. Repeated
    /// calls create distinct aliases, including for the same scope. This does
    /// not refresh existing aliases or replace the original transaction.
    fn capture_catalog_alias(&mut self, _scope: SqlScope) -> Result<AliasCapture> {
        Err(Error::unsupported("catalog aliases are unsupported"))
    }
    /// Validate the original participant authorities before reusing data from
    /// this exact alias. Success must not refresh its snapshot or admit writes.
    /// Return false when the provider cannot validate cached reads; callers
    /// must then read through the ordinary data operations instead.
    fn validate_catalog_alias(&mut self, _alias: &CatalogAlias) -> Result<bool> {
        Ok(false)
    }
    /// Describe the exact certified base of this alias, without retaining a
    /// lease in the returned token or admitting a writer. Reject unavailable
    /// provenance, including inherited bases the provider cannot describe.
    fn catalog_snapshot(&mut self, _alias: &CatalogAlias) -> Result<CatalogSnapshot> {
        Err(Error::unsupported("catalog snapshot identities are unsupported"))
    }
    /// Retain a completed alias's immutable data under a new alias identity.
    /// Only write admission requires equivalence with the current catalog.
    /// Private committed overlays remain the staging layer's responsibility.
    fn inherit_catalog_alias(&mut self, _scope: SqlScope, _source: std::sync::Arc<dyn ReadView>) -> Result<AliasCapture> {
        Err(Error::unsupported("inherited catalog aliases are unsupported"))
    }
    /// Admit this alias against its own base. Typed refusal preserves the
    /// original attempt and all earlier private effects. One alias can write a
    /// physical catalog; sibling aliases retain their independent read bases.
    fn admit_alias_write(
        &mut self,
        _alias: &CatalogAlias,
        _mode: WriteMode,
    ) -> Result<WriteAdmission> {
        Err(Error::unsupported("catalog alias writers are unsupported"))
    }
    /// Exclude foreign and sibling readers for an already Reserved writer
    /// alias. Pending and Capacity retain the original attempt and its writes.
    fn exclude_alias_readers(&mut self, _alias: &CatalogAlias) -> Result<ReaderExclusion> {
        Err(Error::unsupported("catalog alias reader exclusion is unsupported"))
    }
    /// Retain this alias's idle membership after known original completion.
    fn export_alias_connection(&mut self, _alias: &CatalogAlias) -> Result<std::sync::Arc<dyn ConnectionLease>> {
        Err(Error::unsupported("catalog alias connections are unsupported"))
    }
    /// Bind one completed membership in the same provider and exact scope.
    /// Binding must precede this catalog's writer admission.
    fn bind_alias_connection(&mut self, _alias: &CatalogAlias, _source: std::sync::Arc<dyn ConnectionLease>) -> Result<()> {
        Err(Error::unsupported("catalog alias connection binding is unsupported"))
    }
    /// Require Reserved ownership, then exclude actual readers before idle members.
    fn exclude_alias_connections(&mut self, _alias: &CatalogAlias) -> Result<ReaderExclusion> {
        Err(Error::unsupported("catalog alias connection exclusion is unsupported"))
    }
    fn get_alias(&mut self, _alias: &CatalogAlias, _key: &[u8]) -> Result<Option<Vec<u8>>> {
        Err(Error::unsupported("catalog alias reads are unsupported"))
    }
    /// Admit Shared writes if needed, retaining any stronger prior mode.
    fn put_alias(&mut self, _alias: &CatalogAlias, _key: &[u8], _value: &[u8]) -> Result<()> {
        Err(Error::unsupported("catalog alias mutations are unsupported"))
    }
    /// Absence is a successful delete and still records an absence dependency.
    fn delete_alias(&mut self, _alias: &CatalogAlias, _key: &[u8]) -> Result<()> {
        Err(Error::unsupported("catalog alias mutations are unsupported"))
    }
    /// One bounded page from this alias's base and private effects. A short
    /// nonempty page does not imply EOF. Bounds must stay in its exact scope.
    fn scan_alias_page(
        &mut self,
        _alias: &CatalogAlias,
        _lower: Bound,
        _upper: Bound,
        _reverse: bool,
    ) -> Result<Vec<Row>> {
        Err(Error::unsupported("catalog alias scans are unsupported"))
    }
    /// Retain this alias's immutable base beyond known completion. The base
    /// excludes private effects; callers overlay only this alias's own confirmed
    /// effects. Repeated exports share one owner and uncertain completion
    /// permanently invalidates it, including after later outcome resolution.
    fn export_catalog_alias(&mut self, _alias: &CatalogAlias) -> Result<std::sync::Arc<dyn ReadView>> {
        Err(Error::unsupported("retained catalog aliases are unsupported"))
    }
    /// Capture a common retained view before any data access. Implementations
    /// that cannot provide this guarantee must refuse. Repetition cannot refresh
    /// the view. A deferred SQL transaction should begin storage work lazily.
    fn capture_read_view(&mut self) -> Result<()> {
        Err(Error::unsupported("retained read views are unsupported"))
    }
    /// A stale result leaves the original reader usable. Call before a write
    /// upgrade; errors retain their ordinary cleanup/fencing requirements.
    fn read_view_is_current(&mut self) -> Result<bool> {
        Err(Error::unsupported("retained read views are unsupported"))
    }
    /// Admit the first private write against the current retained view without
    /// staging a native mutation. False keeps the original reader usable; use
    /// admit_write_mode to distinguish staleness from contention. Native
    /// providers retain admission through later flush and validate actual read
    /// dependencies at commit; this is not an exclusive writer reservation.
    fn admit_write(&mut self) -> Result<bool> {
        self.read_view_is_current()
    }
    /// Typed refusal preserves the original reader, private writes and mode.
    /// SQL providers can promote Shared to Reserved in the same attempt.
    /// Ordinary writes following Reserved keep that stronger mode.
    fn admit_write_mode(&mut self, mode: WriteMode) -> Result<WriteAdmission> {
        match mode {
            WriteMode::Shared => self.admit_write().map(|admitted| {
                if admitted {
                    WriteAdmission::Admitted
                } else {
                    WriteAdmission::SnapshotChanged
                }
            }),
            WriteMode::Reserved => Err(Error::unsupported(
                "reserved writer admission is unsupported",
            )),
        }
    }
    /// Atomically acquire or promote modes in this original attempt. A typed
    /// refusal preserves all prior modes, private effects and captured readers.
    /// The default only delegates an exact singleton SQL session.
    fn admit_catalog_writes(&mut self, modes: SqlWriteModes) -> Result<WriteAdmission> {
        if let (Some(scopes), [(scope, mode)]) = (self.sql_scopes(), modes.as_slice()) {
            if scopes.as_slice() == [scope.clone()] {
                return self.admit_write_mode(*mode);
            }
        }
        Err(Error::unsupported(
            "catalog writer admission is unsupported",
        ))
    }
    /// Exclude new foreign readers after Reserved SQL writer admission. Pending
    /// and Capacity retain the original transaction and any partial gates.
    /// Errors require ordinary cleanup with the original transaction identity.
    fn exclude_readers(&mut self) -> Result<ReaderExclusion> {
        Err(Error::unsupported("scoped reader exclusion is unsupported"))
    }
    /// Exclude readers of this exact catalog while keeping other catalog modes.
    fn exclude_catalog_readers(&mut self, scope: SqlScope) -> Result<ReaderExclusion> {
        if self
            .sql_scopes()
            .is_some_and(|scopes| scopes.as_slice() == [scope])
        {
            self.exclude_readers()
        } else {
            Err(Error::unsupported(
                "catalog reader exclusion is unsupported",
            ))
        }
    }
    /// Export before native writes. Repeated calls share one owner. The source
    /// session activates it after every completion acknowledgement; losing a
    /// terminal reply invalidates it even if later resolution finds Commit.
    fn export_read_view(&mut self) -> Result<std::sync::Arc<dyn ReadView>> {
        Err(Error::unsupported("owned read views are unsupported"))
    }
    /// Require a Reserved SQL writer and exclude both actual readers and idle
    /// connection membership. Typed refusal retains every acquired gate.
    fn exclude_connections(&mut self) -> Result<ReaderExclusion> {
        Err(Error::unsupported("connection exclusion is unsupported"))
    }
    /// Exclude readers and idle connection membership for one exact catalog.
    fn exclude_catalog_connections(&mut self, scope: SqlScope) -> Result<ReaderExclusion> {
        if self
            .sql_scopes()
            .is_some_and(|scopes| scopes.as_slice() == [scope])
        {
            self.exclude_connections()
        } else {
            Err(Error::unsupported(
                "catalog connection exclusion is unsupported",
            ))
        }
    }
    /// Export from this certified SQL capture before native writes. Duplicate
    /// calls share one owner. Only confirmed completion activates that owner.
    fn export_connection(&mut self) -> Result<std::sync::Arc<dyn ConnectionLease>> {
        Err(Error::unsupported(
            "SQL connection membership is unsupported",
        ))
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()>;
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()>;
    /// Return at most limit rows in the requested order. Callers may request
    /// one extra row to detect truncation. This is not a continuation cursor.
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>>;
    /// One bounded historical page; a short nonempty page does not imply EOF.
    fn scan_page(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        self.scan(table, lower, upper, reverse, 64)
    }
    /// One byte-bounded page of the certified captured view. A short nonempty
    /// page does not imply EOF. Providers without a byte-bounded page operation
    /// return one row, so staging can reject a collection budget without
    /// poisoning the native attempt. This is separate from legacy scan_page.
    fn scan_captured_page(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        self.scan(table, lower, upper, reverse, 1)
    }
    /// Ok confirms Commit. CommittedFailure also confirms Commit but loses a
    /// requested reader. UnknownCommit requires resolution; every other error
    /// confirms Abort. Never classify a possibly applied write as a definite abort.
    fn commit(self: Box<Self>) -> Result<()>;
    /// Ok confirms Abort. UnknownCommit means cleanup is unresolved. Other
    /// failures can report a lost reader after known abort, without changing it.
    fn rollback(self: Box<Self>) -> Result<()>;
}
