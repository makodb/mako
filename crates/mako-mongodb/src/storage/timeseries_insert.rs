//! Time-series writes use the same collection, validation, index maintenance,
//! and commit boundary as ordinary writes to the physical bucket namespace.
use super::{
    timeseries::Bucket,
    timeseries_activity::{Activity, Registry},
    *,
};
use crate::timeseries::{
    bucket::{meta_key, Measurement, Open, MAX_ROWS},
    Series, PREFIX,
};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    LazyLock,
};

// Buckets cluster by their rounded timestamp and an increasing suffix.
// Reserve positions in request order so processing one metadata group at
// a time does not change the order of buckets opened at the same instant.
static NEXT_BUCKET: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(rand::random()));

fn bucket_id(start: i64, suffix: u64) -> ObjectId {
    let mut id = [0u8; 12];
    id[..4].copy_from_slice(&(start.div_euclid(1000) as u32).to_be_bytes());
    id[4..].copy_from_slice(&suffix.to_be_bytes());
    ObjectId::from_bytes(id)
}

type SeriesKey = ([u8; 12], [u8; 32]);

// A single preferred open bucket per collection generation and metadata
// value. This is only a hint. Always recheck the actual record under the
// transaction gate, including its exact BSON metadata and time interval.
#[derive(Clone, Copy)]
struct Pointer {
    start: i64,
    id: ObjectId,
}

#[derive(Clone, Default)]
struct Slot {
    open: Option<Pointer>,
    archived: BTreeMap<i64, ObjectId>,
}

const DIRECTORY_LIMIT: usize = 16_384;

#[derive(Default)]
pub(super) struct Directory {
    pointers: HashMap<SeriesKey, Slot>,
    archived: usize,
    pub(super) activity: Registry,
}

impl Directory {
    // A private replacement directory has no readers until the rename commits.
    pub(super) fn publish_output(
        &mut self,
        db: &str,
        name: &str,
        temporary: &str,
        staged: Self,
        generation: [u8; 12],
    ) {
        self.activity.drop_collection(db, name);
        if let Some(activity) = staged.activity.lookup(db, temporary, generation) {
            let mut result = InsertResult {
                pointers: staged.pointers.into_iter().collect(),
                activity,
                ..InsertResult::default()
            };
            self.committed(db, name, &mut result);
        }
    }

    fn publish(&mut self, worker: &mut Worker, db: &str, name: &str, result: &mut InsertResult) {
        if let Some(pending) = &mut worker.1 {
            pending.buckets.push((
                db.to_owned(),
                name.to_owned(),
                InsertResult {
                    pointers: std::mem::take(&mut result.pointers),
                    activity: result.activity,
                    ..InsertResult::default()
                },
            ));
        } else {
            self.committed(db, name, result);
        }
    }

    pub(super) fn committed(&mut self, db: &str, name: &str, result: &mut InsertResult) {
        if let Some(((generation, _), _)) = result.pointers.first() {
            self.activity
                .publish(db, name, *generation, result.activity);
        }
        for (key, mut slot) in result.pointers.drain(..) {
            if let Some(old) = self.pointers.remove(&key) {
                self.archived -= old.archived.len();
            }
            while slot.archived.len() >= DIRECTORY_LIMIT {
                slot.archived.pop_first();
            }
            if self.pointers.len() + self.archived + slot.archived.len() >= DIRECTORY_LIMIT {
                self.pointers.clear();
                self.archived = 0;
            }
            self.archived += slot.archived.len();
            self.pointers.insert(key, slot);
        }
    }
}

#[derive(Default)]
pub(crate) struct InsertResult {
    pub(crate) inserted: i64,
    pub(crate) errors: Vec<(usize, Error)>,
    pointers: Vec<(SeriesKey, Slot)>,
    activity: Activity,
}

impl Store {
    pub(super) fn retire_bucket_stats(&self, changes: &[crate::plan_cache::Invalidation]) {
        use crate::plan_cache::Invalidation;
        for change in changes {
            let (db, name) = match change {
                Invalidation::Database(db) => (db, None),
                Invalidation::Drop(db, physical) if physical.starts_with(PREFIX) => {
                    (db, physical.strip_prefix(PREFIX))
                }
                _ => continue,
            };
            let mut directory = self.open_buckets.lock().unwrap_or_else(|e| e.into_inner());
            match name {
                Some(name) => directory.activity.drop_collection(db, name),
                None => directory.activity.drop_database(db),
            }
        }
    }

