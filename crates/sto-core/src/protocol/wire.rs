use bincode::Options;
use serde::{Deserialize, Serialize};

// Mainline v3 assigned historical-read tags where the SQL branch had already
// added certified-view operations. Reject both predecessors before decoding.
pub const VERSION: u32 = 6;
pub const RPC_ID: i32 = 0x4d4b5201;
/// Maximum encoded scan request; runtime asserts agreement with sharding.
pub const SCAN_REQUEST_CAPACITY: usize = 3 * crate::limits::MAX_KEY + 4096;
pub use crate::limits::{MAX_KEY, MAX_MESSAGE_BYTES as MAX_BYTES, MAX_VALUE};
/// Manager/configuration traffic keeps its smaller independent bound.
pub const MAX_CONTROL_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ROWS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ErrorCode {
    Invalid,
    Conflict,
    Busy,
    RouteChanged,
    Capacity,
    Closed,
    Transport,
    Unknown,
    CommittedFailure,
    Fatal,
    Corruption,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}
impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub incarnation: u64,
    pub attempt: u64,
    pub sequence: u64,
    pub term: u32,
}
impl Identity {
    pub fn valid(self) -> bool {
        self.incarnation != 0 && self.attempt != 0 && self.sequence != 0
    }
    pub fn same_attempt(self, other: Self) -> bool {
        self.incarnation == other.incarnation
            && self.attempt == other.attempt
            && self.term == other.term
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Stream {
    pub node: u32,
    pub worker: u32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableKey {
    pub table: u64,
    pub warehouse: u32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub owner: u32,
    pub ownership_version: u64,
    pub snapshot_version: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Access {
    pub table: TableKey,
    pub route: Option<Route>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub owner: u32,
    pub access: Access,
    pub log_id: u16,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GatewayRequest {
    pub client: u64,
    pub sequence: u64,
    pub session: u64,
    pub kind: u32,
    pub target: Option<Target>,
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub value: Vec<u8>,
    pub forwarded: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GatewayResponse {
    pub client: u64,
    pub sequence: u64,
    pub snapshot_version: u64,
    pub status: i32,
    pub outcome: u32,
    pub op_result: bool,
    #[serde(with = "serde_bytes")]
    pub value: Vec<u8>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GatewayReceipt {
    pub request: GatewayRequest,
    pub response: GatewayResponse,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplicaSet {
    pub group: u64,
    pub endpoints: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplicaStatus {
    pub owner: u32,
    pub group: Option<u64>,
    pub leader: bool,
    pub term: u64,
    pub healthy: bool,
    pub durable_receipts: bool,
}
impl GatewayReceipt {
    pub fn validate(&self) -> Result<()> {
        let request = &self.request;
        let response = &self.response;
        if request.client < 1 << 63
            || request.sequence == 0
            || !matches!(request.kind, 23 | 24 | 25 | 28)
            || request.target.is_none()
            || request.key.len() > 64
            || request.value.len() > 8000
            || response.client != request.client
            || response.sequence != request.sequence
            || response.outcome != 1
            || response.value.len() > 8000
            || !(response.status == 0
                || (request.kind == 24 && response.status == 3 && !response.op_result))
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid durable gateway receipt",
            ));
        }
        Ok(())
    }
    pub fn matches(&self, request: &GatewayRequest) -> bool {
        let mut normalized = request.clone();
        normalized.forwarded = false;
        let mut saved = self.request.clone();
        saved.forwarded = false;
        normalized == saved
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RouteRequest {
    pub table: Option<u64>,
    pub name: Option<String>,
    pub warehouse: u32,
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Mutation {
    Put,
    Insert,
    Remove,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Write {
    pub access: Access,
    pub mutation: Mutation,
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub value: Vec<u8>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Bound {
    Unbounded,
    Included(Vec<u8>),
    Excluded(Vec<u8>),
}
impl Bound {
    pub fn as_ref(&self) -> std::ops::Bound<&[u8]> {
        match self {
            Self::Unbounded => std::ops::Bound::Unbounded,
            Self::Included(v) => std::ops::Bound::Included(v),
            Self::Excluded(v) => std::ops::Bound::Excluded(v),
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Unbounded => true,
            Self::Included(v) | Self::Excluded(v) => v.len() <= MAX_KEY,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Action {
    ScanPage {
        access: Access,
        #[serde(with = "serde_bytes")]
        request: Vec<u8>,
    },
    Get {
        access: Access,
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
    },
    Scan {
        access: Access,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    },
    Stage {
        writes: Vec<Write>,
    },
    Timestamp,
    Validate,
    Install {
        timestamp: MakoTimestamp,
    },
    Abort,
    /// Start an empty participant, including the coordinator's local shard.
    Begin,
    /// Capture/check are bound to the expected physical owner as well as the
    /// ordinary stream, lease, attempt, term and request sequence.
    CaptureReadView {
        owner: u32,
    },
    CheckReadView {
        owner: u32,
    },
    Heartbeat {
        owner: u32,
    },
    ExportReadView {
        owner: u32,
    },
    AcquireWriter {
        owner: u32,
        claim: crate::protocol::write_reservations::Claim,
    },
    CancelWriter {
        id: crate::protocol::write_reservations::Id,
    },
    PromoteWriter {
        owner: u32,
        claim: crate::protocol::write_reservations::Claim,
    },
    ConfirmWriterPromotion {
        id: crate::protocol::write_reservations::Id,
    },
    RevertWriterPromotion {
        id: crate::protocol::write_reservations::Id,
    },
    CaptureScopedReadView {
        owner: u32,
        scope: crate::protocol::write_reservations::Scope,
    },
    ExcludeReaders {
        owner: u32,
        scope: crate::protocol::write_reservations::Scope,
        source: Option<crate::protocol::read_lease::Id>,
    },
    SnapshotGet {
        access: Access,
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
        timestamp: MakoTimestamp,
    },
    SnapshotScanPage {
        access: Access,
        #[serde(with = "serde_bytes")]
        request: Vec<u8>,
        timestamp: MakoTimestamp,
    },
    /// Export membership from an already captured SQL participant. This does
    /// not export a physical read view or retain a coordinator lane.
    ExportConnectionLease {
        owner: u32,
    },
    ExcludeConnections {
        owner: u32,
        scope: crate::protocol::write_reservations::Scope,
        source: Option<ConnectionLeaseId>,
    },
    /// One physical capture with independent authorization for every catalog.
    /// Appended to preserve existing action encodings.
    CaptureCatalogReadView {
        owner: u32,
        scopes: crate::protocol::scope_set::ScopeSet,
    },
    /// Prepare authorization additions without exposing them to data access.
    PrepareCatalogExtension {
        owner: u32,
        extension: crate::protocol::scope_set::Extension,
    },
    ConfirmCatalogExtension {
        owner: u32,
        extension: crate::protocol::scope_set::Extension,
    },
    CancelCatalogExtension {
        owner: u32,
        extension: crate::protocol::scope_set::Extension,
    },
    CatalogView {
        owner: u32,
        view: crate::protocol::catalog_view::Descriptor,
        operation: crate::protocol::catalog_view::Operation,
    },
}
/// A database-bound relaxed snapshot. Routing generation changes invalidate it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadSnapshot {
    pub timestamp: MakoTimestamp,
    pub routing_version: Option<u64>,
}
impl Action {
    pub fn valid(&self) -> bool {
        match self {
            Self::CatalogView { owner, operation, .. } => operation.valid() && match operation {
                super::catalog_view::Operation::ExcludeReaders { source } => source.is_none_or(|id| id.owner == *owner),
                super::catalog_view::Operation::ExcludeConnections { source } => source.is_none_or(|id| id.owner == *owner),
                _ => true,
            },
            Self::SnapshotGet { key, timestamp, .. } => {
                key.len() <= MAX_KEY && timestamp.is_valid()
            }
            Self::SnapshotScanPage {
                request, timestamp, ..
            } => request.len() <= SCAN_REQUEST_CAPACITY && timestamp.is_valid(),
            Self::ScanPage { request, .. } => request.len() <= SCAN_REQUEST_CAPACITY,
            Self::Get { key, .. } => key.len() <= MAX_KEY,
            Self::Scan {
                lower,
                upper,
                limit,
                ..
            } => lower.valid() && upper.valid() && *limit > 0 && *limit <= MAX_ROWS,
            Self::Stage { writes } => {
                !writes.is_empty()
                    && writes.len() <= MAX_ROWS
                    && writes
                        .iter()
                        .all(|w| w.key.len() <= MAX_KEY && w.value.len() <= MAX_VALUE)
            }
            Self::Install { timestamp } => timestamp.is_valid(),
            Self::ExcludeReaders { owner, source, .. } => source.is_none_or(|source|
                source.owner == *owner && source.incarnation != 0 && source.serial != 0),
            Self::ExcludeConnections { owner, source, .. } => source.is_none_or(|source|
                source.owner == *owner && source.incarnation != 0 && source.serial != 0),
            _ => true,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub stream: Stream,
    pub identity: Identity,
    pub action: Action,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TransactionAction {
    Lock,
    Prepare(crate::protocol::journal::Transaction),
    Decide {
        transaction: crate::protocol::journal::Transaction,
        outcome: crate::protocol::journal::Outcome,
    },
    PrepareGateway {
        transaction: crate::protocol::journal::Transaction,
        receipt: GatewayReceipt,
    },
    LockReadView,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TransactionRequest {
    pub id: crate::protocol::journal::TransactionId,
    pub lease: u64,
    pub term: u32,
    pub action: TransactionAction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TransactionValue {
    Locked {
        timestamp: MakoTimestamp,
        durable: bool,
    },
    Prepared,
    Completed(crate::protocol::journal::Outcome),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TransactionResponse {
    pub id: crate::protocol::journal::TransactionId,
    pub owner: u32,
    pub result: Result<TransactionValue>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Row {
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub value: Vec<u8>,
    pub commit_time: CommitTime,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Page {
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
        read_dependency: MakoTimestamp,
    },
    Done,
    Point {
        #[serde(with = "serde_bytes")]
        value: Option<Vec<u8>>,
        commit_time: CommitTime,
    },
    Scan {
        rows: Vec<Row>,
        read_dependency: MakoTimestamp,
    },
    Timestamp(MakoTimestamp),
    ReadView(ReadViewCheck),
    OwnedReadView(crate::protocol::read_lease::Id),
    WriterClaim(crate::protocol::write_reservations::Acquisition),
    ReaderExclusion(crate::protocol::reader_exclusion::Admission),
    ConnectionLease(ConnectionLeaseId),
    ConnectionExclusion(crate::protocol::reader_exclusion::Admission),
    CatalogExtension(crate::protocol::scope_set::Admission),
    CatalogView {
        view: crate::protocol::catalog_view::Descriptor,
        reply: crate::protocol::catalog_view::Reply,
    },
}

/// A distinct identity domain from retained data views. Servers use a separate
/// registry incarnation and never interpret this capability as a row snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ConnectionLeaseId {
    pub owner: u32,
    pub incarnation: u64,
    pub serial: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConnectionLeaseAction {
    Check,
    Renew,
    Close,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConnectionLeaseRequest {
    pub id: ConnectionLeaseId,
    pub action: ConnectionLeaseAction,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConnectionLeaseResponse {
    pub id: ConnectionLeaseId,
    pub result: Result<()>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReadViewAction {
    Check,
    Renew,
    Close,
    Get { access: Access, #[serde(with = "serde_bytes")] key: Vec<u8> },
    Scan { access: Access, lower: Bound, upper: Bound, reverse: bool, limit: usize },
    CheckSuccessor,
}
impl ReadViewAction {
    pub fn valid(&self) -> bool {
        match self {
            Self::Get { key, .. } => key.len() <= MAX_KEY,
            Self::Scan { lower, upper, limit, .. } => lower.valid() && upper.valid()
                && *limit > 0 && *limit <= 4096,
            _ => true,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReadViewRequest {
    pub id: crate::protocol::read_lease::Id,
    pub action: ReadViewAction,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReadViewValue {
    Done,
    Point { #[serde(with = "serde_bytes")] value: Option<Vec<u8>>, commit_time: CommitTime },
    Rows(Vec<Row>),
    /// own_mutations is attested by the source participant after completion.
    Successor { check: ReadViewCheck, own_mutations: u64 },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReadViewResponse {
    pub id: crate::protocol::read_lease::Id,
    pub result: Result<ReadViewValue>,
}
/// Whole-view facts for one retained participant. An adapter must observe
/// outstanding writers before the current generation, then the epoch, or
/// supply an equivalent atomic observation. Generations cannot wrap or move
/// backwards within an epoch. Captured row/absence/range contents stay immutable
/// for the attempt, with its own later staged writes overlaid separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReadViewCheck {
    pub captured_generation: u64,
    pub current_generation: u64,
    pub captured_epoch: u64,
    pub current_epoch: u64,
    pub writers: u64,
}
impl ReadViewCheck {
    /// Only use a source participant's confirmed own-publication count.
    pub fn is_successor(&self, own_mutations: u64) -> bool {
        crate::protocol::verified::read_view::same_successor(
            self.captured_generation, own_mutations, self.current_generation,
            self.captured_epoch, self.current_epoch, self.writers,
        )
    }
    pub fn is_current(&self) -> bool {
        crate::protocol::verified::read_view::same_view(
            self.captured_generation,
            self.current_generation,
            self.captured_epoch,
            self.current_epoch,
            self.writers,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub identity: Identity,
    pub result: Result<Value>,
}
impl Response {
    pub fn error(identity: Identity, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            identity,
            result: Err(Error::new(code, message)),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Message {
    OpenStream {
        stream: Stream,
        nonce: u64,
    },
    ReplicaStatus,
    Gateway(GatewayRequest),
    Route(RouteRequest),
    Participant(Request),
    Migration {
        owner: u32,
        operation: u32,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Transaction(TransactionRequest),
    /// Query the coordinator authority. When resolve is true, that authority
    /// may atomically choose Abort if no final decision has been recorded.
    TransactionOutcome {
        transaction: crate::protocol::journal::Transaction,
        resolve: bool,
    },
    Checkpoint {
        owner: u32,
    },
    /// Separate cluster control service; ordinary data messages retain their tags.
    Manager {
        cluster: String,
        operation: u32,
        payload: Vec<u8>,
    },
    ShardRegistry {
        cluster: String,
        payload: Vec<u8>,
        retire: bool,
    },
    ShardReplication {
        cluster: String,
        payload: Vec<u8>,
    },
    ReadView(ReadViewRequest),
    ConnectionLease(ConnectionLeaseRequest),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Reply {
    OpenStream(Result<u64>),
    ReplicaStatus(ReplicaStatus),
    Gateway(GatewayResponse),
    Route(Result<Target>),
    Participant(Response),
    Migration {
        status: u32,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Error(Error),
    Transaction(TransactionResponse),
    TransactionOutcome {
        id: crate::protocol::journal::TransactionId,
        owner: u32,
        outcome: Result<Option<crate::protocol::journal::Outcome>>,
    },
    Checkpoint {
        owner: u32,
        position: Result<(u64, u64)>,
    },
    ReadView(ReadViewResponse),
    ConnectionLease(ConnectionLeaseResponse),
}

fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_BYTES as u64)
        .reject_trailing_bytes()
}
pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    codec()
        .serialize(&(VERSION, value))
        .map_err(|e| Error::new(ErrorCode::Capacity, e.to_string()))
}
/// Check admission without first allocating a serialized copy of the payload.
pub fn encoded_size<T: Serialize>(value: &T) -> Result<usize> {
    codec()
        .serialized_size(&(VERSION, value))
        .map(|n| n as usize)
        .map_err(|e| Error::new(ErrorCode::Capacity, e.to_string()))
}
pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::new(ErrorCode::Capacity, "RPC byte limit exceeded"));
    }
    let (version, value): (u32, T) = codec()
        .deserialize(bytes)
        .map_err(|e| Error::new(ErrorCode::Invalid, e.to_string()))?;
    if version != VERSION {
        return Err(Error::new(
            ErrorCode::Invalid,
            "unsupported native application protocol",
        ));
    }
    Ok(value)
}

use crate::clock::distributed::CommitTime;

use crate::clock::MakoTimestamp;
