//! Read one bounded interval from a single committed snapshot. Continuation
//! keys are BSON values, so no storage cursor survives a catalog change.
use super::*;
use crate::{
    catalog::Collection,
    identifier_index::Tree,
    index_bounds::{Bounds, Endpoint},
    index_key::Pattern,
    md5::Md5,
    storage::{backend::Transaction, record_address, RECORD_LOCATOR_ID_KIND, RECORD_LOCATOR_KIND},
};

#[derive(Default)]
pub(super) struct Position {
    start: Option<Document>,
    index: Option<[u8; 12]>,
    logical_start: Option<Vec<u8>>,
}

pub(super) struct Batch {
    pub count: u64,
    pub bytes: u64,
    pub start: Document,
    pub end: Document,
    pub read_at: Timestamp,
    pub hash: String,
    pub same: u64,
    pub spec: Option<Document>,
    pub last_key: Option<Document>,
    pub next: Option<Position>,
    pub warnings: Vec<Document>,
    warning_bytes: usize,
}

impl Batch {
    fn full(&self, options: &Options, cost: u64, elapsed: Duration) -> bool {
        self.count > 0
            && (self.count >= options.docs.min(options.count)
                || self.warning_bytes >= 4 * 1024 * 1024
                || self.bytes.saturating_add(cost) > options.size
                || elapsed >= options.time)
    }
}

fn interrupted(shutdown: &AtomicBool) -> Result<()> {
    crate::session_cache::check_interrupt()?;
    if shutdown.load(Ordering::Acquire) {
        return Err(Error::new(
            11600,
            "InterruptedAtShutdown",
            "dbCheck interrupted by shutdown",
        ));
    }
    Ok(())
}

fn invalid(msg: &str) -> Error {
    Error::new(301, "DataCorruptionDetected", msg)
}

fn missing_keys(
    txn: &mut Transaction<'_>,
    table: u64,
    meta: &Collection,
    record: &[u8],
    row: &Document,
    patterns: &[(&crate::catalog::Index, Pattern)],
) -> Result<u64> {
    if patterns.is_empty() {
        return Ok(0);
    }
    let mut forward = record.to_vec();
    forward[0] = RECORD_LOCATOR_ID_KIND;
    let id = txn
        .get_read_only(table, &forward)?
        .ok_or_else(|| invalid("missing document locator"))?;
    if id.len() != 12 {
        return Err(invalid("invalid document locator"));
    }
    let mut locator = vec![RECORD_LOCATOR_KIND];
    locator.extend_from_slice(&record[1..13]);
    locator.extend(id);
    if txn.get_read_only(table, &locator)?.as_deref() != Some(record) {
        return Err(invalid("stale document locator"));
    }
    record_address::order_locator(meta, record, row, &mut locator)?;
    let mut n = 0;
    for (index, pattern) in patterns {
        let mut tree = Tree::secondary(txn, table, index.id, &index.spec, true)?;
        for mut key in pattern.keys(row)? {
            key.extend_from_slice(&locator[25..]);
            key.extend_from_slice(&locator[13..25]);
            if !tree.contains(&key)? {
                return Err(invalid("missing index key"));
            }
            n += 1;
        }
    }
    Ok(n)
}

fn supported(index: &crate::catalog::Index) -> bool {
    !crate::wildcard::is_wildcard(&index.spec)
        && !crate::geo::index::geographic(&index.spec)
        && !crate::text_search::catalog::is_text(&index.spec)
}

// A default bound contains one value even for a compound index. Supplied
// fields are positional and only the health record uses the pattern names.
fn boundary(pattern: &Document, explicit: Option<&Document>, upper: bool) -> Document {
    let mut names = pattern.keys();
    if let Some(bound) = explicit {
        return bound
            .iter()
            .map(|(name, value)| (names.next().unwrap_or(name).clone(), value.clone()))
            .collect();
    }
    let default = if upper { Bson::MaxKey } else { Bson::MinKey };
    names
        .next()
        .map(|key| (key.clone(), default))
        .into_iter()
        .collect()
}

fn bound(pattern: &Document, bound: &Document, upper: bool) -> Result<Vec<u8>> {
    if bound.len() <= pattern.len() {
        return crate::data_size::extend(pattern, bound, upper);
    }
    let prefix = bound
        .iter()
        .take(pattern.len())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    crate::data_size::extend(pattern, &prefix, upper)
}

