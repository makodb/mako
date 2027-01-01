//! Storage effects decided by an external distributed transaction protocol.
//!
//! Native conflict generations and distributed logical times are independent.
//! Rows, tombstones, protocol metadata and the applied log prefix share one
//! atomic batch. A bound local journal must cover it before a row flush.
//! The caller owns decision authority.
use crate::database::*;
use crate::history::stamp;
use crate::history_core::{self, Install};
use crate::row::Version;
use crate::transaction::{Key, ReplayGuard};
use crate::{
    mutex, Database, Error, Position, Result, Table, MAX_COMMAND_BYTES, MAX_KEY_BYTES,
    MAX_OPERATIONS,
};
use mako_rocksdb_store::{BlobOp, Blobs};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{atomic::Ordering, Weak};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;

pub(crate) const PROFILE: &[u8] = &[0, 11];
pub(crate) const PROFILE_VALUE: &[u8] = b"DISTRIBUTED-STO-02";
pub(crate) const IDENTITY: &[u8] = &[0, 12];
pub(crate) const IMPORTING: &[u8] = &[0, 15];
pub(crate) const BASELINE: &[u8] = &[0, 14];
pub(crate) const CLOCK: &[u8] = &[0, 13];
pub(crate) const METADATA: &[u8] = &[0, 10];
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub table: u64,
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
    pub commit_time: CommitTime,
}
#[derive(Clone, Debug)]
pub struct Prefix {
    pub position: Position,
    pub fingerprint: [u8; 32],
}
/// A key prefixed by 0xff and an empty value request atomic metadata deletion.
pub type Metadata = Vec<(Vec<u8>, Vec<u8>)>;
/// Consecutive, already decided log effects. One native batch publishes every
/// effect and its replay identity, ending at the final position. The caller
/// excludes application readers while publication is in progress.
pub struct Batch<'a> {
    pub prefix: &'a Prefix,
    pub rows: &'a [Row],
    pub metadata: &'a Metadata,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Source {
    /// Only new positions emit rows. Earlier receipts are checked first.
    Log,
    History(MakoTimestamp, Option<u64>),
    /// Participant that already owns the certified STO locks.
    Reserved,
    /// Direct replay and initial page loads take their own reservations.
    Replay,
    Bootstrap,
}

struct Input<'a> {
    prefix: Option<&'a Prefix>,
    rows: &'a [Row],
    metadata: &'a Metadata,
}

impl Row {
    fn version(&self, generation: u64) -> Version<&[u8]> {
        Version {
            time: self.commit_time,
            generation,
            value: self.value.as_deref(),
        }
    }
    fn matches(&self, version: Version<&[u8]>) -> bool {
        version.generation != 0
            && version.time == self.commit_time
            && version.value == self.value.as_deref()
    }
}

pub(crate) fn decode_clock(value: Option<Vec<u8>>) -> Result<MakoTimestamp> {
    value.map_or(Ok(MakoTimestamp::ZERO), |v| {
        MakoTimestamp::from_be_bytes(
            v.as_slice()
                .try_into()
                .map_err(|_| Error::Corruption("HLC floor length".into()))?,
        )
        .ok_or_else(|| Error::Corruption("invalid HLC floor".into()))
    })
}

/// The data generation starts at one and advances atomically with row
/// writes. It survives compaction of the last delete. Also scan every
/// physical family for seeds which predate the first managed write.
pub(crate) fn has_rows(rocks: &crate::layout::Store) -> Result<bool> {
    Ok(
        required_u64(rocks.get(GENERATION)?, "data generation")? != 1
            || rocks.native.has_rows(crate::layout::META)?,
    )
}

