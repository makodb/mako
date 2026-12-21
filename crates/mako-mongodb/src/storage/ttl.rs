//! Indexed expiration in short, committed batches. Catalog and index identities
//! are rechecked between batches; no record is retained across transactions.
use super::*;
use crate::index_bounds::{Bounds, Endpoint};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

mod monitor;
pub(crate) use monitor::{Metrics, Monitor};
mod images;
pub(crate) use images::ImageMetrics;

const BATCH_ENTRIES: usize = 32;
const BATCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEFERRED: usize = 1024;

#[derive(Clone)]
struct Target {
    database: String,
    collection: String,
    generation: [u8; 12],
    index: [u8; 12],
    after_bucket: Option<Vec<u8>>,
    image_scan: Option<Box<images::Scan>>,
}

pub(crate) struct Pass {
    after: Vec<u8>,
    targets: VecDeque<Target>,
    index_started: Instant,
    index_deleted: usize,
    started: Instant,
    deferred: VecDeque<Target>,
    policy: crate::parameters::TtlPolicy,
    deleted: usize,
    subpasses: usize,
}

impl Pass {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_policy(crate::parameters::Limits::default().ttl_policy())
    }

    fn with_policy(policy: crate::parameters::TtlPolicy) -> Self {
        Self {
            after: vec![0],
            targets: VecDeque::new(),
            index_started: Instant::now(),
            index_deleted: 0,
            started: Instant::now(),
            deferred: VecDeque::new(),
            policy,
            deleted: 0,
            subpasses: 1,
        }
    }

    fn reset_index(&mut self) {
        self.index_started = Instant::now();
        self.index_deleted = 0;
    }

    fn should_yield(&self) -> bool {
        self.policy.batch
            && self.deferred.len() < MAX_DEFERRED
            && ((self.policy.documents != 0 && self.index_deleted >= self.policy.documents)
                || (!self.policy.time.is_zero()
                    && self.index_started.elapsed() >= self.policy.time))
    }
}

impl Store {
    /// One catalog record or one bounded deletion batch. Advance the pass only
    /// after commit, so an aborted storage transaction cannot skip records.
    pub(crate) fn ttl_batch(
        &self,
        worker: &mut Worker,
        pass: &mut Pass,
        now: bson::DateTime,
    ) -> Result<bool> {
        if let Some(mut target) = pass.targets.front().cloned() {
            let (deleted, exhausted) =
                self.transaction(worker, |tx| tx.expire_batch(&mut target, now))?;
            if let (Some(scan), Some(node)) = (&mut target.image_scan, self.replica.get()) {
                node.image_metrics.committed(scan, deleted, exhausted);
            }
            pass.deleted += deleted;
            pass.index_deleted += deleted;
            // A batch may reach its target just as the index runs out of
            // expired rows. Recheck that index once to confirm exhaustion.
            let revisit = pass.should_yield() && (!exhausted || deleted > 0);
            if exhausted || revisit {
                pass.targets.pop_front();
                if revisit {
                    // Preserve a bucket scan's continuation across sub-passes.
                    // A long prefix of live buckets must not starve older data.
                    pass.deferred.push_back(target);
                }
                pass.reset_index();
            } else {
                *pass.targets.front_mut().unwrap() = target;
            }
            return Ok(true);
        }
        let next = self.transaction(worker, |tx| {
            let Some((key, value)) = tx.inner.scan(tx.table, &pass.after, Some(&[1]), 1)?.pop()
            else {
                return Ok(None);
            };
            let metadata = Collection::decode(&value)?;
            let split = key[1..]
                .iter()
                .position(|byte| *byte == 0)
                .ok_or_else(|| Error::new(1, "InternalError", "invalid catalog namespace"))?
                + 1;
            let database = std::str::from_utf8(&key[1..split])
                .map_err(|_| Error::new(1, "InternalError", "invalid catalog database"))?;
            let collection = std::str::from_utf8(&key[split + 1..])
                .map_err(|_| Error::new(1, "InternalError", "invalid catalog collection"))?;
            let mut targets = VecDeque::new();
            if metadata.database_epoch == tx.database_epoch(database)? {
                if metadata.clustered()
                    && (metadata.options.contains_key("expireAfterSeconds")
                        || (database == "config"
                            && collection == "system.preimages"
                            && self.replica.get().is_some()))
                {
                    targets.push_back(Target {
                        database: database.to_owned(),
                        collection: collection.to_owned(),
                        generation: metadata.generation,
                        index: metadata.identifier,
                        after_bucket: None,
                        image_scan: None,
                    });
                }
                for index in metadata.indexes {
                    if index.build.is_none()
                        && index.spec.contains_key("expireAfterSeconds")
                        && !crate::index_spec::hashed(&index.spec)
                        && !crate::text_search::catalog::is_text(&index.spec)
                    {
                        targets.push_back(Target {
                            database: database.to_owned(),
                            collection: collection.to_owned(),
                            generation: metadata.generation,
                            index: index.id,
                            after_bucket: None,
                            image_scan: None,
                        });
                    }
                }
            }
            Ok(Some((key, targets)))
        })?;
        if let Some((key, targets)) = next {
            pass.after = exclusive_after(&key);
            pass.targets = targets;
            pass.reset_index();
            return Ok(true);
        }
        if !pass.deferred.is_empty() {
            pass.targets = std::mem::take(&mut pass.deferred);
            if pass.started.elapsed() >= pass.policy.subpass {
                pass.started = Instant::now();
                pass.subpasses += 1;
            }
            pass.reset_index();
            return Ok(true);
        }
        Ok(false)
    }
}

