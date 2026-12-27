//! Rebuild into fresh index namespaces under the store gate. Each bounded
//! transaction can commit independently. Until the catalog swap, durable
//! cleanup markers own every replacement tree. After the swap, they own
//! only the retired trees. A crash needs no special resume protocol.
use super::*;

pub(crate) const HELP: &str = "re-index a collection (can only be run on a standalone mongod)";

impl Store {
    pub(crate) fn reindex(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let request = crate::administrative::Request::legacy(command, raw, "reIndex", sequences)?;
        let command = &request.metadata.command;
        let help = request.help_requested()?;
        crate::plan_cache_clear::validate_namespace_prefix(command)?;
        if help {
            return Ok(doc! {"help":format!("help for: reIndex {HELP}"), "ok":1.0});
        }
        let target = crate::plan_cache_clear::Request::parse(command, raw)?;
        crate::operation::set_deadline(target.deadline);
        self.rebuild_indexes(worker, target.database, target.collection)
    }

    pub(super) fn rebuild_indexes(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
    ) -> Result<Document> {
        self.database.check_worker(worker)?;
        let mut gate = self.lock_gate()?;
        if collection == crate::profiler::COLLECTION {
            return self.transaction_under_gate(worker, &mut gate, |tx| {
                tx.lookup_collection(database, collection)?.ok_or_else(|| {
                    Error::new(26, "NamespaceNotFound", "collection does not exist")
                })?;
                Ok(doc! {"nIndexesWas":0,"nIndexes":0,"indexes":[],"ok":1.0})
            });
        }
        let replacement = self.transaction_under_gate(worker, &mut gate, |tx| {
            tx.start_rebuild(database, collection)
        })?;
        let mut after = None;
        loop {
            let next = self.transaction_under_gate(worker, &mut gate, |tx| {
                tx.rebuild_batch(database, collection, &replacement, after.as_deref())
            })?;
            let Some(record) = next else { break };
            after = Some(record);
        }
        self.transaction_under_gate(worker, &mut gate, |tx| {
            tx.publish_rebuild(database, collection, &replacement)
        })
    }
}