    // Called under the transaction gate. An external rewrite removes this
    // bucket from the active set. Further inserts may reopen it via an index.
    pub(crate) fn forget_bucket(&self, generation: [u8; 12], bucket: &Document) -> Result<()> {
        let key = (
            generation,
            Sha256::digest(meta_key(bucket.get("meta"))?).into(),
        );
        let mut directory = self
            .open_buckets
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(slot) = directory.pointers.get_mut(&key) {
            let id = bucket.get_object_id("_id");
            if slot.open.is_some_and(|p| id == Ok(p.id)) {
                slot.open = None;
            }
            let before = slot.archived.len();
            slot.archived.retain(|_, entry| id != Ok(*entry));
            directory.archived -= before - slot.archived.len();
        }
        Ok(())
    }

    pub(crate) fn insert_measurements(
        &self,
        worker: &mut Worker,
        db: &str,
        name: &str,
        docs: &[&Document],
        ordered: bool,
    ) -> Result<Option<InsertResult>> {
        if !self.has_clustered.load(AtomicOrdering::Acquire) || name.starts_with("system.") {
            return Ok(None);
        }
        self.database.check_worker(worker)?;
        let mut gate = self.lock_gate()?;
        let mut directory = self
            .open_buckets
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let mut executing = false;
        let mut result = self.transaction_under_gate(worker, &mut gate, |tx| {
            let Some(bucket) = tx.logical_bucket(db, name)? else {
                return Ok(None);
            };
            executing = true;
            let result = tx.append_measurements(db, name, &bucket, docs, ordered, &directory)?;
            executing = false;
            Ok(Some(result))
        });
        // Once commit starts the result can be uncertain. Only a batch rolled
        // back by a write error can safely retry individual measurements.
        if let Ok(Some(batch)) = &mut result {
            directory.publish(worker, db, name, batch);
        }
        let Err(error) = result else {
            return result;
        };
        if !executing || matches!(error.code, 1 | 50 | 11600 | 11601) {
            return Err(error);
        }
        if docs.len() == 1 {
            return Ok(Some(InsertResult {
                inserted: 0,
                errors: vec![(0, error)],
                ..Default::default()
            }));
        }
        if !ordered && (error.code == 5930501 || crate::geo::index::measurement_error(error.code)) {
            // The bulk attempt rolled back. Locate the first invalid bucket
            // without keeping expanded historical data for every group.
            let mut result = self.transaction_under_gate(worker, &mut gate, |tx| {
                let Some(bucket) = tx.logical_bucket(db, name)? else {
                    return Err(Error::new(
                        26,
                        "NamespaceNotFound",
                        "time-series collection disappeared",
                    ));
                };
                let patterns = bucket
                    .metadata
                    .indexes
                    .iter()
                    .filter(|idx| idx.spec.contains_key("originalSpec"))
                    .map(|i| crate::index_key::Pattern::new(&i.spec))
                    .collect::<Result<Vec<_>>>()?;
                let mut check = Check::new(patterns, docs.len());
                let mut report = tx.ingest(
                    db,
                    name,
                    &bucket,
                    docs,
                    Action::Check(&mut check),
                    &directory,
                )?;
                let Some((first, failure)) = check.failure else {
                    return Err(error);
                };
                // A later input can share a successful earlier bucket.
                let mut accepted = Vec::with_capacity(docs.len());
                for (i, at) in check.first.into_iter().enumerate() {
                    if at < first {
                        accepted.push(docs[i]);
                    } else if at != usize::MAX {
                        report.errors.push((i, failure.clone()));
                    }
                }
                let mut saved =
                    tx.append_measurements(db, name, &bucket, &accepted, true, &directory)?;
                report.errors.sort_unstable_by_key(|(i, _)| *i);
                saved.errors.extend(report.errors);
                Ok(saved)
            })?;
            directory.publish(worker, db, name, &mut result);
            return Ok(Some(result));
        }
        let mut report = InsertResult::default();
        for (index, source) in docs.iter().enumerate() {
            executing = false;
            let result = self.transaction_under_gate(worker, &mut gate, |tx| {
                let Some(bucket) = tx.logical_bucket(db, name)? else {
                    return Err(Error::new(
                        26,
                        "NamespaceNotFound",
                        "time-series collection disappeared",
                    ));
                };
                executing = true;
                let mut single = tx.append_measurements(
                    db,
                    name,
                    &bucket,
                    std::slice::from_ref(source),
                    true,
                    &directory,
                )?;
                if let Some((_, error)) = single.errors.pop() {
                    return Err(error);
                }
                executing = false;
                Ok(single)
            });
            match result {
                Ok(mut single) => {
                    directory.publish(worker, db, name, &mut single);
                    report.inserted += 1;
                }
                Err(e) if !executing || matches!(e.code, 1 | 50 | 11600 | 11601) => return Err(e),
                Err(e) => {
                    report.errors.push((index, e));
                    if ordered {
                        break;
                    }
                }
            }
        }
        Ok(Some(report))
    }
}

