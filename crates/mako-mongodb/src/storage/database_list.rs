//! Stream active database namespaces without retaining a transaction read set.
use super::backend::DiskUsage;
use super::*;
use crate::database_listing::Request;

impl Store {
    pub(crate) fn list_databases(
        &self,
        worker: &mut Worker,
        request: &Request,
    ) -> Result<Document> {
        let local = if let Some(store) = self
            .member_local()
            .filter(|_| crate::authorization::access::may_see_database("local"))
        {
            let mut private = store.attach_worker()?;
            store.read_transaction(&mut private, |tx| {
                let usage = (!request.name_only)
                    .then(|| store.database.disk_usage(store.table))
                    .transpose()?;
                tx.database_size(request, "local", usage.as_ref())
            })?
        } else {
            None
        };
        self.read_transaction(worker, |tx| {
            let usage = if request.name_only {
                None
            } else {
                Some(self.database.disk_usage(self.table)?)
            };
            tx.list_databases(request, usage.as_ref(), local)
        })
    }
}

impl DocumentTransaction<'_> {
    // Catalog records survive a database drop until background cleanup.
    // Consumers must check the active epoch before using any collections.
    pub(super) fn next_catalog_database(&mut self, start: &[u8]) -> Result<Option<String>> {
        let mut first_key = None;
        self.inner
            .visit_read_only(self.table, start, Some(&[1]), false, |key, _| {
                first_key = Some(key.to_vec());
                false
            })?;
        let Some(key) = first_key else {
            return Ok(None);
        };
        Ok(Some(Self::catalog_database_name(&key)?.to_owned()))
    }

    pub(super) fn catalog_database_name(key: &[u8]) -> Result<&str> {
        let end = key[1..]
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| Error::new(1, "InternalError", "invalid catalog namespace"))?
            + 1;
        std::str::from_utf8(&key[1..end])
            .map_err(|_| Error::new(1, "InternalError", "invalid catalog namespace"))
    }

    fn database_size(
        &mut self,
        request: &Request,
        name: &str,
        usage: Option<&DiskUsage>,
    ) -> Result<Option<u64>> {
        let prefix = catalog_prefix(name)?;
        let upper = prefix_successor(&prefix);
        let generation_key = database_key(name)?;
        let epoch: [u8; 12] = match self.inner.get_read_only(self.table, &generation_key)? {
            None => [0; 12],
            Some(value) => value.try_into().map_err(|_| {
                Error::new(1, "InternalError", "invalid database generation record")
            })?,
        };
        let mut exists = false;
        let mut size = 0_u64;
        let mut failure = None;
        self.inner
            .visit_read_only(self.table, &prefix, Some(&upper), false, |key, value| {
                let result = (|| -> Result<bool> {
                    request.check_deadline()?;
                    let collection = Collection::decode(value)?;
                    if collection.database_epoch != epoch {
                        return Ok(true);
                    }
                    exists = true;
                    let Some(usage) = usage else {
                        return Ok(false);
                    };
                    add_size(&mut size, usage.range(key, &exclusive_after(key))?)?;
                    // Each collection and index owns disjoint record prefixes.
                    // Tombstones from a dropped namespace are excluded.
                    for id in std::iter::once(&collection.id)
                        .chain(collection.indexes.iter().map(|index| &index.id))
                    {
                        for kind in [1, 5, 6, 7, 8, 9, 10] {
                            request.check_deadline()?;
                            let prefix = identifier_index::prefix(kind, id);
                            add_size(&mut size, usage.range(&prefix, &prefix_successor(&prefix))?)?;
                        }
                    }
                    Ok(true)
                })();
                match result {
                    Ok(keep_going) => keep_going,
                    Err(error) => {
                        failure = Some(error);
                        false
                    }
                }
            })?;
        if let Some(error) = failure {
            return Err(error);
        }
        if !exists {
            return Ok(None);
        }
        if let Some(usage) = usage {
            add_size(
                &mut size,
                usage.range(&generation_key, &exclusive_after(&generation_key))?,
            )?;
        }
        Ok(Some(size))
    }

    fn list_databases(
        &mut self,
        request: &Request,
        usage: Option<&DiskUsage>,
        mut local: Option<u64>,
    ) -> Result<Document> {
        let mut databases = Vec::new();
        let mut total_size = 0_i64;
        // Includes the fixed envelope and leaves room for the command status.
        let mut response_bytes = 128;
        let mut start = vec![0];
        loop {
            request.check_deadline()?;
            let next = self.next_catalog_database(&start)?;
            // A node can have private rows before replSetInitiate has
            // created any shared local catalog records.
            let database = if local.is_some() && next.as_deref().is_none_or(|s| s > "local") {
                "local".to_owned()
            } else if let Some(database) = next {
                database
            } else {
                break;
            };
            let name = database.as_str();
            let upper = prefix_successor(&catalog_prefix(name)?);
            if (crate::router::active() && name == "local")
                || !crate::authorization::access::may_see_database(name)
            {
                start = upper;
                continue;
            }
            let mut measured = self.database_size(request, name, usage)?;
            if name == "local" {
                if let Some(extra) = local.take() {
                    add_size(measured.get_or_insert(0), extra)?;
                }
            }
            if let Some(size) = measured {
                let mut row = doc! {"name": name};
                if usage.is_some() {
                    row.insert(
                        "sizeOnDisk",
                        i64::try_from(size).map_err(|_| size_overflow())?,
                    );
                    row.insert("empty", false);
                    if crate::router::active() {
                        row.insert("shards", doc! {"config":size as i64});
                    }
                }
                request.check_deadline()?;
                if request.filter.matches(&row)? {
                    total_size = total_size
                        .checked_add(i64::try_from(size).map_err(|_| size_overflow())?)
                        .ok_or_else(size_overflow)?;
                    response_bytes +=
                        crate::codec::encode(&row)?.len() + databases.len().to_string().len() + 2;
                    if response_bytes > MAX_BSON_BYTES + 16 * 1024 {
                        return Err(Error::new(
                            10334,
                            "BSONObjectTooLarge",
                            "listDatabases response exceeds the maximum BSON size",
                        ));
                    }
                    databases.push(Bson::Document(row));
                }
            }
            start = upper;
        }
        let mut reply = doc! {"databases": databases};
        if !request.name_only {
            reply.insert("totalSize", total_size);
            reply.insert("totalSizeMb", total_size / (1024 * 1024));
        }
        reply.insert("ok", 1.0);
        Ok(reply)
    }
}

