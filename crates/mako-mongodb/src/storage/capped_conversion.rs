//! Clone and conversion build the replacement in bounded transactions while
//! holding the catalog gate. Until publication the only durable owner is a
//! cleanup marker, so stopping midway retains the complete original catalog.
use super::*;
use crate::{administrative::Request, error::Error};
const CONVERT: &str = "convertToCapped";
const CLONE: &str = "cloneCollectionAsCapped";
pub(crate) const COMMANDS: &[(&str, &str)] = &[
    (
        CONVERT,
        "{ convertToCapped:<fromCollectionName>, size:<sizeInBytes> }",
    ),
    (
        CLONE,
        "{ cloneCollectionAsCapped:<fromName>, toCollection:<toName>, size:<sizeInBytes> }",
    ),
];

struct Conversion<'a> {
    db: &'a str,
    source: &'a str,
    destination: Option<&'a str>,
    size: i64,
    temporary: bool,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(73, "InvalidNamespace", message)
}

fn absent(message: impl Into<String>) -> Error {
    Error::new(26, "NamespaceNotFound", message)
}

fn name<'a>(command: &'a Document, key: &str, role: &str) -> Result<&'a str> {
    let s = command.get_str(key).map_err(|_| {
        Error::new(
            14,
            "TypeMismatch",
            format!("'{key}' must be of type String"),
        )
    })?;
    if s.is_empty() || s.starts_with('.') || s.contains(['$', '\0']) {
        return Err(invalid(format!("Invalid {role} collection name: {s}")));
    }
    Ok(s)
}

impl Store {
    pub(crate) fn capped_command(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
        entry: (&str, &str),
    ) -> Result<Document> {
        let (action, help) = entry;
        let req = Request::legacy(command, raw, action, sequences)?;
        if let Some(value) = req.fields.0[0].value.as_string_bytes() {
            crate::deployment_command::legacy_name(value)?;
        }
        if req.help_requested()? {
            return Ok(doc! {"help":format!("help for: {action} {help}"),"ok":1.0});
        }
        crate::operation::set_deadline(req.check_options(false, true)?);
        let command = &req.metadata.command;
        let db = command
            .get_str("$db")
            .map_err(|_| crate::ddl_request::missing("$db"))?;
        let (source, destination) = if action == CLONE {
            let source = name(command, CLONE, "source")?;
            let target = name(command, "toCollection", "target")?;
            (source, Some(target))
        } else {
            if command.get_str(CONVERT) == Ok("") {
                return Err(invalid(format!("Invalid namespace specified '{db}'")));
            }
            let (_, source) = req
                .collection()
                .map_err(|e| e.with_code(73, "InvalidNamespace"))?;
            (source, None)
        };
        let size = command
            .get("size")
            .map(crate::key::numeric_i64)
            .transpose()?
            .flatten()
            .unwrap_or(0);
        if size <= 0 {
            return Err(crate::index_modify::invalid(
                "Capped collection size must be greater than zero",
            ));
        }
        let temporary = command
            .get("temp")
            .map(crate::operation_command::truthy)
            .transpose()?
            .unwrap_or(false);
        let request = Conversion {
            db,
            source,
            destination,
            size,
            temporary,
        };
        self.copy_capped(worker, &request)?;
        Ok(doc! {"ok":1.0})
    }

    fn copy_capped(&self, worker: &mut Worker, request: &Conversion<'_>) -> Result<()> {
        self.database.check_worker(worker)?;
        let mut gate = self.lock_gate()?;
        let mut copy = self.transaction_under_gate(worker, &mut gate, |tx| request.start(tx))?;
        loop {
            let done = self.transaction_under_gate(worker, &mut gate, |tx| copy.batch(tx))?;
            if done {
                break;
            }
        }
        self.transaction_under_gate(worker, &mut gate, |tx| request.publish(tx, &copy))
    }
}

struct CopyState {
    source: [u8; 12],
    overflow: Option<Box<Collection>>,
    skip_bytes: u64,
    sequenced: bool,
    output: Collection,
    after: Option<Vec<u8>>,
    evicted: Option<[u8; 12]>,
}