// Only a failed unordered insert needs bucket membership. Each entry is
// one input ordinal, even if a write reopens a large compressed bucket.
struct Check {
    patterns: Vec<crate::index_key::Pattern>,
    first: Vec<usize>,
    failure: Option<(usize, Error)>,
}

impl Check {
    fn new(patterns: Vec<crate::index_key::Pattern>, len: usize) -> Self {
        Self {
            patterns,
            first: vec![usize::MAX; len],
            failure: None,
        }
    }
    fn inspect(&mut self, document: &Document, positions: &[usize]) -> Result<()> {
        let first = positions[0];
        for &i in positions {
            self.first[i] = first;
        }
        if self.failure.as_ref().is_some_and(|(at, _)| *at <= first) {
            return Ok(());
        }
        for pattern in &self.patterns {
            if let Err(e) = pattern.keys(document) {
                if e.code != 5930501 && !crate::geo::index::measurement_error(e.code) {
                    return Err(e);
                }
                self.failure = Some((first, e));
                break;
            }
        }
        Ok(())
    }
}

enum Action<'a> {
    Insert { ordered: bool },
    Output,
    Check(&'a mut Check),
}

struct Batch<'a> {
    action: Action<'a>,
    activity: Activity,
    indexed: bool,
    base: u64,
}

struct Pending {
    bucket: Open,
    original: Option<(Vec<u8>, Document)>,
    positions: Vec<usize>,
}

#[derive(Default)]
struct Group {
    rows: Vec<(usize, Measurement)>,
    existing: BTreeMap<i64, Vec<u8>>,
    slot: Slot,
    key: SeriesKey,
}

