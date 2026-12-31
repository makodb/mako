//! Derived protocol state for engines whose rows recover from checkpoint + log.
//! This index stores protocol records and replay identities, never a live user
//! row map. Its position is volatile; after process loss it starts at the last
//! checkpoint actually restored, regardless of any previous process's progress.
use crate::history::SavedHistory;
use crate::wire::{Error, ErrorCode, GatewayReceipt, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::{
    journal::{self, Entry, Record, TransactionId},
    redo::Row,
    sessions,
};
mod session;

// Identify the journal representation even on a cut with only Begin records
// or no-ops. Keep this local to persistent application metadata, independent
// of the RPC and command encodings and the native database format number.
pub(crate) const HISTORY_KEY: u8 = 7;
const JOURNAL_LAYOUT: [u8; 4] = *b"TXNS";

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
type Backing = Arc<dyn mako_storage_api::PersistentApplication>;
type Receipt = (u64, [u8; 32]);

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Index {
    pub position: Position,
    /// Zero for the original untrimmed log, otherwise the cumulative receipt
    /// at this position is the first retained entry.
    pub base: u64,
    pub fingerprints: BTreeMap<u64, Receipt>,
    /// Direct hosts keep the head and any receipts awaiting materialization.
    /// Earlier receipts remain in the working generation until its atomic trim.
    #[serde(skip)]
    backing: Option<(Backing, usize)>,
    pub transactions: BTreeMap<TransactionId, Entry>,
    pub receipts: BTreeMap<(u64, u64), GatewayReceipt>,
    pub history: SavedHistory,
    /// This secondary index includes empty prepares and votes whose decision
    /// is already durable but whose participant has not yet completed.
    #[serde(skip)]
    unfinished: std::collections::BTreeSet<(MakoTimestamp, TransactionId)>,
    /// Rows of saved, unfinished transactions. Derived from `transactions`.
    #[serde(skip)]
    owned: HashMap<u16, HashMap<Vec<u8>, TransactionId>>,
    pub sessions: sessions::Book,
    pub clock_floor: Option<MakoTimestamp>,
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
    session: sessions::Change,
    clock_floor: Option<MakoTimestamp>,
    pub history: Option<SavedHistory>,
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
        Ok(entry.fingerprint(shared, self.predecessor(local)?))
    }

    pub(super) fn fingerprint(&self, index: u64) -> Result<Option<Receipt>> {
        if let Some(saved) = self.fingerprints.get(&index) {
            return Ok(Some(*saved));
        }
        if let Some((application, _)) = &self.backing {
            if (self.base.max(1)..=self.position.index).contains(&index) {
                let bytes = application
                    .metadata_value(&receipt_key(index))
                    .map_err(crate::storage::engine)?
                    .ok_or_else(|| crate::log::ownership::corrupt("missing applied journal fingerprint"))?;
                return crate::wire::decode(&bytes).map(Some).map_err(crate::log::ownership::corrupt);
            }
        }
        Ok(None)
    }

    pub(super) fn matches_range(&self, other: &Self, first: u64, last: u64) -> Result<bool> {
        for index in first.max(1)..=last {
            let saved = self.fingerprint(index)?;
            if saved.is_none() || saved != other.fingerprint(index)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn predecessor(&self, local: Position) -> Result<[u8; 32]> {
        if local.index > 1 {
            self.fingerprint(local.index - 1)?
                .map(|receipt| receipt.1)
                .ok_or_else(|| invalid("missing preceding application receipt"))
        } else {
            Ok([0; 32])
        }
    }

    fn next(&self, position: Position, fingerprint: [u8; 32]) -> Result<Change> {
        if position.index == 0 || position.term == 0 {
            return Err(invalid("zero application position"));
        }
        let duplicate = position.index <= self.position.index;
        if duplicate {
            if self.fingerprint(position.index)? != Some((position.term, fingerprint)) {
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
            session: self.sessions.unchanged(),
            clock_floor: self.clock_floor,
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
        stamp: sessions::Stamp,
    ) -> Result<Change> {
        let mut change = self.next(position, fingerprint)?;
        if change.duplicate {
            return Ok(change);
        }
        change.session =
            match self
                .sessions
                .record(&self.transactions, record, stamp, position.index)
            {
                Ok(delta) => delta,
                Err(e) if session::lost_race(&e) => return Ok(change),
                Err(e) => return Err(e),
            };
        let prior = change
            .session
            .prior(&self.transactions, record.transaction().id);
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
                self.history.record.cutoff,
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
        change.clock_floor = self
            .clock_floor
            .max(Some(next.entry.transaction.commit_time.timestamp()));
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
        self.clock_floor = change.clock_floor;
        self.publish_session(change.session, change.entry.as_ref());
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
        if let Some((_, keep)) = &self.backing {
            if self.fingerprints.len() > *keep {
                self.fingerprints.pop_first();
            }
        }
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
    pub fn check_history(&self, mark: mako_storage_api::HistoryEvidence) -> Result<()> {
        self.history.check(mark, self.position.into(), self.base, |index| {
            self.fingerprint(index)?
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
    fn validate(&self, owner: u32, durable: bool, receipts: ReceiptSpan) -> Result<()> {
        receipts.check(self.base, self.position)?;
        for (id, entry) in &self.transactions {
            entry.validate(owner, durable)?;
            if self.clock_floor < Some(entry.transaction.commit_time.timestamp()) {
                return Err(invalid("clock floor behind saved transaction"));
            }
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
            self.validate_receipt(receipt)?;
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
/// Receipt keys sort in application order for atomic DeleteRange. The value
/// and the other key kinds continue to use the ordinary wire encoding.
pub(crate) fn receipt_key(index: u64) -> Vec<u8> {
    [&[1][..], &index.to_be_bytes()].concat()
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
                crate::wire::encode(&(
                    JOURNAL_LAYOUT,
                    self.position,
                    self.session.header,
                    self.clock_floor,
                ))?,
            ),
            (
                receipt_key(self.position.index),
                crate::wire::encode(&(self.position.term, self.fingerprint))?,
            ),
        ];
        if let Some(history) = self.history {
            metadata.push((vec![HISTORY_KEY], history.encode()?));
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
        self.session_metadata(&mut metadata)?;
        Ok(metadata)
    }
}
/// Both read-only ownership checks and full recovery authenticate the
/// same layout tag before interpreting the applied position.
pub(crate) fn decode_head(
    value: &[u8],
) -> Result<(Position, sessions::Header, Option<MakoTimestamp>)> {
    let (layout, head, sessions, floor): (
        [u8; 4],
        Position,
        sessions::Header,
        Option<MakoTimestamp>,
    ) = crate::wire::decode(value)
        .map_err(|_| invalid("unsupported or corrupt transaction journal layout"))?;
    if layout != JOURNAL_LAYOUT {
        return Err(invalid("unsupported transaction journal layout"));
    }
    Ok((head, sessions, floor))
}

/// The big-endian receipt suffix is dense, so checking the first index,
/// every step, the final term and the exact length needs only the prior row.
#[derive(Default)]
struct ReceiptSpan {
    first: u64,
    count: u64,
    last: Option<(u64, Receipt)>,
}

impl ReceiptSpan {
    fn push(&mut self, index: u64, receipt: Receipt) -> Result<()> {
        if index == 0 || receipt.0 == 0 || self.last.is_some_and(|(prior, (term, _))| {
            prior.checked_add(1) != Some(index) || term > receipt.0
        }) {
            return Err(invalid("invalid checkpoint replay prefix"));
        }
        if self.last.is_none() {
            self.first = index;
        }
        self.last = Some((index, receipt));
        self.count += 1;
        Ok(())
    }

    fn check(&self, base: u64, position: Position) -> Result<()> {
        if (position.index == 0) != (position.term == 0) {
            return Err(invalid("invalid checkpoint position"));
        }
        if !raft_host::retention::valid_span(base, position.index, self.count)
            || (self.count != 0 && self.first != base.max(1))
        {
            return Err(invalid("incomplete checkpoint replay identities"));
        }
        if self.last.is_some_and(|(index, (term, _))| (index, term) != (position.index, position.term)) {
            return Err(invalid("checkpoint head term mismatch"));
        }
        Ok(())
    }
}

/// Consume the receipt run in order. Other keys are the actual transaction,
/// session and history state needed to resume applying commands.
#[derive(Default)]
pub(super) struct MetadataReader {
    metadata: mako_storage_api::Metadata,
    receipts: ReceiptSpan,
    error: Option<Error>,
}

impl MetadataReader {
    pub(super) fn visit(&mut self, key: &[u8], value: &[u8]) -> bool {
        if let Some(suffix) = key.strip_prefix(&[1]) {
            self.error = (|| {
                let id = u64::from_be_bytes(suffix.try_into()
                    .map_err(|_| invalid("invalid persistent prefix key"))?);
                self.receipts.push(id, crate::wire::decode(value)?)
            })().err();
        } else {
            self.metadata.push((key.to_vec(), value.to_vec()));
        }
        self.error.is_none()
    }

    pub(super) fn check_receipts(self, base: u64, position: Position) -> Result<()> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.receipts.check(base, position)
    }

    pub(super) fn finish(
        self,
        position: mako_storage_api::LogPosition,
        owner: u32,
        durable: bool,
        single: bool,
    ) -> Result<Index> {
        if let Some(error) = self.error {
            return Err(error);
        }
        Index::decode(self.metadata, position, owner, durable, single, Some(self.receipts))
    }
}

impl Index {
    pub(super) fn from_live(
        application: &Backing,
        position: mako_storage_api::LogPosition,
        owner: u32,
        durable: bool,
        single: bool,
        keep: Option<usize>,
    ) -> Result<Self> {
        let Some(keep) = keep else {
            let metadata = application.metadata().map_err(crate::storage::engine)?;
            return Self::from_metadata(metadata, position, owner, durable, single)
                .map_err(crate::log::ownership::corrupt);
        };
        let mut reader = MetadataReader::default();
        application.visit_metadata(&mut |k, v| reader.visit(k, v)).map_err(crate::storage::engine)?;
        let mut index = reader.finish(position, owner, durable, single)
            .map_err(crate::log::ownership::corrupt)?;
        index.backing = Some((application.clone(), keep.max(1)));
        Ok(index)
    }

    pub fn from_metadata(
        metadata: mako_storage_api::Metadata,
        position: mako_storage_api::LogPosition,
        owner: u32,
        durable: bool,
        single: bool,
    ) -> Result<Self> {
        Self::decode(metadata, position, owner, durable, single, None)
    }

    fn decode(
        metadata: mako_storage_api::Metadata,
        position: mako_storage_api::LogPosition,
        owner: u32,
        durable: bool,
        single: bool,
        streamed: Option<ReceiptSpan>,
    ) -> Result<Self> {
        if position.index == 0 && !metadata.is_empty() {
            return Err(invalid("transaction metadata without an applied position"));
        }
        let mut result = Self {
            sessions: sessions::Book::for_database(single),
            ..Self::default()
        };
        for (key, value) in metadata {
            match key.first() {
                Some(0) if key.len() == 1 => {
                    let (head, header, clock) = decode_head(&value)?;
                    if head.index == 0 || result.position.index != 0 {
                        return Err(invalid("invalid or repeated transaction journal head"));
                    }
                    result.position = head;
                    result.sessions.header = header;
                    result.clock_floor = clock;
                }
                Some(6) if key.len() == 1 && result.base == 0 => {
                    result.base = u64::from_be_bytes(value.as_slice().try_into()
                        .map_err(|_| invalid("invalid checkpoint receipt boundary"))?);
                    if result.base == 0 {
                        return Err(invalid("empty checkpoint receipt boundary"));
                    }
                }
                Some(1) => {
                    let id = u64::from_be_bytes(key[1..].try_into()
                        .map_err(|_| invalid("invalid persistent prefix key"))?);
                    if result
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
                Some(4) => {
                    let id: u64 = crate::wire::decode(&key[1..])?;
                    if key != metadata_key(4, &id)?
                        || result
                            .sessions
                            .live
                            .insert(id, crate::wire::decode(&value)?)
                            .is_some()
                    {
                        return Err(invalid("invalid persistent session key"));
                    }
                }
                Some(5) => {
                    let id: (u64, u64) = crate::wire::decode(&key[1..])?;
                    let reply = crate::wire::decode(&value)?;
                    if key != metadata_key(5, &id)?
                        || result.sessions.replies.insert(id, reply).is_some()
                    {
                        return Err(invalid("invalid persistent gateway reply key"));
                    }
                }
                Some(&HISTORY_KEY) if key.len() == 1 && result.history == SavedHistory::default() => {
                    result.history = SavedHistory::decode(&value)?;
                }
                _ => return Err(invalid("unknown protocol metadata key")),
            }
        }
        if result.position != position.into() {
            return Err(invalid(
                "rows and protocol metadata have different applied positions",
            ));
        }
        result
            .sessions
            .restore(&result.transactions, result.position.index)?;
        let receipts = match streamed {
            Some(span) => {
                if let Some((index, receipt)) = span.last {
                    result.fingerprints.insert(index, receipt);
                }
                span
            }
            None => {
                let mut span = ReceiptSpan::default();
                for (&index, &receipt) in &result.fingerprints {
                    span.push(index, receipt)?;
                }
                span
            }
        };
        result.validate(owner, durable, receipts)?;
        let unfinished = result.transactions.iter().filter(|(_, e)| e.unresolved());
        for id in unfinished.map(|(id, _)| *id).collect::<Vec<_>>() {
            result.own(id);
        }
        if !sto_rocksdb::history::accept_cutoff(
            MakoTimestamp::ZERO,
            result.history.record.cutoff,
            result.oldest_unfinished(),
        ) {
            return Err(invalid("history cutoff passes an unfinished vote"));
        }
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) mod tests;
