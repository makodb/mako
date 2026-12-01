//! Immutable transaction identities and the journal shared by 2PC adapters.
//! A journal acknowledgement means the selected durability policy is met.
//! Errors may follow a saved record: resolve by reading or repeating that record.
use crate::protocol::verified::{journal as policy, two_phase::Decision};
use crate::protocol::{
    redo::Row,
    wire::{Error, ErrorCode, Result},
};
use bincode::Options;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

#[expect(
    clippy::large_enum_variant,
    reason = "Journal commands own their bounded payloads and are passed by reference"
)]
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
}
impl Record {
    pub fn transaction(&self) -> &Transaction {
        match self {
            Self::Begin(transaction)
            | Self::Prepare { transaction, .. }
            | Self::Decide { transaction, .. }
            | Self::Complete { transaction, .. } => transaction,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    /// None is an Abort tombstone created before Prepare arrived.
    pub rows: Option<Vec<Row>>,
    pub outcome: Option<Outcome>,
    pub receipt: Option<crate::protocol::wire::GatewayReceipt>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub transaction: Transaction,
    pub begun: bool,
    pub decision: Option<Outcome>,
    pub participant: Option<Participant>,
}
impl Entry {
    fn policy_state(&self) -> policy::State {
        policy::State {
            begun: self.begun,
            intent: self.participant.as_ref().is_some_and(|p| p.rows.is_some()),
            decision: self.decision.map_or(Decision::Pending, Outcome::decision),
            outcome: self
                .participant
                .as_ref()
                .and_then(|p| p.outcome)
                .map_or(Decision::Pending, Outcome::decision),
        }
    }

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
    if entry.transaction != *record.transaction() {
        return Err(conflict("transaction ID belongs to another descriptor"));
    }
    let matches = match record {
        Record::Begin(_) => entry.begun,
        Record::Prepare { rows, receipt, .. } => entry.participant.as_ref().is_some_and(|p| {
            p.rows.as_ref() == Some(rows)
                && p.receipt == *receipt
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
    let mut entry = prior.cloned().unwrap_or_else(|| Entry {
        transaction: transaction.clone(),
        begun: false,
        decision: None,
        participant: None,
    });
    // Payload/schema validation stays at the adapter boundary. All temporal
    // transition policy below is the canonical executable Verus implementation.
    if let Record::Prepare { rows, receipt, .. } = record {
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
            {
                return Err(invalid(
                    "prepared rows have repeated keys or a different decision timestamp",
                ));
            }
        }
    }
    let command = match record {
        Record::Begin(_) => policy::Command::Begin,
        Record::Prepare { .. } => policy::Command::Prepare,
        Record::Decide { outcome, .. } => policy::Command::Decide(outcome.decision()),
        Record::Complete { outcome, .. } => policy::Command::Complete(outcome.decision()),
    };
    let exact_intent = match record {
        Record::Prepare { rows, receipt, .. } => entry
            .participant
            .as_ref()
            .is_some_and(|p| p.rows.as_ref() == Some(rows) && p.receipt == *receipt),
        _ => false,
    };
    let before = entry.policy_state();
    let change = policy::transition(
        before,
        command,
        owner == transaction.id.coordinator,
        exact_intent,
    )
    .ok_or_else(|| match record {
        Record::Begin(_) if owner != transaction.id.coordinator => {
            invalid("Begin sent to non-coordinator")
        }
        Record::Decide { .. } if owner != transaction.id.coordinator || !entry.begun => {
            invalid("decision has no registered coordinator")
        }
        _ => conflict("journal transition conflicts with saved intent or terminal outcome"),
    })?;
    let mut published = Vec::new();
    match record {
        Record::Begin(_) => entry.begun = change.next.begun,
        Record::Prepare { rows, receipt, .. } => {
            if !before.intent {
                entry.participant = Some(Participant {
                    rows: Some(rows.clone()),
                    outcome: None,
                    receipt: receipt.clone(),
                });
            }
        }
        Record::Decide { outcome, .. } => {
            entry.decision = Some(*outcome);
        }
        Record::Complete { outcome, .. } => {
            let participant = entry.participant.get_or_insert(Participant {
                rows: None,
                outcome: None,
                receipt: None,
            });
            if change.publish {
                published = participant
                    .rows
                    .as_ref()
                    .expect("checked prepared intent")
                    .clone();
            }
            participant.outcome = Some(*outcome);
        }
    }
    debug_assert_eq!(entry.policy_state(), change.next);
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