impl DocumentTransaction<'_> {
    pub(super) fn output_measurements(
        &mut self,
        db: &str,
        temporary: &str,
        bucket: &Bucket,
        rows: &[Document],
        directory: &mut Directory,
    ) -> Result<()> {
        let refs = rows.iter().collect::<Vec<_>>();
        let mut result = self.ingest(db, temporary, bucket, &refs, Action::Output, directory)?;
        if let Some((_, error)) = result.errors.pop() {
            return Err(error);
        }
        directory.committed(db, temporary, &mut result);
        Ok(())
    }

    fn append_measurements(
        &mut self,
        db: &str,
        name: &str,
        bucket: &Bucket,
        docs: &[&Document],
        ordered: bool,
        directory: &Directory,
    ) -> Result<InsertResult> {
        self.ingest(
            db,
            name,
            bucket,
            docs,
            Action::Insert { ordered },
            directory,
        )
    }

    fn ingest(
        &mut self,
        db: &str,
        name: &str,
        bucket: &Bucket,
        docs: &[&Document],
        action: Action<'_>,
        directory: &Directory,
    ) -> Result<InsertResult> {
        let ordered = matches!(action, Action::Insert { ordered: true } | Action::Output);
        let Bucket { metadata, series } = bucket;
        let _scope = metadata.ordering()?.enter();
        let mut report = InsertResult::default();
        let mut groups = Vec::<Group>::new();
        let mut positions = HashMap::<Vec<u8>, usize>::new();
        let (mut earliest, mut latest) = (i64::MAX, i64::MIN);
        for (index, doc) in docs.iter().enumerate() {
            if index % 128 == 0 {
                crate::session_cache::check_interrupt()?;
            }
            match Measurement::new(series, doc) {
                Ok(value) => {
                    let key = meta_key(value.meta.as_ref())?;
                    let at = *positions.entry(key).or_insert_with_key(|key| {
                        let key = (metadata.generation, Sha256::digest(key).into());
                        groups.push(Group {
                            key,
                            slot: directory.pointers.get(&key).cloned().unwrap_or_default(),
                            ..Group::default()
                        });
                        groups.len() - 1
                    });
                    let group = &mut groups[at];
                    if group.slot.open.is_none_or(|p| value.time < p.start) {
                        earliest = earliest.min(value.time);
                        latest = latest.max(value.time);
                    }
                    group.rows.push((index, value));
                    report.inserted += 1;
                }
                Err(e) => {
                    report.errors.push((index, e));
                    if ordered {
                        break;
                    }
                }
            }
        }
        if groups.is_empty() {
            return Ok(report);
        }
        // Read the clustered time interval once for all metadata groups,
        // retaining only candidate keys. A wrapped ObjectId seconds field
        // is disambiguated by the signed date in control.min.
        let indexed = can_reopen(metadata, series);
        // An $out bucket collection was just created in this transaction.
        // Its only reopen candidates come from earlier output pages.
        if earliest <= latest && indexed && !matches!(action, Action::Output) {
            let low = earliest.saturating_sub(series.span_ms() - 1);
            let (start, end) = time_bounds(metadata, low, latest)?;
            let mut error = None;
            self.inner
                .visit_read_only(self.table, &start, Some(&end), true, |key, bytes| {
                    let mut remember = || -> Result<()> {
                        crate::session_cache::check_interrupt()?;
                        let doc = decode_document(bytes)?;
                        let Some(&index) = positions.get(&meta_key(doc.get("meta"))?) else {
                            return Ok(());
                        };
                        let Ok(control) = doc.get_document("control") else {
                            return Ok(());
                        };
                        let Ok(min) = control.get_document("min") else {
                            return Ok(());
                        };
                        let Ok(time) = series.millis(min) else {
                            return Ok(());
                        };
                        if time < low || time > latest {
                            return Ok(());
                        }
                        let group = &mut groups[index];
                        if group.slot.open.is_some_and(|p| time >= p.start) {
                            return Ok(());
                        }
                        // The most recent bucket at a given start supersedes one
                        // closed by an earlier schema or size change.
                        group.existing.entry(time).or_insert_with(|| {
                            if control.get_bool("closed") == Ok(true)
                                || control.get_i32("count").is_ok_and(|n| n >= MAX_ROWS as i32)
                            {
                                Vec::new()
                            } else {
                                key.to_vec()
                            }
                        });
                        Ok(())
                    };
                    error = remember().err();
                    error.is_none()
                })?;
            if let Some(e) = error {
                return Err(e);
            }
        }
        let physical = format!("{PREFIX}{name}");
        let base = NEXT_BUCKET.fetch_add(docs.len() as u64, Ordering::Relaxed);
        let mut batch = Batch {
            action,
            indexed,
            base,
            activity: directory
                .activity
                .lookup(db, name, metadata.generation)
                .unwrap_or_default(),
        };
        for mut group in groups {
            for p in group.slot.open.into_iter().chain(
                group
                    .slot
                    .archived
                    .iter()
                    .map(|(&start, &id)| Pointer { start, id }),
            ) {
                let key = document_key(
                    &metadata.id,
                    &record_address::address(metadata, &Bson::ObjectId(p.id))?,
                );
                group.existing.insert(p.start, key);
            }
            let key = group.key;
            if !directory.pointers.contains_key(&key) {
                batch.activity.active += 1;
            }
            let preferred = self.append_group(db, &physical, series, group, &mut batch)?;
            report.pointers.push((key, preferred));
        }
        batch.activity.committed += report.inserted;
        report.activity = batch.activity;
        Ok(report)
    }

    fn append_group(
        &mut self,
        db: &str,
        name: &str,
        series: &Series,
        group: Group,
        batch: &mut Batch<'_>,
    ) -> Result<Slot> {
        let Group {
            rows,
            mut existing,
            mut slot,
            ..
        } = group;
        let pointer = slot.open;
        let mut pending = BTreeMap::<i64, Pending>::new();
        let mut active = None;
        for (position, row) in rows {
            let mut previous = active.or_else(|| pointer.map(|p| p.start));
            let mut rollover = false;
            let earliest = row.time.saturating_sub(series.span_ms() - 1);
            let covers = |start: &i64| *start >= earliest && *start <= row.time;
            let mut selected = active.filter(covers).or_else(|| {
                pending
                    .range(earliest..=row.time)
                    .next_back()
                    .map(|(&t, _)| t)
            });
            if selected.is_none() {
                if let Some((&time, _)) = existing.range(earliest..=row.time).next_back() {
                    let preferred = pointer.is_some_and(|p| p.start == time);
                    let key = existing.remove(&time).unwrap();
                    let bytes = if key.is_empty() {
                        None
                    } else {
                        self.inner.get(self.table, &key)?
                    };
                    if let Some(bytes) = bytes {
                        let original = decode_document(bytes)?;
                        let eligible = original.get_document("control").is_ok_and(|ctrl| {
                            ctrl.get_bool("closed") != Ok(true)
                                && ctrl
                                    .get_i32("count")
                                    .is_ok_and(|n| n > 0 && n < MAX_ROWS as i32)
                        }) && meta_key(original.get("meta"))?
                            == meta_key(row.meta.as_ref())?;
                        if let Some(open) = if eligible {
                            Open::reopen(series, original.clone())?
                        } else {
                            None
                        } {
                            if let Some(reason) = open.close_reason(&row) {
                                batch.activity.closed(reason);
                                rollover = true;
                            } else if open.start == time {
                                if !preferred {
                                    if slot.archived.remove(&time).is_some() {
                                        batch.activity.fetched += 1;
                                        batch.activity.active -= i64::from(previous.is_some());
                                    } else {
                                        batch.activity.queried += 1;
                                    }
                                    batch.activity.reopened += 1;
                                    batch.activity.replaced += i64::from(previous.is_some());
                                }
                                pending.insert(
                                    time,
                                    Pending {
                                        bucket: open,
                                        original: Some((key, original)),
                                        positions: Vec::new(),
                                    },
                                );
                                selected = Some(time);
                            }
                        } else if preferred {
                            if original
                                .get_document("control")
                                .ok()
                                .and_then(|c| c.get_i32("count").ok())
                                .is_some_and(|n| n >= MAX_ROWS as i32)
                            {
                                batch.activity.count += 1;
                                rollover = true;
                            } else {
                                previous = None;
                            }
                        }
                    } else if preferred {
                        previous = None;
                    }
                }
            }
            if let Some(t) = selected {
                if let Some(reason) = pending[&t].bucket.close_reason(&row) {
                    batch.activity.closed(reason);
                    rollover = true;
                    self.store_bucket(db, name, series, pending.remove(&t).unwrap(), batch)?;
                    selected = None;
                }
            }
            let time = selected.unwrap_or_else(|| series.rounded(row.time));
            // After a schema change a newly rounded interval can coincide
            // with another pending bucket. Finish that bucket separately.
            if selected.is_none() {
                if !rollover {
                    match previous {
                        Some(t) if row.time < t => {
                            if let Some(id) = pending
                                .get(&t)
                                .map(|entry| entry.bucket.id)
                                .or_else(|| pointer.filter(|p| p.start == t).map(|p| p.id))
                            {
                                slot.archived.insert(t, id);
                            }
                            batch.activity.backwards += 1;
                            batch.activity.active += 1;
                            batch.activity.query_failed += i64::from(batch.indexed);
                        }
                        Some(_) => batch.activity.forward += 1,
                        None => {
                            batch.activity.opened += 1;
                            batch.activity.query_failed += i64::from(batch.indexed);
                        }
                    }
                }
                if let Some(previous) = pending.remove(&time) {
                    self.store_bucket(db, name, series, previous, batch)?;
                }
            }
            let entry = pending.entry(time).or_insert_with(|| Pending {
                bucket: Open::empty(
                    time,
                    row.meta.clone(),
                    bucket_id(time, batch.base.wrapping_add(position as u64)),
                ),
                original: None,
                positions: Vec::new(),
            });
            if matches!(batch.action, Action::Check(_)) {
                entry.positions.push(position);
            }
            if entry.bucket.crosses_target(&row) {
                batch.activity.large += 1;
            }
            entry.bucket.push(series, row)?;
            active = Some(time);
        }
        let start = active.expect("nonempty measurement group");
        slot.open = Some(Pointer {
            start,
            id: pending[&start].bucket.id,
        });
        slot.archived.remove(&start);
        for entry in pending.into_values() {
            self.store_bucket(db, name, series, entry, batch)?;
        }
        Ok(slot)
    }

    fn store_bucket(
        &mut self,
        db: &str,
        name: &str,
        series: &Series,
        entry: Pending,
        batch: &mut Batch<'_>,
    ) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        let document = entry.bucket.finish(series)?;
        match &mut batch.action {
            Action::Insert { .. } | Action::Output => {
                if let Some((_, original)) = &entry.original {
                    batch.activity.updates += 1;
                    let version =
                        |d: &Document| d.get_document("control").ok()?.get_i32("version").ok();
                    if version(original) == Some(2) && version(&document) == Some(3) {
                        batch.activity.unsorted += 1;
                    }
                } else {
                    batch.activity.inserts += 1;
                }
                self.save_bucket(db, name, document, entry.original)
            }
            Action::Check(check) => check.inspect(&document, &entry.positions),
        }
    }

    fn save_bucket(
        &mut self,
        db: &str,
        name: &str,
        document: Document,
        original: Option<(Vec<u8>, Document)>,
    ) -> Result<()> {
        if let Some((key, old)) = original {
            if crate::codec::encode(&document)?.len() > MAX_BSON_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "document exceeds 16 MiB",
                ));
            }
            let record = self.write_reference(key)?;
            self.update_scanned(
                db,
                name,
                &record,
                old,
                crate::update::Applied {
                    log: crate::update::Log::Pipeline,
                    document,
                    modified: true,
                },
            )?;
        } else {
            self.insert(db, name, &document)?;
        }
        Ok(())
    }
}

