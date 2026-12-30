//! Immutable transaction identities and the journal shared by 2PC adapters.
//! A journal acknowledgement means the selected durability policy is met.
//! Errors may follow a saved record: resolve by reading or repeating that record.
use crate::protocol::verified::{journal as policy, two_phase::Decision};
use crate::protocol::{
    redo::Row,
    sessions::{self, Sessions},
    wire::{Error, ErrorCode, GatewayReceipt, Result},
};
use bincode::Options;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: u32 = 3;
pub const MAX_VOLATILE_PREPARE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct TransactionId {
    pub coordinator: u32,
    pub worker: u32,
    pub incarnation: u64,
    pub attempt: u64,
    /// Zero unless the incarnation is a database session.
    pub token: sessions::Token,
}
impl TransactionId {
    pub fn session(&self) -> sessions::SessionKey {
        sessions::SessionKey {
            id: self.incarnation,
            token: self.token,
        }
    }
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
        receipt: Option<GatewayReceipt>,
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
    /// Exact redo until Complete, including Some(empty) for an empty Prepare.
    pub rows: Option<Vec<Row>>,
    pub outcome: Option<Outcome>,
    pub receipt: Option<GatewayReceipt>,
    /// After Complete only. An Abort preceding Prepare has neither representation.
    pub rows_digest: Option<[u8; 32]>,
}

/// Stable across replicas and independent of native padding and serde versions.
/// Preserve order, value presence (delete vs empty put) and all timestamp bits.
fn rows_digest(rows: &[Row]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"mako/prepared-rows/v1\0");
    hash.update((rows.len() as u64).to_be_bytes());
    for Row {
        table,
        key,
        value,
        commit_time,
    } in rows
    {
        hash.update(table.to_be_bytes());
        hash.update((key.len() as u64).to_be_bytes());
        hash.update(key);
        hash.update([u8::from(value.is_some())]);
        if let Some(value) = value {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value);
        }
        hash.update(commit_time.to_be_bytes());
    }
    hash.finalize().into()
}

