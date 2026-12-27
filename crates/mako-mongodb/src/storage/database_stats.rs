//! Logical statistics stream stored BSON; physical sizes sample native SSTs.
use super::backend::DiskUsage;
use super::*;
use crate::database_stats::Request;

#[derive(Default)]
struct Statistics {
    collections: i64,
    views: i64,
    objects: i64,
    bytes: u64,
    storage_bytes: u64,
    indexes: i64,
    index_bytes: u64,
}

impl Store {
    pub(crate) fn database_stats(
        &self,
        worker: &mut Worker,
        request: &Request,
    ) -> Result<Document> {
        let mut statistics = Statistics::default();
        if let Some(local) = self.member_local().filter(|_| request.database == "local") {
            let mut private = local.attach_worker()?;
            local.read_transaction(&mut private, |tx| {
                let usage = local.database.disk_usage(local.table)?;
                tx.database_stats(request, &usage, &mut statistics)
            })?;
        }
        self.read_transaction(worker, |tx| {
            let usage = self.database.disk_usage(self.table)?;
            tx.database_stats(request, &usage, &mut statistics)?;
            let exists =
                statistics.collections != 0 || tx.open_databases.contains(&request.database);
            let filesystem = exists.then(|| self.database.filesystem_usage());
            request.check_deadline()?;
            Ok(statistics.reply(request, exists, filesystem))
        })
    }
}