fn can_reopen(metadata: &Collection, series: &Series) -> bool {
    let min = format!("control.min.{}", series.time);
    metadata.indexes.iter().any(|index| {
        if index.build.is_some()
            || index.spec.contains_key("partialFilterExpression")
            || index.spec.get_bool("hidden") == Ok(true)
        {
            return false;
        }
        let Ok(fields) = index.spec.get_document("key") else {
            return false;
        };
        let mut keys = fields.iter();
        if series.meta.is_some() && !keys.next().is_some_and(|(k, _)| k == "meta") {
            return false;
        }
        keys.next().is_some_and(|(k, dir)| {
            k == min.as_str() && crate::key::numeric_i32(dir).ok().flatten() == Some(1)
        })
    })
}

fn time_bounds(metadata: &Collection, low: i64, high: i64) -> Result<(Vec<u8>, Vec<u8>)> {
    let a = low.div_euclid(1000);
    let b = high.div_euclid(1000);
    if a.div_euclid(1_i64 << 32) != b.div_euclid(1_i64 << 32) {
        return scan_range(&metadata.id, None);
    }
    let bound = |seconds: i64, fill: u8| -> Result<Vec<u8>> {
        let mut id = [fill; 12];
        id[..4].copy_from_slice(&(seconds as u32).to_be_bytes());
        let addr = record_address::address(metadata, &Bson::ObjectId(ObjectId::from_bytes(id)))?;
        Ok(document_key(&metadata.id, &addr))
    };
    Ok((bound(a, 0)?, exclusive_after(&bound(b, 255)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collection_validation_options::Options, timeseries::unpack::Rows};

    #[test]
    fn concurrent_appends_and_aborted_bucket_rewrites_keep_every_measurement() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let db = "measures";
        let name = "series";
        let physical = "system.buckets.series";
        let series = Series::parse(&Bson::Document(
            doc! {"timeField":"at","metaField":"device"},
        ))
        .unwrap();
        let mut options = Options::default();
        crate::timeseries::create::configure(&Document::new(), db, name, &series, &mut options)
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.create_timeseries(db, name, &series, &options, &store.expression_context())
            })
            .unwrap();
        let measurement = |seq: i32| {
            let device = if seq % 2 == 0 {
                doc! {"a":1,"b":2}
            } else {
                doc! {"b":2,"a":1}
            };
            doc! {"device":device,"at":bson::DateTime::from_millis(i64::from(seq)*10),"i":seq}
        };
        std::thread::scope(|scope| {
            let store = &store;
            for i in 0..4 {
                scope.spawn(move || {
                    let mut worker = store.attach_worker().unwrap();
                    for j in 0..5 {
                        let batch = (0..8)
                            .map(|k| measurement(i * 40 + j * 8 + k))
                            .collect::<Vec<_>>();
                        let docs = batch.iter().collect::<Vec<_>>();
                        let result = store
                            .insert_measurements(&mut worker, db, name, &docs, true)
                            .unwrap()
                            .unwrap();
                        assert_eq!(result.inserted, 8);
                        assert!(result.errors.is_empty());
                    }
                });
            }
        });
        let before = store
            .read_transaction(&mut worker, |tx| tx.scan(db, physical, None, 10))
            .unwrap();
        assert_eq!(before.len(), 1);
        let request =
            crate::collection_stats::Request::parse(&doc! {"collStats":name,"$db":db}).unwrap();
        let stats = |store: &Store, worker: &mut Worker| {
            store
                .collection_stats(worker, &request)
                .unwrap()
                .remove("timeseries")
                .unwrap()
                .as_document()
                .unwrap()
                .clone()
        };
        let before_stats = stats(&store, &mut worker);
        assert_eq!(before_stats.get_i32("numMeasurementsCommitted"), Ok(160));
        assert_eq!(before_stats.get_i32("numBucketInserts"), Ok(1));
        let abort: Result<()> = store.transaction(&mut worker, |tx| {
            let bucket = tx.logical_bucket(db, name)?.unwrap();
            let docs = [
                measurement(160),
                doc! {"at":bson::DateTime::from_millis(7200000),"device":"new"},
            ];
            let result = tx.append_measurements(
                db,
                name,
                &bucket,
                &[&docs[0], &docs[1]],
                true,
                &Directory::default(),
            )?;
            assert_eq!(result.inserted, 2);
            Err(Error::bad_value(
                "abort after rewriting one bucket and inserting another",
            ))
        });
        assert_eq!(abort.unwrap_err().code, 2);
        let saved = store
            .read_transaction(&mut worker, |tx| tx.scan(db, physical, None, 10))
            .unwrap();
        assert_eq!(before, saved);
        assert_eq!(before_stats, stats(&store, &mut worker));
        let mut rows = Rows::new(saved[0].1.clone(), "at", Some("device")).unwrap();
        let mut seen = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            assert_eq!(
                row.get_document("device")
                    .unwrap()
                    .keys()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
                ["a", "b"]
            );
            seen.push(row.get_i32("i").unwrap());
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..160).collect::<Vec<_>>());

        // Reopen several buckets in a single command. Reading the next
        // record's incarnation must see the transaction's staged changes.
        for step in 0..2 {
            let batch = (0..4)
                .map(|device| doc! {"device":device,"at":bson::DateTime::from_millis(step)})
                .collect::<Vec<_>>();
            let result = store
                .insert_measurements(
                    &mut worker,
                    db,
                    name,
                    &batch.iter().collect::<Vec<_>>(),
                    true,
                )
                .unwrap()
                .unwrap();
            assert_eq!(result.inserted, 4);
        }
        let buckets = store
            .read_transaction(&mut worker, |tx| tx.scan(db, physical, None, 10))
            .unwrap();
        assert_eq!(buckets.len(), 5);
        for (_, bucket) in buckets {
            if bucket.get_i32("meta").is_ok() {
                assert_eq!(
                    bucket.get_document("control").unwrap().get_i32("count"),
                    Ok(2)
                );
            }
        }
        let counters = stats(&store, &mut worker);
        assert_eq!(counters.get_i32("numMeasurementsCommitted"), Ok(168));
        assert_eq!(counters.get_i32("numBucketInserts"), Ok(5));
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cold = stats(&store, &mut worker);
        assert_eq!(cold.get_i32("bucketCount"), Ok(5));
        assert_eq!(cold.get("avgBucketSize"), counters.get("avgBucketSize"));
        assert!(!cold.contains_key("numMeasurementsCommitted"));
        let result = store
            .insert_measurements(&mut worker, db, name, &[&measurement(161)], true)
            .unwrap()
            .unwrap();
        assert_eq!(result.inserted, 1);
        let warm = stats(&store, &mut worker);
        assert_eq!(warm.get_i32("bucketCount"), Ok(5));
        assert_eq!(warm.get_i32("numMeasurementsCommitted"), Ok(1));
        assert_eq!(warm.get_i32("numBucketsReopened"), Ok(1));
    }
}
