pub use super::history::{HistoryLimit, HistoryOptions, HistoryStatus, HistoryWindow};
use bincode::Options;
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 3;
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
    OldNumber,
    SessionExpired,
    SessionBusy,
    SnapshotTooOld,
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
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GatewaySession {
    pub client: crate::protocol::sessions::SessionKey,
    pub group: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplicaSet {
    pub group: u64,
    pub endpoints: Vec<String>,
}
impl ReplicaSet {
    pub const MAX_SERVERS: usize = 256;

    pub fn normalize(&mut self) -> Result<()> {
        if self.endpoints.is_empty() || self.endpoints.len() > Self::MAX_SERVERS {
            return Err(Error::new(
                ErrorCode::Invalid,
                "replica directory requires 1 to 256 servers",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for endpoint in &mut self.endpoints {
            *endpoint = crate::replica_address::advertised(endpoint)
                .map_err(|why| Error::new(ErrorCode::Invalid, why))?;
            if !seen.insert(endpoint.as_str()) {
                return Err(Error::new(ErrorCode::Invalid, "duplicate replica address"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReplicaStatus {
    pub owner: u32,
    pub group: Option<u64>,
    /// Locally observed role. Only a fresh quorum check establishes authority.
    pub leader: bool,
    pub leader_id: Option<u16>,
    pub leader_endpoint: Option<String>,
    /// Committed transaction addresses, voters followed by learners.
    pub endpoints: Vec<String>,
    pub term: u64,
    pub healthy: bool,
    /// Age of the last leader or voting majority contact, when known.
    pub contact_age_ms: Option<u64>,
    /// Why this replica makes no progress, if it knows.
    pub stalled: Option<String>,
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
    /// Irreversibly restrict a new or already begun local participant to
    /// historical reads and rollback, including before its first read.
    SnapshotBegin,
}
/// HLC and routing coordinates. A sharded read also requires a live
/// registration on every participant. A routing change invalidates the view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadSnapshot {
    pub timestamp: MakoTimestamp,
    pub routing_version: Option<u64>,
}

/// Registration numbers are local to a running shard. The random lease
/// prevents a delayed Check or Release from naming a reused number.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShardPin {
    pub id: u64,
    pub lease: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum PinAction {
    Acquire { age: std::time::Duration },
    Check(ShardPin),
    CheckGrant { pin: ShardPin, generation: u64 },
    Release(ShardPin),
}
impl Action {
    pub fn valid(&self) -> bool {
        match self {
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
    /// Check a locked read at the common time, without casting a vote.
    ValidateRead(crate::protocol::journal::Transaction),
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
    ReadValidated,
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
    /// None opens a session. A saved (session, number) restores the group
    /// required to retry this exact request, without allocating or sealing it.
    OpenSession(Option<(crate::protocol::sessions::SessionKey, u64)>),
    SessionLimits(Option<crate::protocol::sessions::Limits>),
    /// Delivery state is separate from the request saved for exact replay.
    /// A bare Gateway request cannot name a session, as it has no token.
    NumberedGateway {
        request: GatewayRequest,
        token: crate::protocol::sessions::Token,
        acknowledged: u64,
    },
    /// A numbered coordinator may issue attempts out of order on a lane.
    /// Repeating the claim of the same run returns the same lease.
    OpenNumberedStream {
        id: crate::protocol::journal::TransactionId,
        run: u64,
    },
    /// The client is done and needs none of its saved results.
    CloseSession(crate::protocol::sessions::SessionKey),
    History {
        owner: u32,
        change: Option<HistoryOptions>,
    },
    /// Challenge a local observation without making ordinary status wait for disk or a quorum.
    ConfirmLeader {
        owner: u32,
        group: u64,
        term: u64,
        timeout_ms: u32,
    },
    SnapshotPin {
        owner: u32,
        timestamp: MakoTimestamp,
        action: PinAction,
    },
    /// A frozen source page also transfers a clock lower bound, including
    /// when the range contains no live keys.
    Capture {
        owner: u32,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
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
    /// None means the shard still uses the multi-owner gateway protocol.
    Session(Result<Option<GatewaySession>>),
    SessionLimits(Result<crate::protocol::sessions::Limits>),
    SessionClosed(Result<()>),
    History {
        owner: u32,
        status: Result<HistoryStatus>,
    },
    LeaderConfirmed(ReplicaStatus),
    SnapshotPin {
        owner: u32,
        timestamp: MakoTimestamp,
        /// The coordinator also checks this limit against the full time
        /// since capture, including the first request's time in flight.
        pin: Result<(ShardPin, std::time::Duration)>,
    },
    Capture {
        owner: u32,
        timestamp: MakoTimestamp,
        status: u32,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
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