impl Conversion<'_> {
    fn start(&self, tx: &mut DocumentTransaction<'_>) -> Result<CopyState> {
        let db = self.db;
        let src = self.source;
        tx.require_routed_database(db)?;
        tx.writable(db, src)?;
        if self.destination.is_none() && tx.routing_entry(db, src)?.is_some() {
            return Err(Error::new(
                28769,
                "NamespaceCannotBeSharded",
                "Can't convert a sharded collection to a capped collection",
            ));
        }
        if let Some(dest) = self.destination {
            tx.writable(db, dest)?;
        }
        if !matches!(db, "admin" | "local" | "config") && !tx.database_exists(db)? {
            return Err(absent(format!("database {db} not found")));
        }
        let source = tx
            .lookup_collection(db, src)?
            .ok_or_else(|| absent(format!("source collection {db}.{src} does not exist")))?;
        if let Some(dest) = self.destination {
            if tx.view_definition(db, dest)?.is_some() {
                return Err(Error::new(
                    48,
                    "NamespaceExists",
                    format!("A view already exists. NS: {db}.{dest}"),
                ));
            }
            if tx.lookup_collection(db, dest)?.is_some() {
                return Err(Error::new(48,"NamespaceExists",format!("cloneCollectionAsCapped failed - destination collection {db}.{dest} already exists. source collection: {db}.{src}")));
            }
        } else if source.indexes.iter().any(|idx| idx.build.is_some()) {
            return Err(Error::new(
                12587,
                "BackgroundOperationInProgressForNamespace",
                "an index build is currently running for the collection",
            ));
        }
        let dest = self.destination.unwrap_or(src);
        if dest.starts_with("system.") {
            return Err(invalid(format!("Invalid system namespace: {db}.{dest}")));
        }
        catalog_key(db, dest)?;
        if self.size > crate::capped::MAX_SIZE {
            return Err(Error::bad_value("size cannot exceed 1 PB"));
        }
        let mut replacement = Collection::new();
        replacement.sequence_keys = source.sequenced();
        let mut skip_bytes = 0;
        if source.clustered() {
            // MongoDB estimates a starting point for capped copies. This
            // matters for clustered stores because later writes leave the
            // copied prefix in place. The estimate uses the BSON data size.
            let (start, end) = scan_range(&source.id, None)?;
            let mut total = 0u64;
            let mut interrupted = Ok(());
            tx.inner
                .visit_read_only(tx.table, &start, Some(&end), false, |_, value| {
                    interrupted = crate::session_cache::check_interrupt();
                    total = total.saturating_add(value.len() as u64);
                    interrupted.is_ok()
                })?;
            interrupted?;
            skip_bytes = total.saturating_sub(2 * (self.size as u64).max(4096));
            replacement.order = if self.destination.is_none() {
                crate::catalog::CatalogOrder::RenamedWithoutIndexes
            } else {
                crate::catalog::CatalogOrder::Initial
            };
        }
        replacement.database_epoch = source.database_epoch;
        let mut options = doc! {"capped":true,"size":crate::capped::number(self.size)};
        for field in ["max", "autoIndexId"] {
            if let Some(v) = source.options.get(field) {
                options.insert(field, v.clone());
            }
        }
        if self.destination.is_some()
            && (self.temporary || source.options.get_bool("temp") == Ok(true))
        {
            options.insert("temp", true);
        }
        for field in [
            "validator",
            "validationLevel",
            "validationAction",
            "collation",
            "clusteredIndex",
            "expireAfterSeconds",
        ] {
            if let Some(v) = source.options.get(field) {
                options.insert(field, v.clone());
            }
        }
        replacement.options = options;
        tx.queue_cleanup(&replacement.id)?;
        Tree::new(&mut tx.inner, tx.table, replacement.identifier, false).initialize(true)?;
        Ok(CopyState {
            source: source.id,
            skip_bytes,
            sequenced: source.sequenced(),
            overflow: tx.overflow_order(&source, None)?.then(|| Box::new(source)),
            output: replacement,
            after: None,
            evicted: None,
        })
    }

    fn publish(&self, tx: &mut DocumentTransaction<'_>, copy: &CopyState) -> Result<()> {
        let dest = self.destination.unwrap_or(self.source);
        if tx.routing_entry(self.db, dest)?.is_some() {
            return Err(Error::new(
                28769,
                "NamespaceCannotBeSharded",
                "Can't convert a sharded collection to a capped collection",
            ));
        }
        let current = tx.lookup_collection(self.db, self.source)?;
        if current.as_ref().map(|c| c.id) != Some(copy.source) {
            return Err(absent(format!(
                "source collection {}.{} does not exist",
                self.db, self.source
            )));
        }
        let key = catalog_key(self.db, dest)?;
        // This slot can still hold records belonging to a dropped database.
        if let Some(old) = tx.inner.get(tx.table, &key)? {
            let metadata = Collection::decode(&old)?;
            if metadata.database_epoch == copy.output.database_epoch {
                if self.destination.is_some() {
                    return Err(Error::new(48, "NamespaceExists", "target namespace exists"));
                }
                tx.forget_indexes(self.db, &metadata);
            }
            tx.queue_collection_cleanup(&metadata)?;
        }
        tx.inner
            .delete(tx.table, &identifier_index::prefix(2, &copy.output.id))?;
        tx.inner.put(tx.table, &key, &copy.output.encode()?)?;
        tx.register_indexes(self.db, &copy.output);
        tx.mark_database_open(self.db);
        tx.cache_invalidations
            .push(crate::plan_cache::Invalidation::Collection(
                self.db.into(),
                dest.into(),
            ));
        Ok(())
    }
}