impl DocumentTransaction<'_> {
    pub(super) fn check_batch(
        &mut self,
        check: &Check,
        target: &CollectionId,
        position: &Position,
        shutdown: &AtomicBool,
    ) -> Result<Batch> {
        let started = Instant::now();
        let options = &check.options;
        let ns = check.ns(target);
        let meta = self
            .catalog_entry(&check.db, &target.name)?
            .filter(|m| m.uuid == target.uuid)
            .ok_or_else(|| {
                Error::new(
                    26,
                    "NamespaceNotFound",
                    format!("collection {ns} was dropped or replaced"),
                )
            })?;
        let extra = options.mode == Mode::Extra;
        if extra && options.index == "_id_" && meta.clustered() {
            return Err(Error::new(
                428,
                "DbCheckAttemptOnClusteredCollectionIdIndex",
                "Clustered collection doesn't have an _id index.",
            ));
        }
        let secondary = if extra && options.index != "_id_" {
            Some(
                meta.indexes
                    .iter()
                    .find(|i| {
                        i.build.is_none()
                            && i.spec.get_str("name") == Ok(options.index.as_str())
                            && position.index.is_none_or(|id| id == i.id)
                    })
                    .ok_or_else(|| {
                        Error::new(
                            27,
                            "IndexNotFound",
                            format!(
                                "cannot find index {} for ns {ns} and uuid {}",
                                options.index, target.uuid
                            ),
                        )
                    })?,
            )
        } else {
            None
        };
        let spec = secondary.map_or_else(|| meta.identifier_spec(), |index| index.information());
        if secondary.is_some_and(|index| !supported(index)) {
            return Err(Error::new(
                85,
                "IndexOptionsConflict",
                format!(
                    "index type is not supported, indexName: {} for ns {ns} and uuid {}",
                    options.index, target.uuid
                ),
            ));
        }
        let pattern = spec
            .get_document("key")
            .map_err(|_| invalid("index lacks key pattern"))?;
        let start = boundary(
            pattern,
            position.start.as_ref().or(options.start.as_ref()),
            false,
        );
        let end = boundary(pattern, options.end.as_ref(), true);
        let read_at = self.restore_replica_time()?.unwrap_or(Timestamp {
            time: 1,
            increment: 0,
        });
        let mut batch = Batch {
            count: 0,
            bytes: 0,
            start,
            end,
            read_at,
            hash: String::new(),
            same: 0,
            spec: extra.then(|| spec.clone()),
            last_key: None,
            next: None,
            warnings: Vec::new(),
            warning_bytes: 0,
        };
        let mut hash = Md5::new();
        let mut tree = match secondary {
            Some(index) => {
                Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?
            }
            None => Tree::primary(&mut self.inner, self.table, &meta, true)?,
        };
        let bounds = if batch.start.is_empty() {
            Bounds::empty()
        } else if secondary.is_some() {
            let low = match &position.logical_start {
                Some(value) => value.clone(),
                None => bound(pattern, &batch.start, false)?,
            };
            let high = bound(pattern, &batch.end, true)?;
            // The first ordered type tag is in 1..=254 in either direction.
            // Exclude the successor so every suffix of the final key fits.
            let after = crate::storage::prefix_successor(&high);
            Bounds::range(Endpoint::new(low, true), Endpoint::new(after, false))
        } else {
            let lower = tree.identifier_key(batch.start.values().next().expect("nonempty"))?;
            let upper = tree.identifier_key(batch.end.values().next().unwrap_or(&Bson::MaxKey))?;
            Bounds::range(Endpoint::new(lower, extra), Endpoint::new(upper, true))
        };
        if extra {
            let mut previous = Vec::new();
            tree.check_index_keys(&bounds, options.skip_lookup, |logical, values| {
                interrupted(shutdown)?;
                let key = crate::key_string::index_key(pattern, &values)?;
                // Equal keys form a single range. Stop at the first distinct
                // key beyond the target and resume there inclusively.
                if logical != previous && batch.full(options, key.len() as u64, started.elapsed()) {
                    if position
                        .logical_start
                        .as_deref()
                        .is_some_and(|old| logical <= old)
                    {
                        return Err(invalid("dbCheck index cursor did not advance"));
                    }
                    batch.end = batch.last_key.clone().expect("a completed key");
                    batch.next = Some(Position {
                        start: Some(values),
                        index: secondary.map(|i| i.id),
                        logical_start: Some(logical.to_vec()),
                    });
                    return Ok(false);
                }
                if logical != previous {
                    previous = logical.to_vec();
                    batch.same = 0;
                }
                batch.same += 1;
                batch.count += 1;
                batch.bytes += key.len() as u64;
                hash.update(&key);
                batch.last_key = Some(values);
                Ok(true)
            })?;
        } else {
            let mut last = None;
            let mut patterns = Vec::new();
            if options.mode == Mode::Missing {
                for index in meta
                    .indexes
                    .iter()
                    .filter(|i| i.build.is_none() && supported(i))
                {
                    patterns.push((index, Pattern::new(&index.spec)?));
                }
            }
            let table = self.table;
            tree.check_records(&bounds, |txn, record, bytes, row| {
                interrupted(shutdown)?;
                if batch.full(options, bytes.len() as u64, started.elapsed()) {
                    batch.end = last.take().expect("a completed document");
                    batch.next = Some(Position {
                        start: Some(batch.end.clone()),
                        ..Default::default()
                    });
                    return Ok(false);
                }
                let id = row
                    .get("_id")
                    .ok_or_else(|| invalid("document missing _id"))?;
                if let Some(warning) = conformance::warning(options, &meta, record, row, id)? {
                    batch.warning_bytes += crate::codec::encode(&warning)?.len();
                    batch.warnings.push(warning);
                }
                last = Some(doc! {"_id":id.clone()});
                hash.update(bytes);
                batch.bytes += bytes.len() as u64;
                batch.count += 1 + missing_keys(txn, table, &meta, record, row, &patterns)?;
                Ok(true)
            })?;
        }
        batch.hash = hash.hex();
        Ok(batch)
    }
}