impl DocumentTransaction<'_> {
    fn database_stats(
        &mut self,
        request: &Request,
        usage: &DiskUsage,
        result: &mut Statistics,
    ) -> Result<()> {
        // The command permits dollar signs in database names. Such prefixes
        // remain distinct even though ordinary creation currently rejects them.
        let mut start = vec![0];
        start.extend(request.database.as_bytes());
        start.push(0);
        let upper = prefix_successor(&start);
        let mut generation_key = vec![3];
        generation_key.extend(request.database.as_bytes());
        let epoch: [u8; 12] = match self.inner.get_read_only(self.table, &generation_key)? {
            None => [0; 12],
            Some(value) => value.try_into().map_err(|_| {
                Error::new(1, "InternalError", "invalid database generation record")
            })?,
        };
        loop {
            request.check_deadline()?;
            let mut next = None;
            self.inner
                .visit_read_only(self.table, &start, Some(&upper), false, |key, value| {
                    next = Some((key.to_vec(), value.to_vec()));
                    false
                })?;
            let Some((key, value)) = next else {
                break;
            };
            start = exclusive_after(&key);
            let collection = Collection::decode(&value)?;
            if collection.database_epoch != epoch {
                continue;
            }
            result.collections = result.collections.checked_add(1).ok_or_else(overflow)?;
            let name = std::str::from_utf8(&key[request.database.len() + 2..]).unwrap_or_default();
            let primary = !collection.clustered() && !collection.idless(name);
            result.indexes = result
                .indexes
                .checked_add(i64::from(primary) + collection.indexes.len() as i64)
                .ok_or_else(overflow)?;
            let prefix = identifier_index::prefix(1, &collection.id);
            let mut failure = None;
            self.inner.visit_read_only(
                self.table,
                &prefix,
                Some(&prefix_successor(&prefix)),
                false,
                |_, value| {
                    let progress = (|| -> Result<()> {
                        request.check_deadline()?;
                        result.objects = result.objects.checked_add(1).ok_or_else(overflow)?;
                        add(&mut result.bytes, value.len() as u64)
                    })();
                    if let Err(error) = progress {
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
            // Record identity and locator records belong to document storage.
            // Ordered tree nodes, entries and multikey history belong to indexes.
            for kind in [
                1,
                RECORD_GENERATION_KIND,
                RECORD_LOCATOR_ID_KIND,
                RECORD_LOCATOR_KIND,
            ] {
                request.check_deadline()?;
                add(
                    &mut result.storage_bytes,
                    range_size(usage, kind, &collection.id)?,
                )?;
            }
            if collection.sequenced() || collection.capped() {
                add(
                    &mut result.storage_bytes,
                    range_size(usage, CAPPED_USAGE_KIND, &collection.id)?,
                )?;
            }
            for id in std::iter::once(&collection.identifier)
                .filter(|_| primary)
                .chain(collection.indexes.iter().map(|index| &index.id))
            {
                for kind in [
                    identifier_index::NODE_KIND,
                    identifier_index::ENTRY_KIND,
                    identifier_index::MULTIKEY_KIND,
                ] {
                    request.check_deadline()?;
                    add(&mut result.index_bytes, range_size(usage, kind, id)?)?;
                }
            }
        }
        if catalog_prefix(&request.database).is_ok() {
            result.views = result
                .views
                .checked_add(self.view_definitions(&request.database)?.len() as i64)
                .ok_or_else(overflow)?;
        }
        // Validate the combined physical value before rendering a floating point
        // result, preserving overflow detection despite the wire representation.
        result
            .storage_bytes
            .checked_add(result.index_bytes)
            .ok_or_else(overflow)?;
        Ok(())
    }
}

impl Statistics {
    fn reply(
        self,
        request: &Request,
        exists: bool,
        filesystem: Option<sto_rocksdb::Result<sto_rocksdb::FileSystemUsage>>,
    ) -> Document {
        let scale = request.scale as f64;
        // Existing databases pass the scale through double inside MongoDB 8.0.
        // Its Int64 reply consequently rounds large integers and wraps at 2^63.
        let scale_factor = if !exists {
            request.scale
        } else if scale >= 9_223_372_036_854_775_808.0 {
            i64::MIN
        } else {
            scale as i64
        };
        let mut reply = doc! {
            "db": &request.database,
            "collections": self.collections,
            "views": self.views,
            "objects": self.objects,
            "avgObjSize": if self.objects == 0 { 0.0 } else { self.bytes as f64 / self.objects as f64 },
            "dataSize": self.bytes as f64 / scale,
            "storageSize": self.storage_bytes as f64 / scale,
        };
        // SST files are immutable. There is no reusable allocation reserved to
        // an individual collection or index; compaction returns obsolete files
        // to the shared filesystem. This is distinct from filesystem free space.
        if request.free_storage {
            reply.insert("freeStorageSize", 0.0);
        }
        reply.insert("indexes", self.indexes);
        reply.insert("indexSize", self.index_bytes as f64 / scale);
        if request.free_storage {
            reply.insert("indexFreeStorageSize", 0.0);
        }
        reply.insert(
            "totalSize",
            (self.storage_bytes + self.index_bytes) as f64 / scale,
        );
        if request.free_storage {
            reply.insert("totalFreeStorageSize", 0.0);
        }
        reply.insert("scaleFactor", scale_factor);
        let (used, total) = match filesystem {
            None => (0.0, 0.0),
            Some(Ok(usage)) => (usage.used as f64 / scale, usage.total as f64 / scale),
            Some(Err(_)) => (-1.0, -1.0),
        };
        reply.insert("fsUsedSize", used);
        reply.insert("fsTotalSize", total);
        reply.insert("ok", 1.0);
        reply
    }
}

fn range_size(usage: &DiskUsage, kind: u8, id: &[u8; 12]) -> Result<u64> {
    let prefix = identifier_index::prefix(kind, id);
    Ok(usage.range(&prefix, &prefix_successor(&prefix))?)
}

fn add(total: &mut u64, value: u64) -> Result<()> {
    *total = total.checked_add(value).ok_or_else(overflow)?;
    Ok(())
}

fn overflow() -> Error {
    Error::new(
        1,
        "InternalError",
        "database statistics exceed the numeric range",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(database: &str, scale: i64) -> Request {
        Request::parse(&doc! {"dbStats": 1, "$db": database, "scale": scale, "freeStorage": true})
            .unwrap()
    }

    #[test]
    fn stats_follow_committed_bytes_epochs_and_runtime_database_lifetime() {
        let directory = tempfile::tempdir().unwrap();
        let mut bytes = 0;
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let missing = store
                .database_stats(&mut worker, &request("stats", 1))
                .unwrap();
            assert_eq!(missing.get_i64("objects").unwrap(), 0);
            assert_eq!(missing.get_f64("fsTotalSize").unwrap(), 0.0);
            store
                .transaction(&mut worker, |tx| {
                    tx.create_collection("stats", "empty")?;
                    for id in 0..32 {
                        let row = doc! {"_id": id, "n": i64::from(id), "payload": "λ".repeat(4096)};
                        bytes += crate::codec::encode(&row)?.len();
                        tx.insert("stats", "rows", &row)?;
                    }
                    Ok(())
                })
                .unwrap();
            assert!(store
                .transaction(&mut worker, |tx| {
                    tx.delete("stats", "rows", &Bson::Int32(0))?;
                    tx.create_collection("aborted", "rows")?;
                    Err::<(), _>(Error::bad_value("rollback"))
                })
                .is_err());
            let before = store.database.applied().unwrap();
            let reply = store
                .database_stats(&mut worker, &request("stats", 3))
                .unwrap();
            assert_eq!(reply.get_i64("collections").unwrap(), 2);
            assert_eq!(reply.get_i64("objects").unwrap(), 32);
            assert_eq!(reply.get_i64("indexes").unwrap(), 2);
            assert_eq!(reply.get_f64("dataSize").unwrap(), bytes as f64 / 3.0);
            assert_eq!(reply.get_f64("avgObjSize").unwrap(), bytes as f64 / 32.0);
            assert!(reply.get_f64("fsTotalSize").unwrap() > 0.0);
            assert_eq!(
                store
                    .database_stats(&mut worker, &request("aborted", 1))
                    .unwrap()
                    .get_f64("fsTotalSize")
                    .unwrap(),
                0.0
            );
            assert_eq!(store.database.applied().unwrap(), before);
            let checkpoint = tempfile::tempdir().unwrap();
            store
                .database
                .checkpoint(&checkpoint.path().join("image"))
                .unwrap();
            assert!(
                store
                    .database_stats(&mut worker, &request("stats", 1))
                    .unwrap()
                    .get_f64("totalSize")
                    .unwrap()
                    > 0.0
            );
            let deadline =
                Request::parse(&doc! {"dbStats": 1, "$db": "stats", "maxTimeMS": 1}).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
            assert_eq!(
                store
                    .database_stats(&mut worker, &deadline)
                    .unwrap_err()
                    .code,
                50
            );
            assert_eq!(store.database.applied().unwrap(), before);
        }
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let reply = store
                .database_stats(&mut worker, &request("stats", 1))
                .unwrap();
            assert_eq!(reply.get_f64("dataSize").unwrap(), bytes as f64);
            assert_eq!(reply.get_i64("objects").unwrap(), 32);
            store
                .transaction(&mut worker, |tx| {
                    tx.drop_database("stats")?;
                    tx.create_collection("stats", "new")?;
                    tx.drop_collection("stats", "new")?;
                    Ok(())
                })
                .unwrap();
            let reply = store
                .database_stats(&mut worker, &request("stats", 1))
                .unwrap();
            assert_eq!(reply.get_i64("objects").unwrap(), 0);
            assert_eq!(reply.get_f64("dataSize").unwrap(), 0.0);
            assert!(reply.get_f64("fsTotalSize").unwrap() > 0.0);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reply = store
            .database_stats(&mut worker, &request("stats", 1))
            .unwrap();
        assert_eq!(reply.get_f64("fsTotalSize").unwrap(), 0.0);
        let failure = Statistics::default().reply(
            &request("stats", 1024),
            true,
            Some(Err(sto_rocksdb::Error::Fenced)),
        );
        assert_eq!(failure.get_f64("fsUsedSize").unwrap(), -1.0);
        assert_eq!(failure.get_f64("fsTotalSize").unwrap(), -1.0);
    }
}