impl CopyState {
    fn batch(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<bool> {
        let (mut start, end) = scan_range(&self.source, self.after.as_deref())?;
        let mut bytes = 0;
        for _ in 0..32 {
            crate::session_cache::check_interrupt()?;
            let (key, value) = if let Some(source) = &self.overflow {
                // Keep the same ordered suffix as the inline copy, even
                // if its first retained document uses an overflow bucket.
                let after = self.after.as_deref().map(|k| &k[13..]);
                let Some((ordered, key)) = Tree::primary(&mut tx.inner, tx.table, source, false)?
                    .first_reference(
                    &crate::index_bounds::Bounds::all(),
                    after,
                    false,
                )?
                else {
                    return Ok(true);
                };
                self.after = Some(document_key(&self.source, &ordered));
                let value = tx.inner.get(tx.table, &key)?.ok_or_else(|| {
                    Error::new(
                        1,
                        "InternalError",
                        "missing clustered record during capped copy",
                    )
                })?;
                (key, value)
            } else {
                let Some((key, value)) = tx.inner.scan(tx.table, &start, Some(&end), 1)?.pop()
                else {
                    return Ok(true);
                };
                start = exclusive_after(&key);
                self.after = Some(key.clone());
                (key, value)
            };
            if self.skip_bytes > 0 {
                self.skip_bytes = self.skip_bytes.saturating_sub(4 * value.len() as u64);
                continue;
            }
            let generation = tx.inner.get(tx.table, &record_generation_key(&key)?)?;
            let sequence: [u8; 12] = if let Some(id) = generation {
                id.try_into()
                    .map_err(|_| Error::new(1, "InternalError", "invalid record generation"))?
            } else {
                // Legacy rows have only scan order. Reserve fresh sequence
                // numbers so mixed stores and subsequent inserts cannot
                // collide with their generated record addresses.
                tx.allocate_record_id()?
            };
            // Legacy uncapped data uses _id keys. An older row cannot
            // re-enter the retained suffix after a newer row was evicted,
            // even if a later, smaller record would fit in the unused space.
            if !self.sequenced && self.evicted.is_some_and(|last| sequence <= last) {
                continue;
            }
            let row = decode_document(&value)?;
            let address = if self.output.clustered() {
                document_key(&self.output.id, &key[13..])
            } else if self.sequenced {
                tx.next_address(&self.output.id, sequence)?
            } else {
                document_key(&self.output.id, &sequence)
            };
            tx.inner.insert(tx.table, &address, &value)?;
            tx.inner
                .put(tx.table, &record_generation_key(&address)?, &sequence)?;
            Tree::primary(&mut tx.inner, tx.table, &self.output, false)?.insert(&row, &address)?;
            if let Some(last) = tx.write_capped(&self.output, &row, None)? {
                self.evicted = Some(last);
            }
            bytes += value.len();
            if bytes >= 1024 * 1024 {
                break;
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: i32) -> Document {
        doc! {"_id":(index*57)%103,"i":index,"payload":"x".repeat((index*71%115) as usize)}
    }

    fn request(destination: Option<&str>) -> Conversion<'_> {
        Conversion {
            db: "copy",
            source: "events",
            destination,
            size: 931,
            temporary: false,
        }
    }

    fn seed(store: &Store, worker: &mut Worker) {
        for i in 0..103 {
            store
                .transaction(worker, |tx| {
                    tx.insert("copy", "events", &row(i))?;
                    Ok(())
                })
                .unwrap();
        }
        let spec =
            crate::index_spec::normalize(&doc! {"name":"i_1","key":{"i":1},"unique":true}).unwrap();
        store
            .create_indexes(worker, "copy", "events", &[spec])
            .unwrap();
    }

    fn verify(store: &Store, worker: &mut Worker, target: &str) {
        store
            .transaction(worker, |tx| {
                let metadata = tx.metadata("copy", target, false)?.unwrap();
                assert!(metadata.capped());
                assert!(metadata.indexes.is_empty());
                let mut expected = Vec::new();
                let mut bytes = 0;
                for i in (0..103).rev() {
                    let doc = row(i);
                    let size = crate::codec::encode(&doc)?.len() as u64;
                    if bytes + size > 931 {
                        break;
                    }
                    bytes += size;
                    expected.push(doc);
                }
                expected.reverse();
                let rows = tx.scan("copy", target, None, 128)?;
                assert_eq!(rows.len(), expected.len());
                assert_eq!(tx.capped_usage(&metadata.id)?.bytes, bytes);
                for ((_, actual), want) in rows.iter().zip(expected) {
                    assert_eq!(actual, &want);
                    assert_eq!(
                        tx.get("copy", target, want.get("_id").unwrap())?,
                        Some(want)
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn conversion_and_clone_keep_newest_suffix_across_batches() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        seed(&store, &mut worker);
        store
            .copy_capped(&mut worker, &request(Some("clone")))
            .unwrap();
        verify(&store, &mut worker, "clone");
        store.copy_capped(&mut worker, &request(None)).unwrap();
        verify(&store, &mut worker, "events");
        verify(&store, &mut worker, "clone");
    }

    #[test]
    fn interrupted_copy_and_failed_catalog_swap_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let staged = {
            let store = Store::open(dir.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            seed(&store, &mut worker);
            let req = request(None);
            let mut gate = store.lock_gate().unwrap();
            let mut copy = store
                .transaction_under_gate(&mut worker, &mut gate, |tx| req.start(tx))
                .unwrap();
            assert!(!store
                .transaction_under_gate(&mut worker, &mut gate, |tx| copy.batch(tx))
                .unwrap());
            let abort: Result<()> = store.transaction_under_gate(&mut worker, &mut gate, |tx| {
                req.publish(tx, &copy)?;
                Err(Error::bad_value("abort publication"))
            });
            assert_eq!(abort.unwrap_err().code, 2);
            copy.output.id
        };
        let store = Store::open(dir.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                let current = tx.metadata("copy", "events", false)?.unwrap();
                assert!(!current.capped());
                assert_eq!(current.indexes.len(), 1);
                assert_eq!(tx.scan("copy", "events", None, 128)?.len(), 103);
                for kind in [
                    1,
                    2,
                    identifier_index::NODE_KIND,
                    identifier_index::ENTRY_KIND,
                    CAPPED_USAGE_KIND,
                    RECORD_GENERATION_KIND,
                ] {
                    let prefix = identifier_index::prefix(kind, &staged);
                    assert!(tx
                        .inner
                        .scan(tx.table, &prefix, Some(&prefix_successor(&prefix)), 1)?
                        .is_empty());
                }
                Ok(())
            })
            .unwrap();
        store.copy_capped(&mut worker, &request(None)).unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        verify(&store, &mut worker, "events");
    }
}