impl DocumentTransaction<'_> {
    fn start_rebuild(&mut self, database: &str, collection: &str) -> Result<Collection> {
        self.writable(database, collection)?;
        let mut replacement = self
            .lookup_collection(database, collection)
            .map_err(|error| {
                if error.code == 166 {
                    Error::new(166, "CommandNotSupportedOnView", "can't re-index a view")
                } else {
                    error
                }
            })?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "collection does not exist"))?;
        if replacement.indexes.iter().any(|idx| idx.build.is_some()) {
            return Err(Error::new(
                12587,
                "BackgroundOperationInProgressForNamespace",
                "an index build is currently running for the collection",
            ));
        }
        if !replacement.clustered() {
            replacement.identifier = ObjectId::new().bytes();
            replacement.identifier_version = 2;
            self.queue_cleanup(&replacement.identifier)?;
            Tree::new(&mut self.inner, self.table, replacement.identifier, false)
                .initialize(true)?;
        }
        if !replacement.clustered() || !replacement.indexes.is_empty() {
            replacement.order = crate::catalog::CatalogOrder::Updated;
        }
        for index in &mut replacement.indexes {
            index.id = ObjectId::new().bytes();
            // Rebuilding reparses the stored descriptor. Flags appended by
            // collMod return to their creation positions in the new catalog.
            index.information = Some(crate::index_spec::information(&index.information()));
            self.queue_cleanup(&index.id)?;
            Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                .initialize(true)?;
        }
        Ok(replacement)
    }

    fn rebuild_batch(
        &mut self,
        database: &str,
        collection: &str,
        replacement: &Collection,
        after: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>> {
        let (mut start, upper) = scan_range(&replacement.id, after)?;
        let mut last = None;
        // Match the existing secondary build's scan limit. Keep individual
        // documents out of the catalog and discard read sets between batches.
        for _ in 0..4 {
            crate::session_cache::check_interrupt()?;
            let Some((key, bytes)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop()
            else {
                return Ok(None);
            };
            let document = decode_document(bytes)?;
            if !replacement.clustered() {
                Tree::primary(&mut self.inner, self.table, replacement, false)?
                    .insert(&document, &key)?;
            }
            if !replacement.indexes.is_empty() {
                let mut locator = self.record_locator(&key, true)?.expect("created locator");
                record_address::order_locator(replacement, &key, &document, &mut locator)?;
                for index in &replacement.indexes {
                    // prepareUnique rejects new duplicates but permits
                    // duplicates already present when it was enabled.
                    let unique = index.spec.get_bool("unique").unwrap_or(false);
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                        .insert_secondary(&document, &locator, unique)
                        .map_err(|error| {
                            error.with_duplicate_context(database, collection, &index.spec)
                        })?;
                }
            }
            start = exclusive_after(&key);
            last = Some(key);
        }
        Ok(last)
    }

    fn publish_rebuild(
        &mut self,
        database: &str,
        collection: &str,
        replacement: &Collection,
    ) -> Result<Document> {
        let previous = self
            .lookup_collection(database, collection)?
            .filter(|old| old.id == replacement.id && old.generation == replacement.generation)
            .ok_or_else(|| {
                Error::new(
                    276,
                    "IndexBuildAborted",
                    "the collection changed during reIndex",
                )
            })?;
        let mut specs = Vec::new();
        if !replacement.clustered() {
            specs.push(replacement.identifier_spec());
        }
        for index in &replacement.indexes {
            specs.push(index.information());
        }
        let count = specs.len() as i32;
        let response = doc! {"nIndexesWas":count,"nIndexes":count,"indexes":specs,"ok":1.0};
        if crate::codec::encode(&response)?.len() > MAX_BSON_BYTES {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "index specifications exceed the BSON size limit",
            ));
        }
        for id in std::iter::once(replacement.identifier)
            .filter(|_| !replacement.clustered())
            .chain(replacement.indexes.iter().map(|index| index.id))
        {
            self.inner
                .delete(self.table, &identifier_index::prefix(2, &id))?;
        }
        if !replacement.clustered() {
            self.retire_identifier_tree(&previous.identifier)?;
        }
        for index in &previous.indexes {
            self.queue_cleanup(&index.id)?;
        }
        self.inner.put(
            self.table,
            &catalog_key(database, collection)?,
            &replacement.encode()?,
        )?;
        self.forget_indexes(database, &previous);
        self.register_indexes(database, replacement);
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Collection(
                database.into(),
                collection.into(),
            ));
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(store: &Store, worker: &mut Worker) {
        let specs = [
            doc! {"key":{"a":1},"name":"a","unique":true},
            doc! {"key":{"tags":1},"name":"tags"},
        ]
        .map(|spec| crate::index_spec::normalize(&spec).unwrap());
        store
            .create_indexes(worker, "rebuild", "rows", &specs)
            .unwrap();
        store
            .transaction(worker, |tx| {
                for id in 0..17 {
                    tx.insert(
                        "rebuild",
                        "rows",
                        &doc! {"_id":id,"a":17-id,"tags":[id,id+1]},
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn metadata(store: &Store, worker: &mut Worker) -> Collection {
        store
            .read_transaction(worker, |tx| tx.lookup_collection("rebuild", "rows"))
            .unwrap()
            .unwrap()
    }

    fn healthy(store: &Store, worker: &mut Worker) {
        let reply = store
            .validate(
                worker,
                &doc! {"validate":"rows","$db":"rebuild","full":true},
                None,
            )
            .unwrap();
        assert_eq!(reply.get_bool("valid"), Ok(true), "{reply:?}");
        store
            .read_transaction(worker, |tx| {
                assert_eq!(tx.identifier_record_count("rebuild", "rows")?, 17);
                for id in 0..17 {
                    let doc = tx.get("rebuild", "rows", &Bson::Int32(id))?.unwrap();
                    assert_eq!(doc.get_i32("a"), Ok(17 - id));
                }
                Ok(())
            })
            .unwrap();
    }

    fn reclaim(store: &Store, worker: &mut Worker) {
        for _ in 0..512 {
            if !store.reclaim_batch(worker).unwrap() {
                return;
            }
        }
        panic!("index cleanup did not terminate")
    }

    fn empty_trees(store: &Store, worker: &mut Worker, metadata: &Collection) {
        store
            .transaction(worker, |tx| {
                for id in std::iter::once(metadata.identifier)
                    .chain(metadata.indexes.iter().map(|index| index.id))
                {
                    for kind in [
                        identifier_index::NODE_KIND,
                        identifier_index::ENTRY_KIND,
                        identifier_index::MULTIKEY_KIND,
                    ] {
                        let prefix = identifier_index::prefix(kind, &id);
                        let end = prefix_successor(&prefix);
                        assert!(
                            tx.inner.scan(tx.table, &prefix, Some(&end), 1)?.is_empty(),
                            "{id:?} kind {kind}"
                        );
                    }
                }
                Ok(())
            })
            .unwrap()
    }

    #[test]
    fn interrupted_batches_and_publication_leave_original_catalog_live() {
        let directory = tempfile::tempdir().unwrap();
        for publish in [false, true] {
            let abandoned = {
                let store = Store::open(directory.path()).unwrap();
                if !publish {
                    let engine = crate::document::Engine::new(Arc::clone(&store));
                    let mut context = crate::document::Context::new(engine).unwrap();
                    let reply = context.execute(
                        &doc! {
                            "create":"rows", "idIndex":{"key":{"_id":1}, "name":"id", "v":1},
                            "$db":"rebuild"
                        },
                        1,
                    );
                    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
                }
                let mut worker = store.attach_worker().unwrap();
                if !publish {
                    seed(&store, &mut worker);
                }
                let old = metadata(&store, &mut worker);
                assert_eq!(old.identifier_version, 1);
                let partial = store
                    .transaction(&mut worker, |tx| tx.start_rebuild("rebuild", "rows"))
                    .unwrap();
                assert_eq!(partial.identifier_version, 2);
                let mut after = None;
                loop {
                    after = store
                        .transaction(&mut worker, |tx| {
                            tx.rebuild_batch("rebuild", "rows", &partial, after.as_deref())
                        })
                        .unwrap();
                    if !publish || after.is_none() {
                        break;
                    }
                }
                if publish {
                    let result: Result<()> = store.transaction(&mut worker, |tx| {
                        tx.publish_rebuild("rebuild", "rows", &partial)?;
                        Err(Error::new(11601, "Interrupted", "interrupt before commit"))
                    });
                    assert_eq!(result.unwrap_err().code, 11601);
                }
                assert_eq!(
                    metadata(&store, &mut worker).encode().unwrap(),
                    old.encode().unwrap()
                );
                partial
            };
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            reclaim(&store, &mut worker);
            empty_trees(&store, &mut worker, &abandoned);
            assert_eq!(metadata(&store, &mut worker).identifier_version, 1);
            healthy(&store, &mut worker);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .rebuild_indexes(&mut worker, "rebuild", "rows")
            .unwrap();
        assert_eq!(metadata(&store, &mut worker).identifier_version, 2);
        healthy(&store, &mut worker);
    }

    #[test]
    fn rebuild_replaces_damaged_trees_and_survives_restart_during_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let (original, successor) = {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            seed(&store, &mut worker);
            let original = metadata(&store, &mut worker);
            store
                .transaction(&mut worker, |tx| {
                    Tree::new(&mut tx.inner, tx.table, original.identifier, false)
                        .remove(&doc! {"_id":3})?;
                    let key = identifier_index::prefix(
                        identifier_index::NODE_KIND,
                        &original.indexes[0].id,
                    );
                    tx.inner.put(tx.table, &key, b"invalid root")?;
                    Ok(())
                })
                .unwrap();
            let reply = store
                .rebuild_indexes(&mut worker, "rebuild", "rows")
                .unwrap();
            assert_eq!(reply.get_i32("nIndexes"), Ok(3));
            let successor = metadata(&store, &mut worker);
            assert_eq!(original.uuid, successor.uuid);
            assert_eq!(original.generation, successor.generation);
            assert_eq!(original.id, successor.id);
            assert_ne!(original.identifier, successor.identifier);
            assert_ne!(original.indexes[0].id, successor.indexes[0].id);
            healthy(&store, &mut worker);
            assert!(store.reclaim_batch(&mut worker).unwrap());
            (original, successor)
        };
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        reclaim(&store, &mut worker);
        empty_trees(&store, &mut worker, &original);
        healthy(&store, &mut worker);
        store
            .rebuild_indexes(&mut worker, "rebuild", "rows")
            .unwrap();
        reclaim(&store, &mut worker);
        empty_trees(&store, &mut worker, &successor);
        healthy(&store, &mut worker);
        let final_catalog = metadata(&store, &mut worker);
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.drop_collection("rebuild", "rows")?);
                Ok(())
            })
            .unwrap();
        reclaim(&store, &mut worker);
        empty_trees(&store, &mut worker, &final_catalog);
        store
            .transaction(&mut worker, |tx| {
                let (start, end) = scan_range(&original.id, None)?;
                assert!(tx.inner.scan(tx.table, &start, Some(&end), 1)?.is_empty());
                Ok(())
            })
            .unwrap();
    }
}
