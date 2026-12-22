//! Index removal validates ready members atomically. Aborting a matching build
//! remains committed even when a subsequent ready-index removal fails.
use super::*;
use crate::index_command::Selection;

fn names(metadata: &Collection, selection: &Selection) -> Result<Vec<String>> {
    Ok(match selection {
        Selection::Name(name) => vec![name.clone()],
        Selection::Names(names) => names.clone(),
        Selection::Key(key) => {
            let mut matches = Vec::new();
            for spec in std::iter::once(metadata.identifier_spec())
                .chain(metadata.indexes.iter().map(|index| index.information()))
            {
                if crate::compare::compare(
                    spec.get("key").expect("normalized index"),
                    &Bson::Document(key.clone()),
                )? == std::cmp::Ordering::Equal
                {
                    matches.push(spec);
                }
            }
            match matches.len() {
                0 => {
                    let mut message = b"can't find index with key: ".to_vec();
                    crate::bson_diagnostic::document(&mut message, key)?;
                    return Err(Error::from_bytes(27, "IndexNotFound", message));
                }
                1 => vec![matches[0]
                    .get_str("name")
                    .expect("normalized index")
                    .to_owned()],
                _ => {
                    let mut message =
                        format!("{} indexes found for key: ", matches.len()).into_bytes();
                    crate::bson_diagnostic::document(&mut message, key)?;
                    message.extend_from_slice(b", identify by name instead. Conflicting indexes: ");
                    crate::bson_diagnostic::document(&mut message, &matches[0])?;
                    message.extend_from_slice(b", ");
                    crate::bson_diagnostic::document(&mut message, &matches[1])?;
                    return Err(Error::from_bytes(181, "AmbiguousIndexKeyPattern", message));
                }
            }
        }
    })
}

fn ready_indexes(
    metadata: &Collection,
    names: &[String],
    aborted: bool,
    wildcard: bool,
) -> Result<Vec<[u8; 12]>> {
    if aborted && !wildcard && metadata.indexes.iter().any(|index| index.build.is_some()) {
        return Err(Error::new(
            12587,
            "BackgroundOperationInProgressForNamespace",
            "another index build is still running",
        ));
    }
    // Only a scalar wildcard selects every ready index. An array
    // must resolve all its names before any ready definition is lost.
    if wildcard {
        return Ok(metadata.indexes.iter().map(|index| index.id).collect());
    }
    let mut removed = Vec::new();
    for name in names {
        if metadata.clustered() && metadata.identifier_spec().get_str("name") == Ok(name.as_str()) {
            return Err(Error::new(
                5979800,
                "Location5979800",
                "It is illegal to drop the clusteredIndex",
            ));
        }
        if !metadata.clustered() && name == "_id_" {
            return Err(Error::new(72, "InvalidOptions", "cannot drop _id index"));
        }
        let index = metadata.indexes.iter().find(|index| {
            index.spec.get_str("name") == Ok(name.as_str()) && !removed.contains(&index.id)
        });
        let Some(index) = index else {
            if aborted {
                continue;
            }
            return Err(Error::new(
                27,
                "IndexNotFound",
                format!("index not found with name [{name}]"),
            ));
        };
        if index.build.is_some() {
            return Err(Error::new(
                27,
                "IndexNotFound",
                "cannot drop an unfinished member without its entire build group",
            ));
        }
        removed.push(index.id);
    }
    Ok(removed)
}