fn add_size(total: &mut u64, size: u64) -> Result<()> {
    *total = total.checked_add(size).ok_or_else(size_overflow)?;
    Ok(())
}

fn size_overflow() -> Error {
    Error::new(
        1,
        "InternalError",
        "database disk size exceeds the BSON integer range",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(store: &Store, name_only: bool) -> Request {
        Request::parse(
            &doc! {"listDatabases": 1, "$db": "admin", "nameOnly": name_only},
            &store.expression_context().for_query(),
        )
        .unwrap()
    }

    fn names(reply: &Document) -> Vec<&str> {
        reply
            .get_array("databases")
            .unwrap()
            .iter()
            .map(|row| row.as_document().unwrap().get_str("name").unwrap())
            .collect()
    }

    #[test]
    fn listing_retains_catalog_generation_semantics_and_reads_physical_sizes_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_collection("empty", "rows")?;
                    for number in 0..256 {
                        tx.insert(
                            "dense",
                            "rows",
                            &doc! {"_id": number, "payload": "x".repeat(8192)},
                        )?;
                    }
                    tx.create_collection("gone", "rows")?;
                    tx.drop_database("gone")?;
                    tx.create_collection("last", "rows")?;
                    tx.drop_collection("last", "rows")?;
                    Ok(())
                })
                .unwrap();
            assert!(store
                .transaction(&mut worker, |tx| {
                    tx.create_collection("aborted", "rows")?;
                    Err::<(), _>(Error::bad_value("rollback"))
                })
                .is_err());
            let before = store.database.applied().unwrap();
            let reply = store
                .list_databases(&mut worker, &request(&store, true))
                .unwrap();
            assert_eq!(names(&reply), ["dense", "empty"]);
            assert!(!reply.contains_key("totalSize"));
            assert_eq!(store.database.applied().unwrap(), before);
            // A native checkpoint flushes the source SSTs without manufacturing
            // per-database storage sizes or changing the MongoDB catalog.
            let checkpoint = tempfile::tempdir().unwrap();
            store
                .database
                .checkpoint(&checkpoint.path().join("image"))
                .unwrap();
            let reply = store
                .list_databases(&mut worker, &request(&store, false))
                .unwrap();
            assert_eq!(names(&reply), ["dense", "empty"]);
            assert!(reply.get_i64("totalSize").unwrap() > 0);
            assert_eq!(store.database.applied().unwrap(), before);
            let deadline = Request::parse(
                &doc! {"listDatabases": 1, "$db": "admin", "maxTimeMS": 1},
                &store.expression_context().for_query(),
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
            assert_eq!(
                store
                    .list_databases(&mut worker, &deadline)
                    .unwrap_err()
                    .code,
                50
            );
            assert_eq!(store.database.applied().unwrap(), before);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reply = store
            .list_databases(&mut worker, &request(&store, false))
            .unwrap();
        assert_eq!(names(&reply), ["dense", "empty"]);
        assert!(reply.get_i64("totalSize").unwrap() > 0);
        store
            .transaction(&mut worker, |tx| {
                tx.drop_database("dense")?;
                tx.create_collection("dense", "new")?;
                tx.rename_collection(("empty", "rows"), ("moved", "rows"), false)?;
                Ok(())
            })
            .unwrap();
        let reply = store
            .list_databases(&mut worker, &request(&store, true))
            .unwrap();
        assert_eq!(names(&reply), ["dense", "moved"]);
    }
}
