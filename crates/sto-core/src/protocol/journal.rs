//! Immutable transaction identities and the journal shared by 2PC adapters.
//! A journal acknowledgement means the selected durability policy is met.
//! Errors may follow a saved record: resolve by reading or repeating that record.
use crate::protocol::verified::two_phase::{self as core, Decision};
use crate::protocol::{
    redo::Row,
    wire::{Error, ErrorCode, Result},
};
use bincode::Options;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod participant_codec;
pub mod writers;

pub const VERSION: u32 = 2;
pub const MAX_VOLATILE_PREPARE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct TransactionId {
    pub coordinator: u32,
    pub worker: u32,
    pub incarnation: u64,
    pub attempt: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub owner: u32,
    /// Original endpoint plus the configured replica endpoints for recovery.
    /// Discovery must still authenticate the owner and current authority.
    pub endpoints: Vec<String>,
    pub lease: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Transaction {
    pub version: u32,
    pub id: TransactionId,
    pub commit_time: CommitTime,
    pub durable: bool,
    /// Frozen in ascending owner order before the lock barrier begins.
    pub members: Vec<Member>,
}
impl Transaction {
    pub fn validate(&self) -> Result<()> {
        if self.version != VERSION
            || self.id.incarnation == 0
            || self.id.attempt == 0
            || self.members.is_empty()
            || self.members.len() > 256
            || !self.commit_time.is_valid()
        {
            return Err(invalid("invalid transaction descriptor"));
        }
        let mut prior = None;
        for member in &self.members {
            if prior.is_some_and(|owner| owner >= member.owner)
                || member.lease == 0
                || member.endpoints.is_empty()
                || member.endpoints.len() > 256
                || member
                    .endpoints
                    .iter()
                    .any(|endpoint| endpoint.is_empty() || endpoint.len() > 1024)
            {
                return Err(invalid("invalid or repeated transaction member"));
            }
            prior = Some(member.owner);
        }
        if self.member(self.id.coordinator).is_none() {
            return Err(invalid("transaction coordinator is not a participant"));
        }
        Ok(())
    }
    pub fn member(&self, owner: u32) -> Option<&Member> {
        self.members.iter().find(|member| member.owner == owner)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Commit,
    Abort,
}
impl Outcome {
    pub fn decision(self) -> Decision {
        match self {
            Self::Commit => Decision::Commit,
            Self::Abort => Decision::Abort,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Record {
    Begin(Transaction),
    Prepare {
        transaction: Transaction,
        rows: Vec<Row>,
        receipt: Option<crate::protocol::wire::GatewayReceipt>,
    },
    Decide {
        transaction: Transaction,
        outcome: Outcome,
    },
    Complete {
        transaction: Transaction,
        outcome: Outcome,
    },
    /// Appended tag; old Prepare records retain their exact encoding. A writer
    /// claim and its redo become durable in the same journal transition.
    PrepareWriter {
        transaction: Transaction,
        rows: Vec<Row>,
        writer: crate::protocol::write_reservations::Claim,
    },
    /// Reserved writer ownership plus granted reader exclusion. The adapter
    /// must freeze both before saving this record. Pending exclusion cannot use it.
    PrepareExclusive {
        transaction: Transaction,
        rows: Vec<Row>,
        writer: crate::protocol::write_reservations::Claim,
    },
    /// Reserved writer with both actual-reader and connection exclusion.
    /// The participant must freeze all three before acknowledging this record.
    PrepareConnectionExclusive {
        transaction: Transaction,
        rows: Vec<Row>,
        writer: crate::protocol::write_reservations::Claim,
    },
    /// One immutable prepare for every catalog written by this participant.
    /// Each claim retains its own mode and both exclusion flags.
    PrepareCatalogs {
        transaction: Transaction,
        rows: Vec<Row>,
        writers: writers::Writers,
    },
}
impl Record {
    pub fn transaction(&self) -> &Transaction {
        match self {
            Self::Begin(transaction)
            | Self::Prepare { transaction, .. }
            | Self::PrepareWriter { transaction, .. }
            | Self::PrepareExclusive { transaction, .. }
            | Self::PrepareConnectionExclusive { transaction, .. }
            | Self::PrepareCatalogs { transaction, .. }
            | Self::Decide { transaction, .. }
            | Self::Complete { transaction, .. } => transaction,
        }
    }
    pub fn prepared_rows(&self) -> Option<&[Row]> {
        match self {
            Self::Prepare { rows, .. }
            | Self::PrepareWriter { rows, .. }
            | Self::PrepareExclusive { rows, .. }
            | Self::PrepareConnectionExclusive { rows, .. }
            | Self::PrepareCatalogs { rows, .. } => Some(rows),
            _ => None,
        }
    }
    pub fn writer(&self) -> Option<&crate::protocol::write_reservations::Claim> {
        match self {
            Self::PrepareWriter { writer, .. }
            | Self::PrepareExclusive { writer, .. }
            | Self::PrepareConnectionExclusive { writer, .. } => Some(writer),
            _ => None,
        }
    }
    pub fn excludes_readers(&self) -> bool {
        matches!(
            self,
            Self::PrepareExclusive { .. } | Self::PrepareConnectionExclusive { .. }
        )
    }
    pub fn excludes_connections(&self) -> bool {
        matches!(self, Self::PrepareConnectionExclusive { .. })
    }
    pub fn writers(&self) -> Option<&writers::Writers> {
        match self {
            Self::PrepareCatalogs { writers, .. } => Some(writers),
            _ => None,
        }
    }
    fn receipt(&self) -> Option<&crate::protocol::wire::GatewayReceipt> {
        match self {
            Self::Prepare { receipt, .. } => receipt.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    /// None is an Abort tombstone created before Prepare arrived.
    pub rows: Option<Vec<Row>>,
    pub outcome: Option<Outcome>,
    pub receipt: Option<crate::protocol::wire::GatewayReceipt>,
    #[serde(default)]
    pub writer: Option<crate::protocol::write_reservations::Claim>,
    #[serde(default)]
    pub reader_exclusion: bool,
    #[serde(default)]
    pub connection_exclusion: bool,
    /// Mutually exclusive with the single-scope fields above.
    #[serde(default)]
    pub writers: Option<writers::Writers>,
}

impl Participant {
    /// Normalize supported journal forms without dropping any saved protection.
    pub fn saved_writers(&self) -> Result<Option<writers::Writers>> {
        if !participant_codec::valid(self) {
            return Err(invalid("invalid prepared ownership metadata"));
        }
        if let Some(writers) = &self.writers {
            return Ok(Some(writers.clone()));
        }
        self.writer
            .clone()
            .map(|claim| {
                writers::Writer::new(claim, self.reader_exclusion, self.connection_exclusion)
                    .and_then(|writer| writers::Writers::new(vec![writer]))
            })
            .transpose()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub transaction: Transaction,
    pub begun: bool,
    pub decision: Option<Outcome>,
    #[serde(with = "participant_codec")]
    pub participant: Option<Participant>,
}
impl Entry {
    pub fn unresolved(&self) -> bool {
        self.participant
            .as_ref()
            .is_some_and(|p| p.rows.is_some() && p.outcome.is_none())
    }
}

pub struct Transition {
    pub entry: Entry,
    /// Publish these rows atomically with the changed journal entry. Prepare
    /// always returns an empty list. Duplicate completion never reapplies rows.
    pub rows: Vec<Row>,
    pub changed: bool,
}

/// Check a journal result after a compare-and-set race. A conflicting command
/// may consume a log position while the earlier transaction decision wins.
pub fn acknowledge(record: &Record, entry: &Entry) -> Result<()> {
    if entry
        .participant
        .as_ref()
        .is_some_and(|p| !participant_codec::valid(p))
    {
        return Err(invalid("invalid prepared ownership metadata"));
    }
    if entry.transaction != *record.transaction() {
        return Err(conflict("transaction ID belongs to another descriptor"));
    }
    let matches = match record {
        Record::Begin(_) => entry.begun,
        Record::Prepare { rows, .. }
        | Record::PrepareWriter { rows, .. }
        | Record::PrepareExclusive { rows, .. }
        | Record::PrepareConnectionExclusive { rows, .. }
        | Record::PrepareCatalogs { rows, .. } => entry.participant.as_ref().is_some_and(|p| {
            p.rows.as_ref() == Some(rows)
                && p.receipt.as_ref() == record.receipt()
                && p.writer.as_ref() == record.writer()
                && p.reader_exclusion == record.excludes_readers()
                && p.connection_exclusion == record.excludes_connections()
                && p.writers.as_ref() == record.writers()
                && p.outcome != Some(Outcome::Abort)
        }),
        Record::Decide { outcome, .. } => entry.decision == Some(*outcome),
        Record::Complete { outcome, .. } => {
            entry.participant.as_ref().and_then(|p| p.outcome) == Some(*outcome)
        }
    };
    if matches {
        Ok(())
    } else {
        Err(conflict("journal retained an earlier transaction outcome"))
    }
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
fn conflict(message: &str) -> Error {
    Error::new(ErrorCode::Conflict, message)
}

/// Validate and calculate one atomic journal transition. The caller serializes
/// this read/modify/write and acknowledges only after entry and rows are saved.
/// Decide(Commit) is submitted by the verified coordinator after all Yes votes.
/// Complete is delivered by that authenticated decision authority.
pub fn transition(
    owner: u32,
    durable: bool,
    prior: Option<&Entry>,
    record: &Record,
) -> Result<Transition> {
    let transaction = record.transaction();
    transaction.validate()?;
    if transaction.durable != durable || transaction.member(owner).is_none() {
        return Err(invalid("transaction durability or participant mismatch"));
    }
    if record.excludes_readers()
        && record
            .writer()
            .is_none_or(|writer| writer.mode != crate::protocol::write_reservations::Mode::Reserved)
    {
        return Err(invalid(
            "durable reader exclusion requires a Reserved writer",
        ));
    }
    let limit = if durable {
        crate::limits::MAX_TRANSACTION_BYTES
    } else {
        MAX_VOLATILE_PREPARE_BYTES
    };
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit as u64)
        .serialized_size(&(crate::protocol::wire::VERSION, record))
        .map_err(|error| {
            Error::new(
                ErrorCode::Capacity,
                format!("transaction journal record: {error}"),
            )
        })?;
    if prior.is_some_and(|entry| entry.transaction != *transaction) {
        return Err(conflict("transaction ID reused with different descriptor"));
    }
    if prior
        .and_then(|entry| entry.participant.as_ref())
        .is_some_and(|p| !participant_codec::valid(p))
    {
        return Err(invalid("invalid prepared ownership metadata"));
    }
    let mut entry = prior.cloned().unwrap_or_else(|| Entry {
        transaction: transaction.clone(),
        begun: false,
        decision: None,
        participant: None,
    });
    let mut published = Vec::new();
    match record {
        Record::Begin(_) => {
            if owner != transaction.id.coordinator {
                return Err(invalid("Begin sent to non-coordinator"));
            }
            entry.begun = true;
        }
        Record::Prepare { rows, .. }
        | Record::PrepareWriter { rows, .. }
        | Record::PrepareExclusive { rows, .. }
        | Record::PrepareConnectionExclusive { rows, .. }
        | Record::PrepareCatalogs { rows, .. } => {
            let receipt = record.receipt();
            if let Some(receipt) = receipt {
                receipt.validate()?;
                if transaction.members.len() != 1
                    || transaction.id.coordinator != owner
                    || receipt
                        .request
                        .target
                        .as_ref()
                        .is_none_or(|target| target.owner != owner)
                {
                    return Err(invalid(
                        "gateway receipt requires its single owning participant",
                    ));
                }
            }
            let mut keys = BTreeMap::new();
            for row in rows {
                row.validate()?;
                if row.commit_time != transaction.commit_time
                    || keys.insert((row.table, &row.key), ()).is_some()
                    || record.writers().is_some_and(|writers| {
                        !writers.contains_key(u64::from(row.table), &row.key)
                    })
                {
                    return Err(invalid(
                        "prepared rows have repeated keys, a different timestamp or no catalog claim",
                    ));
                }
            }
            if let Some(participant) = &entry.participant {
                if participant.rows.as_ref() != Some(rows)
                    || participant.receipt.as_ref() != receipt
                    || participant.writer.as_ref() != record.writer()
                    || participant.reader_exclusion != record.excludes_readers()
                    || participant.connection_exclusion != record.excludes_connections()
                    || participant.writers.as_ref() != record.writers()
                {
                    return Err(conflict(
                        "prepared intent changed or transaction was aborted",
                    ));
                }
                if participant.outcome == Some(Outcome::Abort) {
                    return Err(conflict("transaction was aborted"));
                }
            } else {
                if entry.decision == Some(Outcome::Abort) {
                    return Err(conflict("coordinator has aborted this transaction"));
                }
                entry.participant = Some(Participant {
                    rows: Some(rows.clone()),
                    outcome: None,
                    receipt: receipt.cloned(),
                    writer: record.writer().cloned(),
                    reader_exclusion: record.excludes_readers(),
                    connection_exclusion: record.excludes_connections(),
                    writers: record.writers().cloned(),
                });
            }
        }
        Record::Decide { outcome, .. } => {
            if owner != transaction.id.coordinator || !entry.begun {
                return Err(invalid("decision has no registered coordinator"));
            }
            if entry.decision.is_some_and(|saved| saved != *outcome)
                || entry
                    .participant
                    .as_ref()
                    .and_then(|p| p.outcome)
                    .is_some_and(|saved| saved != *outcome)
            {
                return Err(conflict("transaction decision is immutable"));
            }
            entry.decision = Some(*outcome);
        }
        Record::Complete { outcome, .. } => {
            if owner == transaction.id.coordinator && entry.decision != Some(*outcome) {
                return Err(conflict("local completion lacks its coordinator decision"));
            }
            let participant = entry.participant.get_or_insert(Participant {
                rows: None,
                outcome: None,
                receipt: None,
                writer: None,
                reader_exclusion: false,
                connection_exclusion: false,
                writers: None,
            });
            if let Some(saved) = participant.outcome {
                if saved != *outcome {
                    return Err(conflict("participant outcome is immutable"));
                }
            } else {
                let phase = if participant.rows.is_some() {
                    core::Phase::Prepared
                } else {
                    core::Phase::Executing
                };
                let finished = core::finish(phase, outcome.decision(), true, true);
                if core::retains_protection(finished) {
                    return Err(conflict("Commit has no prepared intent"));
                }
                if *outcome == Outcome::Commit {
                    published = participant
                        .rows
                        .as_ref()
                        .expect("checked prepared intent")
                        .clone();
                }
                participant.outcome = Some(*outcome);
            }
        }
    }
    let changed = prior != Some(&entry);
    Ok(Transition {
        entry,
        rows: published,
        changed,
    })
}

/// Stable records survive process failure iff durable() is true. Lookup returns
/// the current authoritative prefix, never a stale replica snapshot. apply is
/// atomic with respect to competing decisions, and errors permit prior effects.
pub trait Journal: Send + Sync {
    fn durable(&self) -> bool;
    fn apply(&self, record: &Record) -> Result<Entry>;
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>>;
    fn entries(&self) -> Result<Vec<Entry>>;
}

/// Testing-only, in-memory transaction log. It obeys the same journal
/// transitions as LocalLog and ReplicatedLog but never advertises durability.
/// Native row effects are supplied by the participant adapter; isolated tests
/// use their own byte-level row oracle. Production configuration must select
/// a persistent backend; native test fixtures explicitly opt into volatile mode.
pub struct MemoryLog {
    owner: u32,
    entries: Mutex<BTreeMap<TransactionId, Entry>>,
}
impl MemoryLog {
    pub fn new(owner: u32) -> Self {
        Self {
            owner,
            entries: Mutex::new(BTreeMap::new()),
        }
    }
}
impl Journal for MemoryLog {
    fn durable(&self) -> bool {
        false
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        let mut entries = self.entries.lock();
        let id = record.transaction().id;
        let next = transition(self.owner, false, entries.get(&id), record)?;
        entries.insert(id, next.entry.clone());
        Ok(next.entry)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        Ok(self.entries.lock().get(&id).cloned())
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self.entries.lock().values().cloned().collect())
    }
}

impl crate::protocol::contracts::CommitLog for MemoryLog {
    fn append(&self, _: &[u8], _: CommitTime) -> Result<()> {
        Ok(())
    }
}

use crate::clock::distributed::CommitTime;