impl Participant {
    fn compare(&self, rows: &[Row], receipt: &Option<GatewayReceipt>) -> policy::PayloadMatch {
        if self.receipt != *receipt {
            return policy::PayloadMatch::Different;
        }
        if self.rows.as_deref() == Some(rows) {
            policy::PayloadMatch::Exact
        } else if self
            .rows_digest
            .is_some_and(|saved| saved == rows_digest(rows))
        {
            policy::PayloadMatch::Digest
        } else {
            policy::PayloadMatch::Different
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub transaction: Transaction,
    pub begun: bool,
    pub decision: Option<Outcome>,
    pub participant: Option<Participant>,
}
impl Entry {
    pub(crate) fn policy_state(&self) -> policy::State {
        let has_rows = self.participant.as_ref().is_some_and(|p| p.rows.is_some());
        let has_digest = self
            .participant
            .as_ref()
            .is_some_and(|p| p.rows_digest.is_some());
        policy::State {
            begun: self.begun,
            intent: has_rows || has_digest,
            has_rows,
            has_digest,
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

    /// Check the representation read from a working database or checkpoint.
    /// A coordinator decision alone is not a completed local participant.
    pub fn validate(&self, owner: u32, durable: bool) -> Result<()> {
        self.transaction.validate()?;
        let coordinator = owner == self.transaction.id.coordinator;
        let state = self.policy_state();
        if self.transaction.durable != durable
            || self.transaction.member(owner).is_none()
            || !policy::valid(state)
            || (self.begun && !coordinator)
            || (!self.begun && self.participant.is_none())
        {
            return Err(invalid("invalid saved transaction state"));
        }
        if let Some(p) = &self.participant {
            if (p.outcome.is_none() && !state.has_rows)
                || (coordinator && p.outcome.is_some() && p.outcome != self.decision)
                || (p.receipt.is_some() && !state.intent)
            {
                return Err(invalid("invalid saved participant intent or outcome"));
            }
            validate_payload(
                owner,
                &self.transaction,
                p.rows.as_deref().unwrap_or_default(),
                p.receipt.as_ref(),
                true,
            )?;
        }
        Ok(())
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
            policy::matches_prepare(entry.policy_state(), p.compare(rows, receipt))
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

fn validate_payload(
    owner: u32,
    transaction: &Transaction,
    rows: &[Row],
    receipt: Option<&GatewayReceipt>,
    saved: bool,
) -> Result<()> {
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
    for row in rows {
        row.validate()?;
        if row.commit_time != transaction.commit_time {
            return Err(invalid("prepared rows have a different decision timestamp"));
        }
    }
    // Rows are saved and hashed in one order, each once. A retry in another
    // order is well formed. It conflicts with the saved vote like other rows.
    if !super::redo::is_sorted(rows) {
        let mut keys = BTreeSet::new();
        if saved || !rows.iter().all(|row| keys.insert((row.table, &row.key))) {
            return Err(invalid(
                "prepared rows are repeated or not in table and key order",
            ));
        }
    }
    Ok(())
}

/// Validate an operation before proposing it. Do not clone, hash or publish
/// the saved rows for a first Complete until the command actually applies.
pub fn preflight(owner: u32, durable: bool, prior: Option<&Entry>, record: &Record) -> Result<()> {
    checked_change(owner, durable, prior, record).map(|_| ())
}

fn checked_change(
    owner: u32,
    durable: bool,
    prior: Option<&Entry>,
    record: &Record,
) -> Result<(policy::State, policy::Change)> {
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
    // Payload/schema validation stays at the adapter boundary. All temporal
    // transition policy below is the canonical executable Verus implementation.
    if let Record::Prepare { rows, receipt, .. } = record {
        let first = prior.is_none_or(|entry| entry.participant.is_none());
        validate_payload(owner, transaction, rows, receipt.as_ref(), first)?;
    }
    let command = match record {
        Record::Begin(_) => policy::Command::Begin,
        Record::Prepare { .. } => policy::Command::Prepare,
        Record::Decide { outcome, .. } => policy::Command::Decide(outcome.decision()),
        Record::Complete { outcome, .. } => policy::Command::Complete(outcome.decision()),
    };
    let comparison = match record {
        Record::Prepare { rows, receipt, .. } => prior
            .and_then(|entry| entry.participant.as_ref())
            .map_or(policy::PayloadMatch::Different, |p| {
                p.compare(rows, receipt)
            }),
        _ => policy::PayloadMatch::Different,
    };
    let before = prior.map_or_else(policy::empty, Entry::policy_state);
    let change = policy::transition(
        before,
        command,
        owner == transaction.id.coordinator,
        comparison,
    )
    .ok_or_else(|| match record {
        Record::Begin(_) if owner != transaction.id.coordinator => {
            invalid("Begin sent to non-coordinator")
        }
        Record::Decide { .. } if owner != transaction.id.coordinator || !before.begun => {
            invalid("decision has no registered coordinator")
        }
        _ => conflict("journal transition conflicts with saved intent or terminal outcome"),
    })?;
    Ok((before, change))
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
    let (before, change) = checked_change(owner, durable, prior, record)?;
    let transaction = record.transaction();
    let mut entry = prior.cloned().unwrap_or_else(|| Entry {
        transaction: transaction.clone(),
        begun: false,
        decision: None,
        participant: None,
    });
    let mut published = Vec::new();
    match record {
        Record::Begin(_) => entry.begun = change.next.begun,
        Record::Prepare { rows, receipt, .. } => {
            if !before.intent {
                entry.participant = Some(Participant {
                    rows: Some(rows.clone()),
                    outcome: None,
                    receipt: receipt.clone(),
                    rows_digest: None,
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
                rows_digest: None,
            });
            let rows = participant.rows.take();
            if let Some(rows) = &rows {
                participant.rows_digest = Some(rows_digest(rows));
            }
            if change.publish {
                published = rows.expect("checked prepared intent");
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
    running: Option<sessions::Running>,
    state: Mutex<Volatile>,
}
#[derive(Default)]
struct Volatile {
    entries: BTreeMap<TransactionId, Entry>,
    sessions: sessions::Book,
    position: u64,
}
mod memory;
impl MemoryLog {
    pub fn new(owner: u32) -> Self {
        Self::for_database(owner, false)
    }
    pub fn for_database(owner: u32, single: bool) -> Self {
        Self {
            owner,
            running: single.then(sessions::Running::default),
            state: Mutex::new(Volatile {
                sessions: sessions::Book::for_database(single),
                ..Volatile::default()
            }),
        }
    }
}
impl Journal for MemoryLog {
    fn durable(&self) -> bool {
        false
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        let mut state = self.state.lock();
        let id = record.transaction().id;
        let staged = if let Some(running) = &self.running {
            let position = state.next()?;
            let stamp = running.stamp(id, sessions::now_ms()?);
            let delta = state
                .sessions
                .record(&state.entries, record, stamp, position)?;
            Some((position, delta))
        } else {
            None
        };
        let prior = match &staged {
            Some((_, delta)) => delta.prior(&state.entries, id),
            None => state.entries.get(&id),
        };
        let next = transition(self.owner, false, prior, record)?;
        if let Some((position, delta)) = staged {
            state.publish(position, delta, Some(&next.entry));
        }
        state.entries.insert(id, next.entry.clone());
        Ok(next.entry)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        let mut state = self.state.lock();
        if let Some(running) = &self.running {
            state.expire(
                running,
                id.incarnation,
                sessions::EndSession::Idle(sessions::now_ms()?),
            )?;
            state.sessions.check_lookup(id)?;
            running.check_read_prefix(id.incarnation, id.attempt)?;
        }
        Ok(state.entries.get(&id).cloned())
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        if self.running.is_some() {
            self.expire_idle()?;
        }
        Ok(self.state.lock().entries.values().cloned().collect())
    }
}

impl crate::protocol::contracts::CommitLog for MemoryLog {
    fn sessions(&self) -> Option<&dyn Sessions> {
        self.running.as_ref()?;
        Some(self)
    }
    fn gateway_receipt_for(
        &self,
        session: sessions::SessionKey,
        request: &super::wire::GatewayRequest,
    ) -> Result<Option<super::wire::GatewayResponse>> {
        let mut state = self.state.lock();
        if let Some(running) = &self.running {
            state.expire(
                running,
                session.id,
                sessions::EndSession::Idle(sessions::now_ms()?),
            )?;
        }
        state.sessions.check_receipt(session, request)?;
        if let Some(running) = &self.running {
            running.check_read_prefix(session.id, request.sequence)?;
        }
        // Volatile logs have no separate receipt cache. Look up the checked
        // number directly, never by scanning for a matching bare ID.
        let receipt = state
            .sessions
            .registered(session.id, request.sequence)
            .and_then(|id| state.entries.get(&id))
            .and_then(|entry| entry.participant.as_ref())
            .filter(|p| p.outcome == Some(Outcome::Commit))
            .and_then(|p| p.receipt.as_ref());
        match receipt {
            Some(saved) if &saved.request == request => Ok(Some(saved.response.clone())),
            Some(_) => Err(invalid("gateway request identity reused")),
            None => Ok(None),
        }
    }
    fn append(&self, _: &[u8], _: CommitTime) -> Result<()> {
        Ok(())
    }
}

use crate::clock::distributed::CommitTime;