impl Database {
    pub fn bind_local_journal(
        &self,
        barrier: std::sync::Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>,
    ) -> Result<bool> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        Ok(self.rocks().native.bind_local_journal(barrier)?)
    }

    pub fn flush_local(&self, retire: bool) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        Ok(self.rocks().native.flush_local(retire)?)
    }

    /// Identity of adopted initial data, retained through updates/checkpoints.
    /// Empty newly created databases use the ordinary empty Raft baseline.
    pub fn initial_state_id(&self) -> Result<[u8; 32]> {
        self.rocks().get(BASELINE)?.map_or(Ok([0; 32]), |v| {
            v.try_into()
                .map_err(|_| Error::Corruption("initial state identity length".into()))
        })
    }

    pub fn has_rows(&self) -> Result<bool> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        has_rows(&self.rocks())
    }

    pub fn pending_import(&self) -> Result<Option<[u8; 32]>> {
        self.ensure_distributed()?;
        read_import(&self.rocks())
    }

    /// Check under the apply gate before sealing, changing history, or
    /// publishing a checkpoint in either direction.
    pub(crate) fn ensure_import_complete(&self) -> Result<()> {
        if self.distributed && self.pending_import()?.is_some() {
            return Err(Error::InvalidState("incomplete initial import"));
        }
        Ok(())
    }

    /// A page is never evidence of a complete import. Only the matching
    /// digest of the entire original source permits finishing the export.
    pub fn begin_import(&self, digest: [u8; 32]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let rocks = self.rocks();
        if digest == [0; 32]
            || !self.bootstrap_pending()?
            || read_position(&rocks)?.index != 0
            || rocks.get(BASELINE)?.is_some()
        {
            return Err(Error::InvalidState(
                "cannot import into an established store",
            ));
        }
        if let Some(pending) = read_import(&rocks)? {
            return if pending == digest {
                Ok(())
            } else {
                Err(Error::Corruption(
                    "incomplete import has a different source".into(),
                ))
            };
        }
        if has_rows(&rocks)? {
            return Err(Error::InvalidState("initial import needs an empty backing"));
        }
        rocks.write_batch(&[BlobOp::Put {
            key: IMPORTING,
            val: &digest,
        }])?;
        if !self.sync_writes {
            rocks.native.flush()?;
        }
        crate::directory::cut("seed-intent");
        Ok(())
    }

    pub fn finish_import(&self, digest: [u8; 32]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let rocks = self.rocks();
        if digest == [0; 32]
            || !self.bootstrap_pending()?
            || read_position(&rocks)?.index != 0
            || read_import(&rocks)? != Some(digest)
        {
            return Err(Error::Corruption(
                "incomplete or mismatched initial import".into(),
            ));
        }
        // The source must not be needed again after this publication, even
        // if application commands will later use asynchronous durability.
        if !self.sync_writes {
            rocks.native.flush()?;
        }
        rocks.write_batch(&[
            BlobOp::Put {
                key: BASELINE,
                val: &digest,
            },
            BlobOp::Delete { key: IMPORTING },
        ])?;
        if !self.sync_writes {
            rocks.native.flush()?;
        }
        crate::directory::cut("seed-finished");
        Ok(())
    }

    pub fn bootstrap_pending(&self) -> Result<bool> {
        crate::directory::pending(&self.root)
    }

    pub fn complete_bootstrap(&self) -> Result<()> {
        self.finish_creation(None)
    }
    pub(crate) fn ensure_distributed(&self) -> Result<()> {
        self.ensure_serving()?;
        if !self.distributed {
            return Err(Error::InvalidState("not a distributed database"));
        }
        Ok(())
    }
    /// Bind the schema/owner identity before opening admission. Never upgrades
    /// an already identified database to another schema.
    pub fn bind_distributed_identity(&self, identity: &[u8]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let rocks = self.rocks();
        match rocks.get(IDENTITY)? {
            Some(old) if old != identity => {
                return Err(Error::Corruption(
                    "distributed schema identity mismatch".into(),
                ))
            }
            Some(_) => {}
            None => {
                rocks.write_batch(&[BlobOp::Put {
                    key: IDENTITY,
                    val: identity,
                }])?;
                crate::directory::cut("schema");
            }
        }
        // Once the bound journal exists, its schema must already be
        // durable, including on retry after a visible asynchronous write.
        if !self.sync_writes && self.bootstrap_pending()? {
            rocks.native.flush()?;
        }
        crate::directory::cut("schema-ready");
        Ok(())
    }
    pub fn distributed_identity(&self) -> Result<Option<Vec<u8>>> {
        self.ensure_distributed()?;
        Ok(self.rocks().get(IDENTITY)?)
    }
    /// Stable logical table IDs do not consume transaction-log positions.
    pub fn distributed_table(&self, id: u64) -> Result<Table> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        self.distributed_table_locked(id)
    }
    fn distributed_table_locked(&self, id: u64) -> Result<Table> {
        if id == 0 {
            return Err(Error::InvalidCommand("zero table ID"));
        }
        let rocks = self.rocks();
        let key = table_key(id);
        if let Some(existing) = rocks.get(&key)? {
            let name = String::from_utf8(existing)
                .map_err(|_| Error::Corruption("table name UTF-8".into()))?;
            return Ok(Table { id, name });
        }
        let name = format!("distributed-{id}");
        rocks.write_batch(&[
            BlobOp::Put {
                key: &key,
                val: name.as_bytes(),
            },
            BlobOp::Put {
                key: &catalog_key(&name),
                val: &id.to_be_bytes(),
            },
            BlobOp::Put {
                key: &count_key(id),
                val: &0u64.to_be_bytes(),
            },
        ])?;
        Ok(Table { id, name })
    }
    pub fn distributed_metadata(&self) -> Result<Metadata> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        read_metadata(&self.rocks())
    }
    pub fn visit_distributed_metadata(
        &self,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        visit_metadata(&self.rocks(), visit)
    }
    pub fn distributed_metadata_value(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        Ok(self.rocks().get(&[METADATA, key].concat())?)
    }
    pub fn distributed_durable(&self) -> bool {
        self.sync_writes
    }

    pub fn distributed_clock(&self) -> Result<MakoTimestamp> {
        self.ensure_distributed()?;
        self.row_clock()
    }
    pub(crate) fn row_clock(&self) -> Result<MakoTimestamp> {
        decode_clock(self.rocks().get(CLOCK)?)
    }

    /// Current upper bound for a native state machine's history command.
    pub fn native_clock(&self) -> Result<MakoTimestamp> {
        self.ensure_serving()?;
        if self.distributed {
            return Err(Error::InvalidState("expected a native database"));
        }
        self.row_clock()
    }

    /// Called with new admissions paused. A worker can retain its original
    /// reservation past the durable Complete record until its exact install.
    pub fn history_idle(&self) -> bool {
        self.range.idle()
    }

    /// Apply a logged cutoff at one ordered position. The caller serializes
    /// decision admission and pins in-flight writes until local completion.
    pub fn apply_history(
        &self,
        prefix: &Prefix,
        cutoff: MakoTimestamp,
        metadata: &Metadata,
    ) -> Result<()> {
        self.record_history(prefix, cutoff, metadata)?;
        // Standalone storage callers have no runtime collector.
        self.rocks()
            .refresh_history()
            .inspect_err(|_| self.fence())?;
        Ok(())
    }

    /// Publish the durable mark and invalidate stale observations in the
    /// ordered path. The runtime collector installs native lows separately.
    pub fn record_history(
        &self,
        prefix: &Prefix,
        cutoff: MakoTimestamp,
        metadata: &Metadata,
    ) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        // A settings-only entry also consumes the first log position.
        // Leave it available until the whole source has been verified.
        self.ensure_import_complete()?;
        self.apply_external(Source::History(cutoff, None), Some(prefix), &[], metadata)
    }

    /// Native ordered redo. The owner serializes admissions and uses request
    /// sequence numbers drawn from the next log index for this one client.
    /// Its old installation receipts are private, not client retry records.
    pub fn record_native_history(
        &self,
        prefix: &Prefix,
        cutoff: MakoTimestamp,
        client: u64,
    ) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        if cutoff.is_zero() || cutoff > self.native_clock()? {
            return Err(Error::Corruption("invalid native history cutoff".into()));
        }
        self.apply_external(
            Source::History(cutoff, Some(client)),
            Some(prefix),
            &[],
            &vec![],
        )
    }

    /// One MANIFEST sync per family can take much longer than the ordered
    /// batch. Lease this generation and allow foreground apply to continue.
    pub fn refresh_history(&self) -> Result<()> {
        self.ensure_serving()?;
        let rocks = self.rocks();
        let mut cutoff = rocks.cutoff();
        if !self.distributed {
            cutoff = self.native_refresh_limit(cutoff);
        }
        rocks
            .refresh_changed(cutoff)
            .inspect_err(|_| self.fence())?;
        Ok(())
    }

    /// A background flush needs only a lease on the current generation.
    /// It makes no claim about a backup boundary or concurrent writes.
    pub fn flush_history(&self) -> Result<()> {
        self.ensure_serving()?;
        let rocks = self.rocks();
        rocks.native.flush_history(crate::layout::META)?;
        // An idle database may never publish another cutoff. Revisit
        // pending families in the generation we just flushed. Only a
        // distributed database can have a local journal.
        if rocks.native.supports_local_journal() {
            rocks
                .refresh_changed(rocks.cutoff())
                .inspect_err(|_| self.fence())?;
        }
        Ok(())
    }

    /// Rewrite even a cold family without holding the application gate over
    /// the I/O. A concurrent checkpoint switch leaves this generation leased.
    pub fn compact_history(&self) -> Result<()> {
        self.ensure_distributed()?;
        let rocks = self.rocks();
        if !rocks.cutoff().is_zero() {
            rocks.native.flush_local(false)?;
            rocks.refresh_history().inspect_err(|_| self.fence())?;
            for family in rocks.native.row_families(crate::layout::META) {
                rocks.native.compact_history(&family)?;
            }
        }
        Ok(())
    }

    /// Called only by the owner of the certified locks for these exact rows.
    pub(crate) fn apply_reserved(&self, rows: &[Row]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let result = self.apply_distributed_locked(
            &[Input {
                prefix: None,
                rows,
                metadata: &Vec::new(),
            }],
            Source::Reserved,
        );
        if result.is_err() {
            self.fence();
        }
        result
    }

    /// Check the log position and create any missing seed tables under the
    /// same gate as the page publication. Only a bootstrap page may supply
    /// zero timestamps. Repeated pages may not replace a different seed.
    pub fn bootstrap_distributed(&self, rows: &[Row]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let rocks = self.rocks();
        if !self.bootstrap_pending()?
            || read_position(&rocks)?.index != 0
            || rocks.get(BASELINE)?.is_some()
        {
            return Err(Error::InvalidCommand(
                "bootstrap requires a pending creation before log application or import completion",
            ));
        }
        for id in rows.iter().map(|r| r.table).collect::<BTreeSet<_>>() {
            self.distributed_table_locked(id)?;
        }
        self.apply_external(Source::Bootstrap, None, rows, &Vec::new())
    }

    /// `None` is reserved for direct replay.
    /// Production decisions include their authoritative log position and digest.
    /// On any ambiguous batch error the database fences until reopened.
    pub fn apply_distributed(
        &self,
        prefix: Option<&Prefix>,
        rows: &[Row],
        metadata: &Metadata,
    ) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let source = if prefix.is_some() {
            Source::Log
        } else {
            Source::Replay
        };
        self.apply_external(source, prefix, rows, metadata)
    }

    fn apply_external(
        &self,
        source: Source,
        prefix: Option<&Prefix>,
        rows: &[Row],
        metadata: &Metadata,
    ) -> Result<()> {
        let result = self.apply_distributed_locked(
            &[Input {
                prefix,
                rows,
                metadata,
            }],
            source,
        );
        // No batch was submitted on a direct replay conflict. A violation by
        // a positioned effect is a protocol failure and still fences.
        if result.is_err()
            && !matches!(result, Err(Error::SnapshotTooOld { .. }))
            && (prefix.is_some()
                || !matches!(
                    result,
                    Err(Error::Conflict
                        | Error::StaleCommitTime
                        | Error::InvalidCommand(_)
                        | Error::UnknownTable(_)
                        | Error::TooLarge
                        | Error::VersionExhausted)
                ))
        {
            self.fence();
        }
        result
    }
    pub fn apply_distributed_batch(&self, batches: &[Batch<'_>]) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_distributed()?;
        let inputs = batches
            .iter()
            .map(|b| Input {
                prefix: Some(b.prefix),
                rows: b.rows,
                metadata: b.metadata,
            })
            .collect::<Vec<_>>();
        let result = self.apply_distributed_locked(&inputs, Source::Log);
        if result.is_err() && !matches!(result, Err(Error::SnapshotTooOld { .. })) {
            self.fence();
        }
        result
    }
    fn apply_distributed_locked(&self, inputs: &[Input<'_>], source: Source) -> Result<()> {
        if inputs.is_empty() || inputs.len() > 4096 {
            return Err(Error::InvalidCommand(
                "empty or oversized application batch",
            ));
        }
        let total_rows = inputs
            .iter()
            .try_fold(0usize, |n, input| n.checked_add(input.rows.len()))
            .ok_or(Error::TooLarge)?;
        if total_rows > MAX_OPERATIONS {
            return Err(Error::TooLarge);
        }
        let rocks = self.rocks();
        let mut batch = Vec::<(Vec<u8>, Option<Vec<u8>>)>::new();
        let old = read_position(&rocks)?;
        let mut previous: Option<Position> = None;
        let mut duplicate = None;
        for input in inputs {
            let Some(prefix) = input.prefix else {
                if inputs.len() != 1 {
                    return Err(Error::InvalidCommand(
                        "bootstrap mixed with positioned effects",
                    ));
                }
                continue;
            };
            let position = prefix.position;
            if position.index == 0 || position.term == 0 {
                return Err(Error::InvalidCommand("zero log position"));
            }
            if let Some(previous) = previous {
                if previous.index.checked_add(1) != Some(position.index)
                    || position.term < previous.term
                {
                    return Err(Error::Corruption("noncontiguous application batch".into()));
                }
            }
            let replay = position.index <= old.index;
            if duplicate.is_some_and(|prior| prior != replay) {
                return Err(Error::Corruption(
                    "partially overlapping application batch".into(),
                ));
            }
            duplicate = Some(replay);
            let mut receipt = position.term.to_be_bytes().to_vec();
            receipt.extend_from_slice(&prefix.fingerprint);
            if replay {
                if rocks.get(&entry_key(position.index))?.as_deref() != Some(receipt.as_slice()) {
                    return Err(Error::Corruption("conflicting external log prefix".into()));
                }
            } else {
                let prior = previous.unwrap_or(old);
                let expected = prior.index.checked_add(1).ok_or(Error::VersionExhausted)?;
                if position.index != expected {
                    return Err(Error::AppliedGap {
                        expected,
                        received: position.index,
                    });
                }
                if position.term < prior.term {
                    return Err(Error::Corruption("regressing external log term".into()));
                }
                batch.push((entry_key(position.index), Some(receipt)));
            }
            previous = Some(position);
        }
        let cutoff = rocks.cutoff();
        if duplicate == Some(true) {
            if let Source::History(next, _) = source {
                if next > cutoff || (previous == Some(old) && next != cutoff) {
                    return Err(Error::Corruption("conflicting repeated cutoff".into()));
                }
            }
            // The runtime deduplicates authenticated commands using their
            // receipts. A raw caller supplying separate effects must still
            // prove them against the data. Check even a surviving anchor.
            // Report retired evidence without fencing or writing any rows.
            for row in inputs.iter().flat_map(|input| input.rows) {
                let requested = row.commit_time.timestamp();
                let found = rocks.inspect(row.table, &row.key, requested.max(cutoff), |v| {
                    (v.generation != 0 && v.time.timestamp() == requested).then(|| row.matches(v))
                })?;
                match found {
                    Some(true) => {}
                    None if requested <= cutoff && !cutoff.is_zero() => {
                        return Err(Error::SnapshotTooOld { requested, cutoff });
                    }
                    _ => return Err(Error::Corruption("conflicting repeated row effect".into())),
                }
            }
            return Ok(());
        }
        if let Some(position) = previous {
            if let Some(proof) = self.continuation(&rocks, old)? {
                batch.push((crate::recovery::CONTINUATION.to_vec(), Some(proof)));
            }
            batch.push((APPLIED.to_vec(), Some(position_bytes(position))));
        }
        // Rows may recur in successive commands. Validate against the preceding
        // command's result, not a stale read of the pre-batch database.
        let mut shadow = BTreeMap::<(u64, &[u8]), (&Row, u64)>::new();
        let mut earlier = BTreeMap::<(u64, &[u8], MakoTimestamp), &Row>::new();
        let mut writes = Vec::with_capacity(total_rows);
        let mut counts = BTreeMap::new();
        let mut replay = None;
        let mut published = Vec::new();
        let mut clock = decode_clock(rocks.get(CLOCK)?)?;
        let mut advance = None;
        if let Source::History(next, _) = source {
            if !crate::history::accept_cutoff(cutoff, next, None) {
                return Err(Error::Corruption(
                    "invalid or regressing history cutoff".into(),
                ));
            }
            let position = previous.ok_or(Error::InvalidCommand("history without log position"))?;
            let mut mark = next.to_be_bytes().to_vec();
            mark.extend_from_slice(&position.index.to_be_bytes());
            batch.push((crate::history::CUTOFF.to_vec(), Some(mark)));
            let mut receipt = position.term.to_be_bytes().to_vec();
            receipt.extend_from_slice(&inputs[0].prefix.expect("history position").fingerprint);
            batch.push((crate::history::CUTOFF_RECEIPT.to_vec(), Some(receipt)));
            if cutoff != next {
                let epoch = self
                    .epoch
                    .load(Ordering::Acquire)
                    .checked_add(1)
                    .ok_or(Error::VersionExhausted)?;
                advance = Some((next, epoch));
                batch.push((CLOCK.to_vec(), Some(clock.max(next).to_be_bytes().to_vec())));
            }
        }
        let mut bytes = 0usize;
        for input in inputs {
            let mut seen = BTreeSet::new();
            for row in input.rows {
                if !row.commit_time.is_valid()
                    && !(row.commit_time.is_zero()
                        && source == Source::Bootstrap
                        && row.value.is_some())
                {
                    return Err(Error::InvalidCommand("invalid HLC commit metadata"));
                }
                bytes = bytes
                    .saturating_add(row.key.len())
                    .saturating_add(row.value.as_ref().map_or(0, Vec::len));
                if row.key.len() > MAX_KEY_BYTES || bytes > MAX_COMMAND_BYTES {
                    return Err(Error::TooLarge);
                }
                if !seen.insert((row.table, &row.key)) {
                    return Err(Error::InvalidCommand("duplicate external row"));
                }
                let identity = (row.table, row.key.as_slice());
                let head =
                    |v: Version<&[u8]>| (v.generation, v.time, v.value.is_some(), row.matches(v));
                let (old_version, old_time, present, mut exact) = match shadow.get(&identity) {
                    Some((prior, generation)) => head(prior.version(*generation)),
                    None => rocks.inspect(row.table, &row.key, MakoTimestamp::MAX, head)?,
                };
                let proposed = row.commit_time.timestamp();
                if !cutoff.is_zero() && !crate::history::above_cutoff(cutoff, proposed) {
                    if source == Source::Replay {
                        let anchor = rocks.read(row.table, &row.key, cutoff)?;
                        if anchor.generation != 0 && anchor.time.timestamp() == proposed {
                            if row.matches(anchor.borrow()) {
                                continue;
                            }
                            return Err(Error::Corruption("conflicting historical version".into()));
                        }
                    }
                    return Err(Error::StaleCommitTime);
                }
                let mut historical_match = false;
                if proposed < old_time.timestamp() {
                    // Only a previously installed exact version can be a
                    // successful replay behind the head. It must never be put
                    // a second time, including within an unflushed batch.
                    (historical_match, exact) = match earlier.get(&(row.table, &row.key, proposed))
                    {
                        Some(prior) => (true, *prior == row),
                        None => rocks.inspect(row.table, &row.key, proposed, |v| {
                            (
                                v.generation != 0 && v.time.timestamp() == proposed,
                                row.matches(v),
                            )
                        })?,
                    };
                }
                // The gate freezes this head. Exact historical repeats write
                // nothing and need no reservation. For a first installation,
                // retain the row and predicate locks across validation and I/O.
                if matches!(source, Source::Replay | Source::Bootstrap)
                    && (old_version == 0 || proposed > old_time.timestamp())
                {
                    if replay.is_none() {
                        replay = Some(ReplayGuard::acquire(&self.range)?);
                    }
                    let key = Key::Row(row.table, row.key.clone());
                    if let Some(meta) = mutex(&self.metadata).get(&key).and_then(Weak::upgrade) {
                        replay.as_mut().unwrap().lock(meta, old_version)?;
                    }
                }
                match history_core::install(
                    old_version != 0,
                    stamp(old_time.timestamp()),
                    stamp(proposed),
                    historical_match,
                    exact,
                    source != Source::Log,
                ) {
                    Install::Conflict => {
                        return Err(Error::Corruption("conflicting historical version".into()))
                    }
                    Install::Repeat => continue,
                    Install::Stale => return Err(Error::StaleCommitTime),
                    Install::Current => {}
                }
                if source == Source::Bootstrap && old_version != 0 {
                    return Err(Error::Corruption(
                        "bootstrap replaced an existing row".into(),
                    ));
                }
                let generation =
                    history_core::next_generation(old_version).ok_or(Error::VersionExhausted)?;
                let count = match counts.entry(row.table) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => e.insert(required_u64(
                        rocks.get(&count_key(row.table))?,
                        "table count",
                    )?),
                };
                *count = count
                    .checked_add_signed(i64::from(row.value.is_some()) - i64::from(present))
                    .ok_or_else(|| Error::Corruption("table count overflow".into()))?;
                writes.push(row.version(generation).encode(row.table, &row.key)?);
                if inputs.len() > 1 {
                    if let Some((prior, _)) = shadow.insert(identity, (row, generation)) {
                        earlier.insert(
                            (prior.table, &prior.key, prior.commit_time.timestamp()),
                            prior,
                        );
                    }
                }
                published.push((Key::Row(row.table, row.key.clone()), generation));
                clock = clock.max(row.commit_time.timestamp());
            }
            let mut keys = BTreeSet::new();
            for (key, value) in input.metadata {
                bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                if bytes > MAX_COMMAND_BYTES {
                    return Err(Error::TooLarge);
                }
                let (key, value) = match key.strip_prefix(&[0xff]) {
                    Some([]) => return Err(Error::InvalidCommand("empty metadata delete")),
                    Some(key) if value.is_empty() && key[0] != 0xff => (key, None),
                    Some(_) => return Err(Error::InvalidCommand("invalid metadata delete")),
                    None => (key.as_slice(), Some(value.clone())),
                };
                if !keys.insert(key) {
                    return Err(Error::InvalidCommand("duplicate protocol metadata"));
                }
                let mut physical = METADATA.to_vec();
                physical.extend_from_slice(key);
                batch.push((physical, value));
            }
        }
        if batch.is_empty() && writes.is_empty() {
            return Ok(());
        }
        // A low-level bootstrap page without a declared source must also
        // fail closed on restart. Zero cannot be a completed seed digest.
        if source == Source::Bootstrap && rocks.get(IMPORTING)?.is_none() {
            batch.push((IMPORTING.to_vec(), Some(vec![0; 32])));
        }
        let data_generation = if published.is_empty() {
            None
        } else {
            let generation = required_u64(rocks.get(GENERATION)?, "data generation")?
                .checked_add(1)
                .ok_or(Error::VersionExhausted)?;
            batch.push((GENERATION.to_vec(), Some(generation.to_be_bytes().to_vec())));
            batch.push((CLOCK.to_vec(), Some(clock.to_be_bytes().to_vec())));
            Some(generation)
        };
        for (table, count) in counts {
            batch.push((count_key(table), Some(count.to_be_bytes().to_vec())));
        }
        let ops: Vec<_> = batch
            .iter()
            .map(|(key, value)| match value {
                Some(val) => BlobOp::Put { key, val },
                None => BlobOp::Delete { key },
            })
            .collect();
        #[cfg(feature = "test-hooks")]
        let fault = self.apply_fault.swap(0, Ordering::AcqRel);
        #[cfg(feature = "test-hooks")]
        if fault == crate::ApplyFault::BeforeBatch as u8 {
            return Err(Error::Storage("injected before external batch".into()));
        }
        if let Source::History(_, Some(client)) = source {
            // The serialized submitter draws its next sequence from the
            // log head. Bootstrap and other clients have distinct IDs.
            self.retain_pending_receipt()?;
            let sequence = previous.expect("validated history position").index;
            let start = outcome_key(crate::RequestId {
                client,
                sequence: 0,
            });
            let end = outcome_key(crate::RequestId { client, sequence });
            let markers = batch
                .iter()
                .map(|(k, v)| (k.as_slice(), v.as_deref().expect("native history marker")))
                .collect::<Vec<_>>();
            rocks
                .native
                .prune_metadata(crate::layout::META, &[(&start, &end)], &markers)?;
        } else {
            rocks.write_rows(&writes, &ops)?;
        }
        #[cfg(feature = "test-hooks")]
        if fault == crate::ApplyFault::AfterBatch as u8 {
            return Err(Error::Storage("injected ambiguous external batch".into()));
        }
        if let Source::History(next, _) = source {
            rocks.publish_history((next, previous.expect("validated history position").index))?;
        }
        if let Some((next, epoch)) = advance {
            // Retiring a marker allows the next generation of a missing
            // key to start at one. Pre-cut observations must not validate
            // against a reincarnated row (the same rule as snapshot install).
            self.epoch.store(epoch, Ordering::Release);
            mutex(&self.metadata).clear();
            sto_core::clock::distributed::global_distributed().observe(next);
        }
        let metadata = mutex(&self.metadata);
        for (key, generation) in published {
            if let Some(meta) = metadata.get(&key).and_then(Weak::upgrade) {
                meta.generation.store(generation, Ordering::Release);
            }
        }
        if let Some(generation) = data_generation {
            self.range.generation.store(generation, Ordering::Release);
        }
        Ok(())
    }

    /// Logical page includes deleted keys. Caller pauses publication across pages.
    pub fn distributed_page(
        &self,
        table: u64,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<(Vec<Row>, bool)> {
        if limit == 0 || limit > 4096 {
            return Err(Error::InvalidCommand("checkpoint page limit"));
        }
        let (snapshot, _, _) = self.snapshot()?;
        self.ensure_distributed()?;
        let mut rows = Vec::new();
        let mut end_of_table = true;
        let mut bytes = 0usize;
        snapshot.visit(
            table,
            after.unwrap_or_default(),
            None,
            false,
            MakoTimestamp::MAX,
            |key, version| {
                if after.is_some_and(|after| key <= after) {
                    return Ok(true);
                }
                let size = key
                    .len()
                    .saturating_add(version.value.map_or(0, <[u8]>::len));
                if rows.len() == limit
                    || (!rows.is_empty()
                        && bytes.saturating_add(size) > sto_core::limits::MAX_MESSAGE_BYTES)
                {
                    end_of_table = false;
                    return Ok(false);
                }
                bytes = bytes.saturating_add(size);
                rows.push(Row {
                    table,
                    key: key.to_vec(),
                    value: version.value.map(Vec::from),
                    commit_time: version.time,
                });
                Ok(true)
            },
        )?;
        Ok((rows, end_of_table))
    }
}

pub(crate) fn read_import(rocks: &crate::layout::Store) -> Result<Option<[u8; 32]>> {
    rocks
        .get(IMPORTING)?
        .map(|bytes| {
            bytes
                .try_into()
                .map_err(|_| Error::Corruption("invalid initial import digest".into()))
        })
        .transpose()
}

pub(crate) fn read_metadata(rocks: &crate::layout::Store) -> Result<Metadata> {
    let mut rows = Vec::new();
    visit_metadata(rocks, &mut |key, value| {
        rows.push((key.to_vec(), value.to_vec()));
        true
    })?;
    Ok(rows)
}

pub(crate) fn visit_metadata(
    rocks: &crate::layout::Store,
    visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
) -> Result<()> {
    rocks.for_each_entry_from(METADATA, usize::MAX, &mut |key, value| {
        Ok(key.strip_prefix(METADATA).is_some_and(|k| visit(k, value)))
    })?;
    Ok(())
}