impl DocumentTransaction<'_> {
    fn expire_batch(&mut self, target: &mut Target, now: bson::DateTime) -> Result<(usize, bool)> {
        let Some(metadata) = self.metadata(&target.database, &target.collection, false)? else {
            return Ok((0, true));
        };
        if metadata.generation != target.generation {
            return Ok((0, true));
        }
        if target.database == "config"
            && target.collection == "system.preimages"
            && metadata.identifier == target.index
        {
            return self.expire_images(target, &metadata, now);
        }
        // A queued target may outlive a collMod. Resolve the current lifetime
        // and ordering in the transaction that will remove the records.
        let (mut tree, reverse, seconds) =
            if metadata.clustered() && metadata.identifier == target.index {
                let Ok(seconds) = metadata.options.get_i64("expireAfterSeconds") else {
                    return Ok((0, true));
                };
                if let Some(options) = metadata.options.get("timeseries") {
                    let series = crate::timeseries::Series::parse(options)?;
                    let Some(cutoff) = seconds
                        .checked_mul(1000)
                        .and_then(|ms| now.timestamp_millis().checked_sub(ms))
                    else {
                        return Ok((0, true));
                    };
                    return self.expire_buckets(target, &metadata, &series, cutoff);
                }
                (
                    Tree::primary(&mut self.inner, self.table, &metadata, true)?,
                    false,
                    seconds,
                )
            } else {
                let Some(index) = metadata
                    .indexes
                    .iter()
                    .find(|index| index.id == target.index)
                else {
                    return Ok((0, true));
                };
                let Ok(seconds) = index.spec.get_i32("expireAfterSeconds") else {
                    return Ok((0, true));
                };
                if index.build.is_some()
                    || crate::index_spec::hashed(&index.spec)
                    || crate::text_search::catalog::is_text(&index.spec)
                {
                    return Ok((0, true));
                }
                let pattern = index.spec.get_document("key").expect("normalized index");
                let direction = pattern.values().next().expect("single-field TTL index");
                let reverse = crate::compare::compare(direction, &Bson::Int32(0))?
                    == std::cmp::Ordering::Less;
                let extra = if let Some(opts) = metadata.options.get("timeseries") {
                    i64::from(crate::timeseries::Series::parse(opts)?.window.span())
                } else {
                    0
                };
                (
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?,
                    reverse,
                    i64::from(seconds) + extra,
                )
            };
        let Some(cutoff) = seconds
            .checked_mul(1000)
            .and_then(|duration| now.timestamp_millis().checked_sub(duration))
        else {
            return Ok((0, true));
        };
        let bounds = date_bounds(cutoff, reverse)?;
        let mut records = BTreeSet::new();
        let mut entries = 0;
        let started = Instant::now();
        let exhausted = tree.visit_record_references(&bounds, reverse, |record| {
            records.insert(record);
            entries += 1;
            Ok(entries < BATCH_ENTRIES && started.elapsed() < Duration::from_millis(5))
        })?;
        let count = records.len();
        let mut bytes = 0;
        let mut deleted = 0;
        for key in records {
            let value = self
                .inner
                .get(self.table, &key)?
                .ok_or_else(|| Error::new(1, "InternalError", "missing TTL index record"))?;
            bytes += value.len();
            // The store gate protects the indexed date through this deletion.
            // Remove every index entry and record identity in the same commit.
            self.erase_record(
                &target.database,
                &target.collection,
                &metadata,
                &decode_document(value)?,
                &key,
            )?;
            deleted += 1;
            if bytes >= BATCH_BYTES || started.elapsed() >= Duration::from_millis(10) {
                break;
            }
        }
        Ok((deleted, exhausted && deleted == count))
    }

    /// The clustered key is an ObjectId whose seconds wrap outside the
    /// usual epoch. Check signed dates and the entire bucket window. A
    /// continuation bounds work even when no bucket is ready to expire.
    fn expire_buckets(
        &mut self,
        target: &mut Target,
        metadata: &Collection,
        series: &crate::timeseries::Series,
        cutoff: i64,
    ) -> Result<(usize, bool)> {
        let Some(start_limit) = cutoff.checked_sub(series.span_ms()) else {
            return Ok((0, true));
        };
        self.expire_scan(target, metadata, |doc, _| {
            doc.get_document("control").is_ok_and(|c| {
                let time = |name: &str| {
                    c.get_document(name)
                        .ok()
                        .and_then(|v| series.millis(v).ok())
                };
                time("min").is_some_and(|t| t <= start_limit)
                    && time("max").is_some_and(|t| t <= cutoff)
            })
        })
    }

    // The image identifier starts with the collection UUID. Scan with the
    // same bounded continuation used by time-series bucket expiration.
    fn expire_images(
        &mut self,
        target: &mut Target,
        metadata: &Collection,
        now: bson::DateTime,
    ) -> Result<(usize, bool)> {
        let Some(seconds) = self.image_lifetime()? else {
            return Ok((0, true));
        };
        let Some(cutoff) = seconds
            .checked_mul(1000)
            .and_then(|ms| now.timestamp_millis().checked_sub(ms))
        else {
            return Ok((0, true));
        };
        let mut scan = target.image_scan.take().unwrap_or_default();
        scan.begin();
        let result = self.internal_write(|tx| {
            tx.expire_scan(target, metadata, |doc, bytes| {
                scan.eligible(doc, bytes, cutoff)
            })
        })?;
        target.image_scan = Some(scan);
        Ok(result)
    }

    fn expire_scan(
        &mut self,
        target: &mut Target,
        metadata: &Collection,
        mut ready: impl FnMut(&Document, usize) -> bool,
    ) -> Result<(usize, bool)> {
        let (low, high) = scan_range(&metadata.id, target.after_bucket.as_deref())?;
        let mut records = Vec::new();
        let mut bytes = 0;
        let mut examined = 0;
        let mut error = None;
        let mut exhausted = true;
        let started = Instant::now();
        self.inner
            .visit_read_only(self.table, &low, Some(&high), false, |key, value| {
                let doc = match decode_document(value) {
                    Ok(d) => d,
                    Err(e) => {
                        error = Some(e);
                        return false;
                    }
                };
                if ready(&doc, value.len()) {
                    records.push((key.to_vec(), doc));
                }
                examined += 1;
                bytes += value.len();
                if examined >= BATCH_ENTRIES
                    || bytes >= BATCH_BYTES
                    || started.elapsed() >= Duration::from_millis(5)
                {
                    target.after_bucket = Some(key.to_vec());
                    exhausted = false;
                    return false;
                }
                true
            })?;
        if let Some(e) = error {
            return Err(e);
        }
        for (key, doc) in &records {
            self.erase_record(&target.database, &target.collection, metadata, doc, key)?;
        }
        Ok((records.len(), exhausted))
    }
}