impl DocumentTransaction<'_> {
    /// Validate the same ordinary ready catalog on both owners in the
    /// transaction that resolves the selection and changes this catalog.
    pub(crate) fn verify_drop_catalog(
        &mut self,
        db: &str,
        coll: &str,
        uuid: bson::Uuid,
        peer: &BTreeMap<String, Document>,
    ) -> Result<()> {
        let matches = self.lookup_collection(db, coll)?.is_some_and(|meta| {
            meta.uuid == uuid
                && peer.len() == meta.indexes.len() + 1
                && peer.get("_id_") == Some(&meta.identifier_spec())
                && meta.indexes.iter().all(|index| {
                    index.build.is_none()
                        && routing::evacuation::supported_index(&index.spec)
                        && index
                            .spec
                            .get_str("name")
                            .is_ok_and(|name| peer.get(name) == Some(&index.information()))
                })
        });
        if !matches {
            return Err(Error::unsupported(
                "Paired index removal requires matching ready catalogs",
            ));
        }
        Ok(())
    }

    /// The outer result controls transaction commit. The inner result is the
    /// command response, allowing build cancellation to survive a later error.
    pub(crate) fn drop_indexes(
        &mut self,
        database: &str,
        collection: &str,
        selection: &Selection,
    ) -> Result<Result<Document>> {
        self.writable(database, collection)?;
        let physical;
        let pattern;
        let (collection, selection) =
            if let Some(bucket) = self.index_bucket(database, collection)? {
                physical = format!("{}{collection}", crate::timeseries::PREFIX);
                let selection = if let Selection::Key(key) = selection {
                    pattern = Selection::Key(
                        bucket
                            .series
                            .checked_key(key, || doc! {"dropIndexes":collection,"index":key})?,
                    );
                    &pattern
                } else {
                    selection
                };
                (physical.as_str(), selection)
            } else {
                (collection, selection)
            };
        let mut metadata = self.metadata(database, collection, false)?.ok_or_else(|| {
            Error::new(
                26,
                "NamespaceNotFound",
                format!("ns not found {database}.{collection}"),
            )
        })?;
        let names = names(&metadata, selection)?;
        let count = metadata.index_count(collection);
        let wildcard = matches!(selection, Selection::Name(name) if name == "*");
        let all_builds = names.first().is_some_and(|name| name == "*");
        let mut sorted_names = names.clone();
        sorted_names.sort();
        let mut groups = Vec::new();
        for index in &metadata.indexes {
            let Some(build) = &index.build else {
                continue;
            };
            if groups.contains(&build.uuid) {
                continue;
            }
            let mut members: Vec<_> = metadata
                .indexes
                .iter()
                .filter(|index| {
                    index
                        .build
                        .as_ref()
                        .is_some_and(|member| member.uuid == build.uuid)
                })
                .map(|index| {
                    index
                        .spec
                        .get_str("name")
                        .expect("normalized index")
                        .to_owned()
                })
                .collect();
            members.sort();
            if all_builds || sorted_names == members {
                groups.push(build.uuid);
            }
        }
        let mut removed = Vec::new();
        metadata.indexes.retain(|index| {
            if index
                .build
                .as_ref()
                .is_some_and(|build| groups.contains(&build.uuid))
            {
                removed.push(index.id);
                false
            } else {
                true
            }
        });
        let aborted = !groups.is_empty();
        let response = ready_indexes(&metadata, &names, aborted, wildcard).and_then(|mut ready| {
            let sharded =
                self.retain_shard_index(database, collection, &metadata, &mut ready, wildcard)?;
            if self.journal.enabled(database, collection) {
                for index in &metadata.indexes {
                    if ready.contains(&index.id) {
                        let name = index.spec.get_str("name").expect("normalized index");
                        self.journal.command_with_previous(
                            database,
                            &metadata,
                            doc! {"dropIndexes":collection,"index":name},
                            index.information(),
                        );
                    }
                }
            }
            metadata.indexes.retain(|index| !ready.contains(&index.id));
            metadata.order = crate::catalog::CatalogOrder::Updated;
            removed.extend(ready);
            let mut reply = doc! {"nIndexesWas":count as i32};
            if wildcard {
                reply.insert(
                    "msg",
                    if sharded {
                        "non-_id indexes and non-shard key indexes dropped for collection"
                    } else {
                        "non-_id indexes dropped for collection"
                    },
                );
            }
            reply.insert("ok", 1.0);
            Ok(reply)
        });
        if !removed.is_empty() {
            for id in removed {
                self.queue_cleanup(&id)?;
                self.index_changes
                    .push(index_stats::Change::Remove(database.into(), id));
            }
            self.inner.put(
                self.table,
                &catalog_key(database, collection)?,
                &metadata.encode()?,
            )?;
            self.cache_invalidations
                .push(crate::plan_cache::Invalidation::Collection(
                    database.into(),
                    collection.into(),
                ));
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_names_and_different_peer_definitions_preserve_ready_indexes() -> Result<()> {
        let store = Store::in_memory()?;
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, |tx| {
            tx.insert("db", "rows", &doc! {"_id":1,"k":2})?;
            Ok(())
        })?;
        let index = crate::index_spec::normalize(&doc! {"name":"k","key":{"k":1}})?;
        store.create_indexes(&mut worker, "db", "rows", &[index])?;
        for first in ["*", "k"] {
            let selection = Selection::Names(vec![first.into(), "missing".into()]);
            let outcome =
                store.transaction(&mut worker, |tx| tx.drop_indexes("db", "rows", &selection))?;
            assert_eq!(outcome.unwrap_err().code, 27);
        }
        store.read_transaction(&mut worker, |tx| {
            let meta = tx.lookup_collection("db", "rows")?.unwrap();
            assert_eq!(meta.indexes.len(), 1);
            let mut peer = BTreeMap::from([
                ("_id_".to_owned(), meta.identifier_spec()),
                ("k".to_owned(), meta.indexes[0].information()),
            ]);
            tx.verify_drop_catalog("db", "rows", meta.uuid, &peer)?;
            assert!(tx
                .verify_drop_catalog("db", "rows", bson::Uuid::new(), &peer)
                .is_err());
            peer.get_mut("k").unwrap().insert("key", doc! {"k":-1});
            assert!(tx
                .verify_drop_catalog("db", "rows", meta.uuid, &peer)
                .is_err());
            peer.remove("k");
            assert!(tx
                .verify_drop_catalog("db", "rows", meta.uuid, &peer)
                .is_err());
            Ok(())
        })
    }

    #[test]
    fn index_removal_rolls_back_and_cleanup_preserves_recreated_names() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in 0..9 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("drop", "rows", &doc! {"_id":id,"a":id,"b":id})
                })
                .unwrap();
        }
        let specs = ["a", "b"].map(|name| {
            crate::index_spec::normalize(&doc! {"key":{name:1},"name":name,"unique":true}).unwrap()
        });
        store
            .create_indexes(&mut worker, "drop", "rows", &specs)
            .unwrap();
        let before = store
            .transaction(&mut worker, |tx| {
                Ok(tx.metadata("drop", "rows", false)?.unwrap())
            })
            .unwrap();
        let result: Result<()> = store.transaction(&mut worker, |tx| {
            tx.drop_indexes(
                "drop",
                "rows",
                &Selection::Names(vec!["a".into(), "b".into()]),
            )??;
            Err(Error::bad_value("force rollback after removal"))
        });
        assert!(result.is_err());
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("drop", "rows", false)?.unwrap().encode()?,
                    before.encode()?
                );
                for index in &before.indexes {
                    assert_eq!(
                        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, true)?
                            .record_count()?,
                        9
                    );
                }
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.drop_indexes("drop", "rows", &Selection::Name("a".into()))
            })
            .unwrap()
            .unwrap();
        // Reuse the catalog name before the old tree's cleanup runs.
        store
            .create_indexes(&mut worker, "drop", "rows", &specs[..1])
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("drop", "rows", false)?.unwrap();
                let recreated = metadata
                    .indexes
                    .iter()
                    .find(|index| index.spec.get_str("name") == Ok("a"))
                    .unwrap();
                assert_ne!(recreated.id, before.indexes[0].id);
                assert!(Tree::secondary(
                    &mut tx.inner,
                    tx.table,
                    before.indexes[0].id,
                    &before.indexes[0].spec,
                    true
                )?
                .root()?
                .is_none());
                for index in &metadata.indexes {
                    assert_eq!(
                        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, true)?
                            .record_count()?,
                        9
                    );
                }
                Ok(())
            })
            .unwrap();
        for (a, b) in [(1, 20), (20, 1)] {
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.insert(
                        "drop",
                        "rows",
                        &doc! {"_id":99,"a":a,"b":b}
                    ))
                    .unwrap_err()
                    .code,
                11000
            );
        }
        store
            .transaction(&mut worker, |tx| {
                tx.insert("drop", "rows", &doc! {"_id":99,"a":99,"b":99})
            })
            .unwrap();
    }
}
