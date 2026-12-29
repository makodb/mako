//! Derived protocol state for engines whose rows recover from checkpoint + log.
//! This index stores protocol records and replay identities, never a live user
//! row map. Its position is volatile; after process loss it starts at the last
//! checkpoint actually restored, regardless of any previous process's progress.
use crate::history::Retained;
use crate::wire::{Error, ErrorCode, GatewayReceipt, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::{
    journal::{self, Entry, Record, TransactionId},
    redo::Row,
};

// Identify the journal representation even on a cut with only Begin records
// or no-ops. Keep this local to persistent application metadata, independent
// of the RPC and command encodings and the native database format number.
const JOURNAL_LAYOUT: [u8; 4] = *b"TXNH";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Position {
    pub index: u64,
    pub term: u64,
}
impl From<raft_host::Position> for Position {
    fn from(p: raft_host::Position) -> Self {
        Self {
            index: p.index,
            term: p.term,
        }
    }
}
impl From<Position> for raft_host::Position {
    fn from(p: Position) -> Self {
        Self {
            index: p.index,
            term: p.term,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Index {
    pub position: Position,
    pub fingerprints: BTreeMap<u64, (u64, [u8; 32])>,
    pub transactions: BTreeMap<TransactionId, Entry>,
    pub receipts: BTreeMap<(u64, u64), GatewayReceipt>,
    pub history: Retained,
    /// This secondary index includes empty prepares and votes whose decision
    /// is already durable but whose participant has not yet completed.
    #[serde(skip)]
    unfinished: std::collections::BTreeSet<(MakoTimestamp, TransactionId)>,
    /// Rows of saved, unfinished transactions. Derived from `transactions`.
    #[serde(skip)]
    owned: HashMap<u16, HashMap<Vec<u8>, TransactionId>>,
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Fatal, message)
}
pub(crate) struct Change {
    pub position: Position,
    fingerprint: [u8; 32],
    pub rows: Vec<Row>,
    entry: Option<Entry>,
    receipt: Option<GatewayReceipt>,
    pub history: Option<Retained>,
    duplicate: bool,
}
impl Change {
    pub fn table_ids(&self) -> Vec<u16> {
        self.rows
            .iter()
            .map(|row| row.table)
            .chain(
                self.entry
                    .iter()
                    .flat_map(|entry| entry.participant.iter())
                    .flat_map(|p| p.rows.iter().flatten())
                    .map(|row| row.table),
            )
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}
impl Index {
    /// A group entry uses the shared log position for its receipt, even
    /// though this index and its predecessor use dense local positions.
    pub(super) fn ordered_fingerprint(
        &self,
        local: Position,
        shared: raft_host::Position,
        entry: raft_host::OrderedEntry<'_>,
    ) -> Result<[u8; 32]> {
        let previous = if entry.data().is_none() && local.index > 1 {
            self.fingerprints
                .get(&(local.index - 1))
                .ok_or_else(|| invalid("missing preceding application receipt"))?
                .1
        } else {
            [0; 32]
        };
        Ok(entry.fingerprint(shared, previous))
    }

    fn next(&self, position: Position, fingerprint: [u8; 32]) -> Result<Change> {
        if position.index == 0 || position.term == 0 {
            return Err(invalid("zero application position"));
        }
        let duplicate = position.index <= self.position.index;
        if duplicate {
            if self.fingerprints.get(&position.index) != Some(&(position.term, fingerprint)) {
                return Err(invalid("changed command at an applied position"));
            }
        } else if self.position.index.checked_add(1) != Some(position.index)
            || position.term < self.position.term
        {
            return Err(invalid("application gap or regressing term"));
        }
        Ok(Change {
            position,
            fingerprint,
            rows: Vec::new(),
            entry: None,
            receipt: None,
            history: None,
            duplicate,
        })
    }
    pub fn no_op(&self, position: Position, fingerprint: [u8; 32]) -> Result<Change> {
        self.next(position, fingerprint)
    }
    pub fn journal(
        &self,
        position: Position,
        fingerprint: [u8; 32],
        owner: u32,
        durable: bool,
        record: &Record,
    ) -> Result<Change> {
        let mut change = self.next(position, fingerprint)?;
        if change.duplicate {
            return Ok(change);
        }
        let prior = self.transactions.get(&record.transaction().id);
        let next = match journal::transition(owner, durable, prior, record) {
            Ok(next) => next,
            // A losing compare-and-set is still an applied log record. Its
            // caller checks acknowledgement against the retained first decision.
            Err(error) if error.code == ErrorCode::Conflict && prior.is_some() => {
                journal::Transition {
                    entry: prior.unwrap().clone(),
                    rows: Vec::new(),
                    changed: false,
                }
            }
            Err(error) => return Err(error),
        };
        if next.entry.unresolved()
            && !prior.is_some_and(Entry::unresolved)
            && !sto_rocksdb::history::above_cutoff(
                self.history.cutoff,
                next.entry.transaction.commit_time.timestamp(),
            )
        {
            return Err(invalid("journal introduced a vote below the history floor"));
        }
        if let Some(participant) = &next.entry.participant {
            if participant.outcome == Some(journal::Outcome::Commit) {
                if let Some(receipt) = &participant.receipt {
                    self.check_receipt(receipt)?;
                    change.receipt = Some(receipt.clone());
                }
            }
        }
        change.rows = next.rows;
        change.entry = Some(next.entry);
        Ok(change)
    }

    fn check_receipt(&self, receipt: &GatewayReceipt) -> Result<()> {
        if self
            .receipts
            .get(&(receipt.request.client, receipt.request.sequence))
            .is_some_and(|prior| prior != receipt)
        {
            return Err(invalid("gateway receipt identity changed"));
        }
        Ok(())
    }
    /// Caller first publishes the complete engine effect or retains its exact
    /// committed overlay behind a publication barrier. Failure must fence; it
    /// must never discard a committed effect and advance this index alone.
    pub fn publish(&mut self, change: Change) {
        if change.duplicate {
            return;
        }
        if let Some(history) = change.history {
            self.history = history;
        }
        if let Some(entry) = change.entry {
            sto_core::clock::distributed::global_distributed()
                .observe(entry.transaction.commit_time.timestamp());
            let id = entry.transaction.id;
            let unfinished = entry.unresolved();
            let prior = self.transactions.insert(id, entry);
            let was_unfinished = prior.as_ref().is_some_and(Entry::unresolved);
            if unfinished && !was_unfinished {
                self.own(id);
            } else if let (Some(prior), true) = (prior, was_unfinished && !unfinished) {
                self.unfinished
                    .remove(&(prior.transaction.commit_time.timestamp(), id));
                for row in prior.participant.into_iter().flat_map(|p| p.rows).flatten() {
                    // Only its own claim. See `own`.
                    if let Some(table) = self.owned.get_mut(&row.table) {
                        if table.get(&row.key) == Some(&id) {
                            table.remove(&row.key);
                        }
                    }
                }
            }
        }
        if let Some(receipt) = change.receipt {
            self.receipts
                .insert((receipt.request.client, receipt.request.sequence), receipt);
        }
        self.fingerprints.insert(
            change.position.index,
            (change.position.term, change.fingerprint),
        );
        self.position = change.position;
    }
    /// Applying never refuses a committed record, so the first claim stays.
    fn own(&mut self, id: TransactionId) {
        self.unfinished.insert((
            self.transactions[&id].transaction.commit_time.timestamp(),
            id,
        ));
        let saved = self.transactions[&id].participant.as_ref();
        for row in saved.into_iter().flat_map(|p| p.rows.iter()).flatten() {
            let table = self.owned.entry(row.table).or_default();
            table.entry(row.key.clone()).or_insert(id);
        }
    }
    pub fn check_history(&self, mark: mako_storage_api::HistoryMark) -> Result<()> {
        self.history.check(mark, self.position.index, |index| {
            self.fingerprints
                .get(&index)
                .copied()
                .ok_or_else(|| Error::new(ErrorCode::Corruption, "missing history receipt"))
        })
    }

    pub fn oldest_unfinished(&self) -> Option<MakoTimestamp> {
        self.unfinished.first().map(|(time, _)| *time)
    }
    /// A first vote may not pass a saved vote that is still unfinished. The
    /// earlier one will install at its own, older time.
    pub fn check_unowned(&self, rows: &[Row]) -> Result<()> {
        let owned = |row: &Row| {
            let table = self.owned.get(&row.table);
            table.is_some_and(|table| table.contains_key(&row.key))
        };
        if rows.iter().any(owned) {
            return Err(Error::new(
                ErrorCode::Conflict,
                "row belongs to a saved, unfinished transaction",
            ));
        }
        Ok(())
    }
    pub fn validate(&self, owner: u32, durable: bool) -> Result<()> {
        if (self.position.index == 0) != (self.position.term == 0) {
            return Err(invalid("invalid checkpoint position"));
        }
        if self.fingerprints.len() as u64 != self.position.index {
            return Err(invalid("incomplete checkpoint replay identities"));
        }
        for (offset, (index, (term, _))) in self.fingerprints.iter().enumerate() {
            if *index != offset as u64 + 1 || *term == 0 || *term > self.position.term {
                return Err(invalid("invalid checkpoint replay prefix"));
            }
        }
        if self.position.index != 0
            && self.fingerprints.get(&self.position.index).map(|v| v.0) != Some(self.position.term)
        {
            return Err(invalid("checkpoint head term mismatch"));
        }
        for (id, entry) in &self.transactions {
            entry.validate(owner, durable)?;
            if id != &entry.transaction.id {
                return Err(invalid("checkpoint transaction identity mismatch"));
            }
            if let Some(participant) = &entry.participant {
                if let (Some(journal::Outcome::Commit), Some(receipt)) =
                    (participant.outcome, &participant.receipt)
                {
                    let key = (receipt.request.client, receipt.request.sequence);
                    if self.receipts.get(&key) != Some(receipt) {
                        return Err(invalid("checkpoint lost committed gateway receipt"));
                    }
                }
            }
        }
        for (key, receipt) in &self.receipts {
            receipt.validate()?;
            if *key != (receipt.request.client, receipt.request.sequence) {
                return Err(invalid("checkpoint receipt key mismatch"));
            }
        }
        Ok(())
    }
}

impl From<Position> for mako_storage_api::LogPosition {
    fn from(p: Position) -> Self {
        Self {
            index: p.index,
            term: p.term,
        }
    }
}
impl From<mako_storage_api::LogPosition> for Position {
    fn from(p: mako_storage_api::LogPosition) -> Self {
        Self {
            index: p.index,
            term: p.term,
        }
    }
}
pub(crate) fn metadata_key<T: Serialize>(kind: u8, key: &T) -> Result<Vec<u8>> {
    let mut result = vec![kind];
    result.extend(crate::wire::encode(key)?);
    Ok(result)
}
impl Change {
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    pub fn metadata(&self) -> Result<mako_storage_api::Metadata> {
        if self.duplicate {
            return Ok(Vec::new());
        }
        let mut metadata = vec![
            (
                vec![0],
                crate::wire::encode(&(JOURNAL_LAYOUT, self.position))?,
            ),
            (
                metadata_key(1, &self.position.index)?,
                crate::wire::encode(&(self.position.term, self.fingerprint))?,
            ),
        ];
        if let Some(history) = self.history {
            metadata.push((vec![4], crate::wire::encode(&history)?));
        }
        if let Some(entry) = &self.entry {
            metadata.push((
                metadata_key(2, &entry.transaction.id)?,
                crate::wire::encode(entry)?,
            ));
        }
        if let Some(receipt) = &self.receipt {
            metadata.push((
                metadata_key(3, &(receipt.request.client, receipt.request.sequence))?,
                crate::wire::encode(receipt)?,
            ));
        }
        Ok(metadata)
    }
}
/// Both read-only ownership checks and full recovery authenticate the
/// same layout tag before interpreting the applied position.
pub(crate) fn decode_head(value: &[u8]) -> Result<Position> {
    let (layout, head): ([u8; 4], Position) = crate::wire::decode(value)
        .map_err(|_| invalid("unsupported or corrupt transaction journal layout"))?;
    if layout != JOURNAL_LAYOUT {
        return Err(invalid("unsupported transaction journal layout"));
    }
    Ok(head)
}

impl Index {
    pub fn from_metadata(
        metadata: mako_storage_api::Metadata,
        position: mako_storage_api::LogPosition,
        owner: u32,
        durable: bool,
    ) -> Result<Self> {
        if position.index == 0 && !metadata.is_empty() {
            return Err(invalid("transaction metadata without an applied position"));
        }
        let mut result = Self::default();
        for (key, value) in metadata {
            match key.first() {
                Some(0) if key.len() == 1 => {
                    let head = decode_head(&value)?;
                    if head.index == 0 || result.position.index != 0 {
                        return Err(invalid("invalid or repeated transaction journal head"));
                    }
                    result.position = head;
                }
                Some(1) => {
                    let id: u64 = crate::wire::decode(&key[1..])?;
                    if key != metadata_key(1, &id)?
                        || result
                            .fingerprints
                            .insert(id, crate::wire::decode(&value)?)
                            .is_some()
                    {
                        return Err(invalid("invalid persistent prefix key"));
                    }
                }
                Some(2) => {
                    let entry: Entry = crate::wire::decode(&value)?;
                    if key != metadata_key(2, &entry.transaction.id)?
                        || result
                            .transactions
                            .insert(entry.transaction.id, entry)
                            .is_some()
                    {
                        return Err(invalid("invalid persistent transaction key"));
                    }
                }
                Some(3) => {
                    let receipt: GatewayReceipt = crate::wire::decode(&value)?;
                    let id = (receipt.request.client, receipt.request.sequence);
                    if key != metadata_key(3, &id)? || result.receipts.insert(id, receipt).is_some()
                    {
                        return Err(invalid("invalid persistent receipt key"));
                    }
                }
                Some(4) if key.len() == 1 && result.history == Retained::default() => {
                    result.history = Retained::decode(&value)?;
                }
                _ => return Err(invalid("unknown protocol metadata key")),
            }
        }
        if result.position != position.into() {
            return Err(invalid(
                "rows and protocol metadata have different applied positions",
            ));
        }
        result.validate(owner, durable)?;
        let unfinished = result.transactions.iter().filter(|(_, e)| e.unresolved());
        for id in unfinished.map(|(id, _)| *id).collect::<Vec<_>>() {
            result.own(id);
        }
        if !sto_rocksdb::history::accept_cutoff(
            MakoTimestamp::ZERO,
            result.history.cutoff,
            result.oldest_unfinished(),
        ) {
            return Err(invalid("history cutoff passes an unfinished vote"));
        }
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) mod tests;