fn date_bounds(cutoff: i64, reverse: bool) -> Result<Bounds> {
    let mut lower =
        crate::ordered_key::encode(&Bson::DateTime(bson::DateTime::from_millis(i64::MIN)))?;
    let mut upper =
        crate::ordered_key::encode(&Bson::DateTime(bson::DateTime::from_millis(cutoff)))?;
    if reverse {
        std::mem::swap(&mut lower, &mut upper);
        for byte in lower.iter_mut().chain(upper.iter_mut()) {
            *byte = !*byte;
        }
    }
    // Index keys append a record locator. The successor includes every locator
    // at the inclusive cutoff without including the next date or BSON type.
    Ok(Bounds::range(
        Endpoint::new(lower, true),
        Endpoint::new(prefix_successor(&upper), false),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashed_ttl_exclusion_matches_reference_survivors() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut count = 0;
        for line in include_str!("../../tests/fixtures/index_hashed_ttl.hex").lines() {
            let bytes: Vec<_> = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let fixture = crate::codec::decode(&bytes).unwrap();
            let name = fixture.get_array("case").unwrap()[0].as_str().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for document in fixture.get_array("documents").unwrap() {
                        tx.insert("hashed_ttl", name, document.as_document().unwrap())?;
                    }
                    Ok(())
                })
                .unwrap();
            let spec = crate::index_spec::normalize(fixture.get_document("spec").unwrap()).unwrap();
            store
                .create_indexes(&mut worker, "hashed_ttl", name, &[spec])
                .unwrap();
            drain(&store, &mut worker, fixture.get_i64("now").unwrap());
            drain(&store, &mut worker, fixture.get_i64("now").unwrap());
            let mut ids = store
                .read_transaction(&mut worker, |tx| {
                    Ok(tx
                        .scan("hashed_ttl", name, None, 100)?
                        .into_iter()
                        .map(|(_, document)| document.get_i32("_id").unwrap())
                        .collect::<Vec<_>>())
                })
                .unwrap();
            ids.sort();
            let expected: Vec<_> = fixture
                .get_array("survivors")
                .unwrap()
                .iter()
                .map(|value| value.as_i32().unwrap())
                .collect();
            assert_eq!(ids, expected, "{name}");
            count += 1;
        }
        assert_eq!(count, 6);
    }

    fn date(millis: i64) -> Bson {
        Bson::DateTime(bson::DateTime::from_millis(millis))
    }

    fn specs(direction: i32) -> Vec<Document> {
        [doc! {"key": {"a.t": direction}, "name": "ttl", "expireAfterSeconds": 1, "hidden": true, "sparse": true},
         doc! {"key": {"tag": 1}, "name": "tag", "unique": true}]
            .iter().map(|spec| crate::index_spec::normalize(spec).unwrap()).collect()
    }

    fn drain(store: &Store, worker: &mut Worker, now: i64) -> usize {
        let mut pass = Pass::new();
        for calls in 0..1000 {
            if !store
                .ttl_batch(worker, &mut pass, bson::DateTime::from_millis(now))
                .unwrap()
            {
                return calls;
            }
        }
        panic!("TTL pass failed to finish");
    }

    #[test]
    fn timeseries_partial_ttl_waits_for_the_whole_bucket_after_restart() {
        use crate::collection_validation_options::Options;
        use crate::timeseries::Series;
        let home = tempfile::tempdir().unwrap();
        let physical = "system.buckets.meter";
        let open = || Store::open(home.path()).unwrap();
        let survivors = |store: &Store, worker: &mut Worker| {
            let mut ids = store
                .read_transaction(worker, |tx| tx.scan("ttl", physical, None, 100))
                .unwrap()
                .into_iter()
                .map(|(_, bucket)| bucket.get_i32("meta").unwrap())
                .collect::<Vec<_>>();
            ids.sort_unstable();
            ids
        };
        {
            let store = open();
            let mut worker = store.attach_worker().unwrap();
            let series = Series::parse(&Bson::Document(doc! {
                "timeField":"at", "metaField":"device",
                "bucketRoundingSeconds":60, "bucketMaxSpanSeconds":60
            }))
            .unwrap();
            let mut options = Options::default();
            crate::timeseries::create::configure(
                &Document::new(),
                "ttl",
                "meter",
                &series,
                &mut options,
            )
            .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_timeseries(
                        "ttl",
                        "meter",
                        &series,
                        &options,
                        &store.expression_context(),
                    )
                })
                .unwrap();
            let row = |id, ms| doc! {"at":date(ms),"device":id};
            let docs = [
                row(1, 0),
                row(1, 59000),
                row(2, 0),
                row(3, 0),
                row(1, 61000),
            ];
            let result = store
                .insert_measurements(
                    &mut worker,
                    "ttl",
                    "meter",
                    &docs.iter().collect::<Vec<_>>(),
                    true,
                )
                .unwrap()
                .unwrap();
            assert_eq!(result.inserted, 5);
            let request = crate::index_command::Create {
                quorum: None,
                collection: "meter".into(),
                strict: false,
                specs: vec![
                    doc! {"key":{"at":-1},"name":"earlier","expireAfterSeconds":10,
                    "partialFilterExpression":{"device":1},"hidden":true},
                    doc! {"key":{"at":1},"name":"later","expireAfterSeconds":20,
                    "partialFilterExpression":{"device":2}},
                ],
            };
            store
                .create_indexes_command(&mut worker, "ttl", &request)
                .unwrap();
            drain(&store, &mut worker, 69999);
            assert_eq!(survivors(&store, &mut worker), [1, 1, 2, 3]);
        }
        let store = open();
        let mut worker = store.attach_worker().unwrap();
        for (now, remaining) in [
            (70000, vec![1, 2, 3]),
            (80000, vec![1, 3]),
            (130000, vec![3]),
        ] {
            drain(&store, &mut worker, now);
            assert_eq!(survivors(&store, &mut worker), remaining);
        }
    }

    #[test]
    fn timeseries_expiration_uses_signed_windows_and_survives_reopen() {
        use crate::collection_validation_options::Options;
        use crate::timeseries::{unpack::Rows, Series};
        let home = tempfile::tempdir().unwrap();
        let physical = "system.buckets.weather";
        let open = || Store::open(home.path()).unwrap();
        {
            let store = open();
            let mut worker = store.attach_worker().unwrap();
            let mut options = Options::default();
            options
                .field(&"expireAfterSeconds".into(), &Bson::Int32(1), "create")
                .unwrap();
            let series=Series::parse(&Bson::Document(doc! {"timeField":"at","metaField":"device","bucketRoundingSeconds":60,"bucketMaxSpanSeconds":60})).unwrap();
            crate::timeseries::create::configure(
                &Document::new(),
                "ttl",
                "weather",
                &series,
                &mut options,
            )
            .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_timeseries(
                        "ttl",
                        "weather",
                        &series,
                        &options,
                        &store.expression_context(),
                    )
                })
                .unwrap();
            let mut measurements = (0..80)
                .map(|i| doc! {"at":date(1000),"device":i})
                .collect::<Vec<_>>();
            measurements.push(doc! {"at":date(-315619200000),"device":80});
            measurements.push(doc! {"at":date(5680281600000),"device":81});
            let result = store
                .insert_measurements(
                    &mut worker,
                    "ttl",
                    "weather",
                    &measurements.iter().collect::<Vec<_>>(),
                    true,
                )
                .unwrap()
                .unwrap();
            assert_eq!(result.inserted, 82);
            assert!(result.errors.is_empty());
            drain(&store, &mut worker, 60999);
            assert_eq!(
                store
                    .read_transaction(&mut worker, |tx| tx.scan("ttl", physical, None, 100))
                    .unwrap()
                    .len(),
                81
            );
        }
        {
            let store = open();
            let mut worker = store.attach_worker().unwrap();
            let later = doc! {"at":date(59000),"device":3,"sample":9};
            let result = store
                .insert_measurements(&mut worker, "ttl", "weather", &[&later], true)
                .unwrap()
                .unwrap();
            assert_eq!(result.inserted, 1);
            let saved = store
                .read_transaction(&mut worker, |tx| tx.scan("ttl", physical, None, 100))
                .unwrap();
            assert_eq!(saved.len(), 81);
            let (_, bucket) = saved
                .into_iter()
                .find(|(_, d)| d.get_i32("meta") == Ok(3))
                .unwrap();
            let mut rows = Rows::new(bucket, "at", Some("device")).unwrap();
            assert_eq!(
                rows.next().unwrap(),
                Some(doc! {"at":date(1000),"device":3})
            );
            assert_eq!(rows.next().unwrap(), Some(later));
            assert!(rows.next().unwrap().is_none());
            assert!(drain(&store, &mut worker, 61000) > 2);
            let saved = store
                .read_transaction(&mut worker, |tx| tx.scan("ttl", physical, None, 100))
                .unwrap();
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].1.get_i32("meta"), Ok(81));
        }
    }

    #[test]
    fn clustered_expiration_rechecks_collmod_and_survives_reopen() {
        use crate::{collection_validation_options::Options, index_modify::Request};
        let home = tempfile::tempdir().unwrap();
        {
            let store = Store::open(home.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let mut options = Options::default();
            for (name, value) in &doc! {
                "clusteredIndex":{"key":{"_id":1},"unique":true,"name":"clock"},
                "expireAfterSeconds":1
            } {
                assert!(options.field(name, value, "create").unwrap());
            }
            store
                .transaction(&mut worker, |tx| {
                    tx.create_validated_collection(
                        "ttl",
                        "logs",
                        &options,
                        &store.expression_context(),
                    )?;
                    let ids = [
                        date(1001),
                        date(1000),
                        Bson::Null,
                        0.into(),
                        date(i64::MIN),
                        date(2000),
                    ];
                    for (tag, id) in ids.into_iter().enumerate() {
                        tx.insert("ttl", "logs", &doc! {"_id":id, "tag":tag as i32})?;
                    }
                    Ok(())
                })
                .unwrap();
            store
                .create_indexes(&mut worker, "ttl", "logs", &[specs(1)[1].clone()])
                .unwrap();
            let mut pass = Pass::new();
            let now = bson::DateTime::from_millis(2000);
            while pass.targets.is_empty() {
                assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap());
            }
            let change = |seconds: Bson| {
                Request::parse(&doc! {"collMod":"logs", "expireAfterSeconds":seconds, "$db":"ttl"})
                    .unwrap()
            };
            store
                .transaction(&mut worker, |tx| {
                    tx.modify_collection("ttl", "logs", &change("off".into()))
                })
                .unwrap();
            assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap());
            store
                .transaction(&mut worker, |tx| {
                    assert_eq!(tx.scan("ttl", "logs", None, 10)?.len(), 6);
                    tx.modify_collection("ttl", "logs", &change(1.into()))
                })
                .unwrap();
        }
        let store = Store::open(home.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        drain(&store, &mut worker, 2000);
        store
            .transaction(&mut worker, |tx| {
                let ids: Vec<_> = tx
                    .scan("ttl", "logs", None, 10)?
                    .into_iter()
                    .map(|(_, row)| row.get("_id").unwrap().clone())
                    .collect();
                assert_eq!(ids, [Bson::Null, 0.into(), date(1001), date(2000)]);
                // A removed document's unique secondary key can be reused.
                tx.insert("ttl", "logs", &doc! {"_id":date(3000), "tag":1})?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn date_range_expiration_handles_multikey_hidden_sparse_and_reverse_indexes() {
        for direction in [1, -1] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let rows = vec![
                doc! {"_id": 0, "a": {"t": date(i64::MIN)}},
                doc! {"_id": 1, "a": {"t": date(1000)}},
                doc! {"_id": 2, "a": {"t": date(1001)}},
                doc! {"_id": 3, "a": {"t": [date(5000), date(999)]}},
                doc! {"_id": 4, "a": [{"t": date(1000)}, {"t": date(8000)}]},
                doc! {"_id": 5, "a": {"t": ["old", 0, date(999), date(1000)]}},
                doc! {"_id": 6, "a": {"t": "1960-01-01"}},
                doc! {"_id": 7, "a": {"t": 0}},
                doc! {"_id": 8, "a": {"t": Bson::Null}},
                doc! {"_id": 9},
                doc! {"_id": 10, "a": {"t": Vec::<Bson>::new()}},
                doc! {"_id": 11, "a": {"t": [[date(0)]]}},
            ];
            store
                .transaction(&mut worker, |tx| {
                    for mut row in rows {
                        row.insert("tag", row.get_i32("_id").unwrap());
                        tx.insert("ttl", "rows", &row)?;
                    }
                    Ok(())
                })
                .unwrap();
            store
                .create_indexes(&mut worker, "ttl", "rows", &specs(direction))
                .unwrap();
            drain(&store, &mut worker, 2000);
            store
                .transaction(&mut worker, |tx| {
                    let mut ids: Vec<_> = tx
                        .scan("ttl", "rows", None, 100)?
                        .iter()
                        .map(|(_, row)| row.get_i32("_id").unwrap())
                        .collect();
                    ids.sort();
                    assert_eq!(ids, vec![2, 6, 7, 8, 9, 10, 11]);
                    // Reusing both identifier and unique secondary key proves the
                    // background delete removed their entries atomically.
                    tx.insert(
                        "ttl",
                        "rows",
                        &doc! {"_id": 0, "tag": 0, "a": {"t": date(1001)}},
                    )?;
                    Ok(())
                })
                .unwrap();
            drop(worker);
            drop(store);
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            drain(&store, &mut worker, 2001);
            assert!(store
                .transaction(&mut worker, |tx| tx.get("ttl", "rows", &0.into()))
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn batches_yield_and_recheck_updates_and_collection_recreation() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .create_indexes(&mut worker, "ttl", "rows", &specs(1))
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..100 {
                    tx.insert(
                        "ttl",
                        "rows",
                        &doc! {"_id": id, "tag": id, "a": {"t": date(0)}},
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let now = bson::DateTime::from_millis(2000);
        let mut pass = Pass::new();
        assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap()); // catalog
        assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap()); // bounded deletion
        let remaining = store
            .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 200))
            .unwrap();
        assert!((68..100).contains(&remaining.len()));
        let id = remaining[0].1.get_i32("_id").unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.delete("ttl", "rows", &id.into())?;
                tx.insert(
                    "ttl",
                    "rows",
                    &doc! {"_id": id, "tag": id, "a": {"t": date(5000)}},
                )?;
                Ok(())
            })
            .unwrap();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 200))
                .unwrap()
                .len(),
            1
        );
        let mut pass = Pass::new();
        assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.drop_collection("ttl", "rows")?;
                tx.insert(
                    "ttl",
                    "rows",
                    &doc! {"_id": 99, "tag": 99, "a": {"t": date(0)}},
                )?;
                Ok(())
            })
            .unwrap();
        store
            .create_indexes(&mut worker, "ttl", "rows", &specs(1))
            .unwrap();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert!(store
            .transaction(&mut worker, |tx| tx.get("ttl", "rows", &99.into()))
            .unwrap()
            .is_some());
        drain(&store, &mut worker, 2000);
        assert!(store
            .transaction(&mut worker, |tx| tx.get("ttl", "rows", &99.into()))
            .unwrap()
            .is_none());
    }

    #[test]
    fn failed_expiration_rolls_back_all_index_and_record_changes() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .create_indexes(&mut worker, "ttl", "rows", &specs(1))
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert(
                    "ttl",
                    "rows",
                    &doc! {"_id": 1, "tag": 1, "a": {"t": date(0)}},
                )?;
                Ok(())
            })
            .unwrap();
        let mut pass = Pass::new();
        let now = bson::DateTime::from_millis(2000);
        store.ttl_batch(&mut worker, &mut pass, now).unwrap();
        let result: Result<()> = store.transaction(&mut worker, |tx| {
            assert_eq!(
                tx.expire_batch(pass.targets.front_mut().unwrap(), now)?.0,
                1
            );
            Err(Error::bad_value("injected abort after TTL deletion"))
        });
        assert_eq!(result.unwrap_err().code, 2);
        assert!(store
            .transaction(&mut worker, |tx| tx.get("ttl", "rows", &1.into()))
            .unwrap()
            .is_some());
        // A subsequent index scan finds the rolled-back entry and removes it.
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert!(store
            .transaction(&mut worker, |tx| tx.get("ttl", "rows", &1.into()))
            .unwrap()
            .is_none());
    }

    #[test]
    fn large_records_obey_byte_budget_and_dropped_indexes_are_not_reused() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .create_indexes(&mut worker, "ttl", "rows", &specs(1))
            .unwrap();
        for id in 0..2 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("ttl", "rows", &doc! {
                "_id": id, "tag": id, "a": {"t": date(0)}, "payload": "x".repeat(BATCH_BYTES)
            })
                })
                .unwrap();
        }
        let now = bson::DateTime::from_millis(2000);
        let mut pass = Pass::new();
        store.ttl_batch(&mut worker, &mut pass, now).unwrap();
        store.ttl_batch(&mut worker, &mut pass, now).unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 10))
                .unwrap()
                .len(),
            1
        );
        store
            .transaction(&mut worker, |tx| {
                tx.drop_indexes(
                    "ttl",
                    "rows",
                    &crate::index_command::Selection::Name("ttl".into()),
                )??;
                Ok(())
            })
            .unwrap();
        store
            .create_indexes(&mut worker, "ttl", "rows", &specs(1)[..1])
            .unwrap();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 10))
                .unwrap()
                .len(),
            1
        );
        drain(&store, &mut worker, 2000);
        assert!(store
            .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 10))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn deep_identifiers_and_secondary_values_do_not_require_result_key_decoding() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let directory = tempfile::tempdir().unwrap();
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                let mut value = Bson::Int32(1);
                for _ in 0..100 {
                    value = Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                        code: "x".into(),
                        scope: doc! {"x": value},
                    });
                }
                store
                    .transaction(&mut worker, |tx| {
                        tx.insert(
                            "ttl",
                            "rows",
                            &doc! {"_id": value.clone(), "tag": value, "a": {"t": date(0)}},
                        )?;
                        Ok(())
                    })
                    .unwrap();
                store
                    .create_indexes(&mut worker, "ttl", "rows", &specs(1))
                    .unwrap();
                drain(&store, &mut worker, 2000);
                assert!(store
                    .transaction(&mut worker, |tx| tx.scan("ttl", "rows", None, 10))
                    .unwrap()
                    .is_empty());
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
