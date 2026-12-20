//! Read-only collection statistics over active native records and SST ranges.
use super::backend::DiskUsage;
use super::*;
use crate::collection_stats::{Detail, Request};
use std::sync::TryLockError;

impl Store {
    pub(crate) fn collection_stats(
        &self,
        worker: &mut Worker,
        request: &Request,
    ) -> Result<Document> {
        self.database.check_worker(worker)?;
        request.check_deadline()?;
        let guard = loop {
            match self.gate.try_lock() {
                Ok(guard) => break Some(guard),
                Err(TryLockError::Poisoned(_)) => {
                    return Err(Error::new(1, "InternalError", "document store is poisoned"))
                }
                Err(TryLockError::WouldBlock) => {
                    // This gate spans all databases. Resolve an aggregation
                    // source against a committed catalog snapshot even if
                    // unrelated work prevents sampling its counters.
                    if !request.wait_for_lock && !matches!(request.detail, Detail::Command) {
                        break None;
                    }
                    // The reference returns only the namespace if it cannot
                    // acquire its collection lock within the requested interval.
                    if !request.wait_for_lock || request.check_deadline().is_err() {
                        return Ok(doc! {"ns": request.namespace(), "ok": 1.0});
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        };
        let mut transaction = worker.begin_snapshot_read()?;
        let result = self.read_collection_stats(&mut transaction, request, guard);
        finish_snapshot_read(transaction, result)
    }

    fn read_collection_stats(
        &self,
        transaction: &mut Transaction<'_>,
        request: &Request,
        guard: Option<std::sync::MutexGuard<'_, BTreeSet<String>>>,
    ) -> Result<Document> {
        request.check_deadline()?;
        // Read namespaces permit dollar signs. Use their validated bytes rather
        // than the more restrictive write-command namespace constructor.
        let mut key = vec![0];
        key.extend(request.database.as_bytes());
        key.push(0);
        let mut epoch_key = vec![3];
        epoch_key.extend(request.database.as_bytes());
        let epoch: [u8; 12] = match transaction.get_read_only(self.table, &epoch_key)? {
            None => [0; 12],
            Some(value) => value.try_into().map_err(|_| {
                Error::new(1, "InternalError", "invalid database generation record")
            })?,
        };
        let view =
            self.view_snapshot(transaction, &request.database, &request.collection, epoch)?;
        let name = view
            .as_ref()
            .map_or(request.collection.as_str(), |v| v.source.as_str());
        key.extend(name.as_bytes());
        let metadata = transaction
            .get_read_only(self.table, &key)?
            .map(|bytes| Collection::decode(&bytes))
            .transpose()?
            .filter(|metadata| metadata.database_epoch == epoch);
        let metadata = if let Some(view) = &view {
            match metadata
                .map(|m| timeseries::Bucket::from_view(view, m))
                .transpose()?
                .flatten()
            {
                Some(bucket) => Some(bucket.metadata),
                None if matches!(request.detail, Detail::Namespace) => {
                    return Ok(doc! {"ns":request.namespace()})
                }
                None => return Err(view.read_only_error(&request.database)),
            }
        } else {
            metadata
        };
        let ns = if matches!(request.detail, Detail::Command) {
            crate::operation::resolved_source(&request.database, &request.collection, name);
            request.namespace()
        } else {
            format!("{}.{name}", request.database)
        };
        if matches!(request.detail, Detail::Namespace) {
            return Ok(doc! {"ns":ns});
        }
        let Some(metadata) = metadata else {
            if !matches!(request.detail, Detail::Command) {
                let field = if matches!(request.detail, Detail::Storage) {
                    "storageStats"
                } else if matches!(request.detail, Detail::Query) {
                    "queryExecStats"
                } else {
                    "count"
                };
                return Err(Error::new(26, "NamespaceNotFound", format!(
                    "Unable to retrieve {field} in $collStats stage :: caused by :: Collection [{}] not found.",
                    request.namespace()
                )));
            }
            return Ok(
                doc! {"ns": request.namespace(), "size": 0, "count": 0, "numOrphanDocs": 0,
                "storageSize": 0, "totalSize": 0, "nindexes": 0, "totalIndexSize": 0,
                "indexDetails": {}, "indexSizes": {}, "scaleFactor": request.scale, "ok": 1.0},
            );
        };
        let Some(guard) = guard else {
            return Ok(doc! {"ns":ns,"ok":1.0});
        };
        // Capture the generation and its counters at the same commit as
        // the native snapshot. Release the gate before scanning records.
        let logical = name
            .strip_prefix(crate::timeseries::PREFIX)
            .filter(|_| metadata.options.contains_key("timeseries"));
        let activity = logical.and_then(|name| {
            self.open_buckets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .activity
                .lookup(&request.database, name, metadata.generation)
        });
        let scans = request.query_exec.then(|| {
            self.index_usage
                .scans(&request.database, metadata.identifier)
        });
        drop(guard);
        if let Detail::Query = request.detail {
            return Ok(doc! {"ns":ns,"queryExecStats":scans});
        }
        let mut count = 0_u64;
        let mut size = 0_u64;
        let mut failure = None;
        let prefix = identifier_index::prefix(1, &metadata.id);
        transaction.visit_read_only(
            self.table,
            &prefix,
            Some(&prefix_successor(&prefix)),
            false,
            |_, value| {
                let step = (|| -> Result<()> {
                    request.check_deadline()?;
                    add(&mut count, 1)?;
                    add(&mut size, value.len() as u64)
                })();
                if let Err(error) = step {
                    failure = Some(error);
                    false
                } else {
                    true
                }
            },
        )?;
        if let Some(error) = failure {
            return Err(error);
        }
        if matches!(request.detail, Detail::Count) {
            let mut result = doc! {"ns":ns,"count": number(count)?};
            if let Some(scans) = scans {
                result.insert("queryExecStats", scans);
            }
            return Ok(result);
        }
        let usage = self.database.disk_usage(self.table)?;
        let scale = request.scale as u64;
        let mut result = doc! {"ns": ns, "size": number(size / scale)?};
        if logical.is_some() {
            let mut series = doc! {"bucketsNs":format!("{}.{name}",request.database),"bucketCount":number(count)?};
            if let Some(average) = size.checked_div(count) {
                series.insert("avgBucketSize", number(average)?);
            }
            if let Some(activity) = activity {
                series.extend(activity.describe());
            }
            result.insert("timeseries", series);
        } else {
            result.insert("count", number(count)?);
            if let Some(average) = size.checked_div(count) {
                result.insert("avgObjSize", number(average)?);
            }
        }
        result.insert("numOrphanDocs", 0);
        let mut storage = ranges(
            &usage,
            &metadata.id,
            &[
                1,
                RECORD_GENERATION_KIND,
                RECORD_LOCATOR_ID_KIND,
                RECORD_LOCATOR_KIND,
            ],
            request,
        )?;
        if metadata.sequenced() || metadata.capped() {
            add(
                &mut storage,
                ranges(&usage, &metadata.id, &[CAPPED_USAGE_KIND], request)?,
            )?;
        }
        result.insert("storageSize", number(storage / scale)?);
        // Immutable SSTs have no reusable space reserved to this collection.
        result.insert("freeStorageSize", 0);
        result.insert("capped", metadata.capped());
        if metadata.capped() {
            let size = metadata
                .options
                .get("size")
                .and_then(|value| value.as_i64().or_else(|| value.as_i32().map(i64::from)))
                .ok_or_else(overflow)?;
            result.insert("max", metadata.options.get_i32("max").unwrap_or(0));
            result.insert("maxSize", number(size as u64 / scale)?);
        }
        result.insert(
            "nindexes",
            number(
                metadata.index_count(name) as u64
                    + u64::from(metadata.clustered() && logical.is_none()),
            )?,
        );
        result.insert("indexDetails", Document::new());
        let mut index_sizes = Document::new();
        let mut index_builds = Vec::new();
        let mut index_size = 0;
        for (name, id) in std::iter::once(("_id_", &metadata.identifier))
            .filter(|_| request.collection != crate::profiler::COLLECTION && !metadata.clustered())
            .chain(metadata.indexes.iter().map(|index| {
                (
                    index.spec.get_str("name").expect("validated index name"),
                    &index.id,
                )
            }))
        {
            let bytes = ranges(
                &usage,
                id,
                &[
                    identifier_index::NODE_KIND,
                    identifier_index::ENTRY_KIND,
                    identifier_index::MULTIKEY_KIND,
                ],
                request,
            )?;
            add(&mut index_size, bytes)?;
            index_sizes.insert(name, number(bytes / scale)?);
        }
        for index in &metadata.indexes {
            if index.build.is_some() {
                index_builds.push(Bson::String(
                    index
                        .spec
                        .get_str("name")
                        .expect("validated index name")
                        .to_owned(),
                ));
            }
        }
        result.insert("indexBuilds", index_builds);
        result.insert("totalIndexSize", number(index_size / scale)?);
        result.insert("indexSizes", index_sizes);
        let mut total = storage;
        add(&mut total, index_size)?;
        result.insert("totalSize", number(total / scale)?);
        result.insert("scaleFactor", request.scale);
        if let Some(scans) = scans {
            result.insert("queryExecStats", scans);
        }
        result.insert("ok", 1.0);
        request.check_deadline()?;
        Ok(result)
    }
}

fn ranges(usage: &DiskUsage, id: &[u8; 12], kinds: &[u8], request: &Request) -> Result<u64> {
    let mut size = 0;
    for kind in kinds {
        request.check_deadline()?;
        let prefix = identifier_index::prefix(*kind, id);
        add(&mut size, usage.range(&prefix, &prefix_successor(&prefix))?)?;
    }
    Ok(size)
}

fn number(value: u64) -> Result<Bson> {
    if let Ok(value) = i32::try_from(value) {
        Ok(Bson::Int32(value))
    } else {
        Ok(Bson::Int64(i64::try_from(value).map_err(|_| overflow())?))
    }
}

fn add(total: &mut u64, value: u64) -> Result<()> {
    *total = total.checked_add(value).ok_or_else(overflow)?;
    Ok(())
}

fn overflow() -> Error {
    Error::new(
        1,
        "InternalError",
        "collection statistics exceed the numeric range",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(scale: i32) -> Request {
        Request::parse(&doc! {"collStats": "rows", "$db": "stats", "scale": scale}).unwrap()
    }

    #[test]
    fn nonblocking_stage_reports_absent_namespace_under_catalog_contention() {
        let dir = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(dir.path()).unwrap(),
        ] {
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.create_collection("stats", "rows"))
                .unwrap();
            let _held = store.gate.lock().unwrap();
            let mut stage = request(1);
            stage.detail = Detail::Storage;
            stage.wait_for_lock = false;
            assert_eq!(
                store.collection_stats(&mut worker, &stage).unwrap(),
                doc! {"ns":"stats.rows","ok":1.0}
            );
            stage.collection = "missing".into();
            let error = store.collection_stats(&mut worker, &stage).unwrap_err();
            assert_eq!(error.code, 26);
            assert_eq!(error.message,b"Unable to retrieve storageStats in $collStats stage :: caused by :: Collection [stats.missing] not found.");
        }
    }

    #[test]
    fn statistics_follow_rows_indexes_flush_reopen_and_database_epochs() {
        let directory = tempfile::tempdir().unwrap();
        let mut bytes = 0;
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let missing = store.collection_stats(&mut worker, &request(1)).unwrap();
            assert_eq!(missing.get_i32("nindexes").unwrap(), 0);
            assert!(!missing.contains_key("capped"));
            store
                .transaction(&mut worker, |tx| {
                    for id in 0..32 {
                        let row = doc! {"_id": id, "n": id, "text": "λ".repeat(4096)};
                        bytes += crate::codec::encode(&row)?.len();
                        tx.insert("stats", "rows", &row)?;
                    }
                    Ok(())
                })
                .unwrap();
            store
                .create_indexes(
                    &mut worker,
                    "stats",
                    "rows",
                    &[doc! {"key": {"n": 1}, "name": "n_1"}],
                )
                .unwrap();
            assert!(store
                .transaction(&mut worker, |tx| {
                    tx.delete("stats", "rows", &Bson::Int32(0))?;
                    Err::<(), _>(Error::bad_value("rollback"))
                })
                .is_err());
            let before = store.database.applied().unwrap();
            let stats = store.collection_stats(&mut worker, &request(3)).unwrap();
            assert_eq!(stats.get_i32("count").unwrap(), 32);
            assert_eq!(stats.get_i32("size").unwrap(), (bytes / 3) as i32);
            assert_eq!(stats.get_i32("avgObjSize").unwrap(), (bytes / 32) as i32);
            assert_eq!(stats.get_i32("nindexes").unwrap(), 2);
            assert_eq!(
                stats
                    .get_document("indexSizes")
                    .unwrap()
                    .keys()
                    .map(|name| name.as_str().expect("protocol field"))
                    .collect::<Vec<_>>(),
                ["_id_", "n_1"]
            );
            assert_eq!(store.database.applied().unwrap(), before);
            let checkpoint = tempfile::tempdir().unwrap();
            store
                .database
                .checkpoint(&checkpoint.path().join("image"))
                .unwrap();
            let flushed = store.collection_stats(&mut worker, &request(1)).unwrap();
            assert!(flushed.get_i32("storageSize").unwrap() > 0);
            assert!(flushed.get_i32("totalIndexSize").unwrap() > 0);
            assert_eq!(
                flushed.get_i32("totalSize").unwrap(),
                flushed.get_i32("storageSize").unwrap()
                    + flushed.get_i32("totalIndexSize").unwrap()
            );
            let gate = store.gate.lock().unwrap();
            let no_wait =
                Request::parse(&doc! {"collStats": "rows", "$db": "stats", "waitForLock": false})
                    .unwrap();
            assert_eq!(
                store.collection_stats(&mut worker, &no_wait).unwrap(),
                doc! {"ns": "stats.rows", "ok": 1.0}
            );
            let deadline =
                Request::parse(&doc! {"collStats": "rows", "$db": "stats", "maxTimeMS": 5})
                    .unwrap();
            assert_eq!(
                store.collection_stats(&mut worker, &deadline).unwrap(),
                doc! {"ns": "stats.rows", "ok": 1.0}
            );
            drop(gate);
            assert_eq!(
                store
                    .collection_stats(&mut worker, &deadline)
                    .unwrap_err()
                    .code,
                50
            );
            assert_eq!(store.database.applied().unwrap(), before);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let stats = store.collection_stats(&mut worker, &request(1)).unwrap();
        assert_eq!(stats.get_i32("size").unwrap(), bytes as i32);
        assert_eq!(stats.get_i32("nindexes").unwrap(), 2);
        store
            .transaction(&mut worker, |tx| {
                tx.drop_database("stats")?;
                tx.create_collection("stats", "rows")
            })
            .unwrap();
        let stats = store.collection_stats(&mut worker, &request(1)).unwrap();
        assert_eq!(stats.get_i32("size").unwrap(), 0);
        assert_eq!(stats.get_i32("count").unwrap(), 0);
        assert_eq!(stats.get_i32("nindexes").unwrap(), 1);
        assert!(!stats.contains_key("avgObjSize"));
        assert_eq!(number(i32::MAX as u64).unwrap(), Bson::Int32(i32::MAX));
        assert_eq!(
            number(i32::MAX as u64 + 1).unwrap(),
            Bson::Int64(i64::from(i32::MAX) + 1)
        );
        assert!(number(u64::MAX).is_err());
    }
}
