//! Index options change atomically without replacing their storage identity.
use super::*;
use crate::index_modify::{invalid, Change, Request};

fn select(
    metadata: &Collection,
    change: &Change,
    database: &str,
    collection: &str,
) -> Result<usize> {
    let series = metadata
        .options
        .get("timeseries")
        .map(crate::timeseries::Series::parse)
        .transpose()?;
    if series.is_some() && change.expiration.is_some() {
        return Err(invalid("TTL indexes are not supported for time-series collections. Please refer to the documentation and use the top-level 'expireAfterSeconds' option instead"));
    }
    if change.name.is_some() && change.key.is_some() {
        return Err(invalid("Cannot specify both key pattern and name."));
    }
    if change.name.is_none() && change.key.is_none() {
        return Err(invalid("Must specify either index name or key pattern."));
    }
    if change.modifications() == 0 {
        return Err(invalid(
            "no expireAfterSeconds, hidden, unique, or prepareUnique field",
        ));
    }
    if change.unique.is_some() && change.non_unique.is_some() {
        return Err(invalid(
            "collMod does not support 'unique' and 'forceNonUnique' options at the same time",
        ));
    }
    if change.expiration.is_some_and(|seconds| seconds < 0) {
        return Err(invalid(
            "TTL index 'expireAfterSeconds' option cannot be less than 0",
        ));
    }
    let identifier = metadata.identifier_spec();
    let specs = std::iter::once((0, &identifier)).chain(
        metadata
            .indexes
            .iter()
            .enumerate()
            .filter(|(_, index)| index.build.is_none())
            .map(|(position, index)| (position + 1, &index.spec)),
    );
    let mut found = Vec::new();
    let name = change.name.as_deref().filter(|name| !name.is_empty());
    let key = Bson::Document(match (&change.key, &series) {
        (Some(key), Some(series)) => {
            crate::timeseries::index::physical_key(series.meta.as_deref(), key)
        }
        _ => change.key.clone().unwrap_or_default(),
    });
    for (position, spec) in specs {
        let matches = if let Some(name) = name {
            spec.get_str("name") == Ok(name)
        } else {
            crate::compare::compare(spec.get("key").expect("normalized index"), &key)?
                == std::cmp::Ordering::Equal
        };
        if matches {
            if position == 0 && metadata.clustered() {
                if series.is_none() && change.hidden.is_some() {
                    return Err(Error::new(
                        6011800,
                        "Location6011800",
                        "The 'hidden' option is not supported for a clusteredIndex",
                    ));
                }
                continue;
            }
            found.push((position, spec));
        }
    }
    if found.is_empty() {
        let mut message = b"cannot find index ".to_vec();
        if let Some(name) = name {
            message.extend_from_slice(name.as_bytes());
        } else {
            crate::bson_diagnostic::document(&mut message, key.as_document().unwrap())?;
        }
        message.extend_from_slice(format!(" for ns {database}.{collection}").as_bytes());
        return Err(Error::from_bytes(27, "IndexNotFound", message));
    }
    if found.len() > 1 {
        let mut message = b"index keyPattern ".to_vec();
        crate::bson_diagnostic::document(&mut message, key.as_document().unwrap())?;
        message.extend_from_slice(
            format!(
                " matches {} indexes, must use index name. Conflicting indexes:",
                found.len()
            )
            .as_bytes(),
        );
        crate::bson_diagnostic::document(
            &mut message,
            &if found[0].0 == 0 {
                found[0].1.clone()
            } else {
                metadata.indexes[found[0].0 - 1].information()
            },
        )?;
        message.extend_from_slice(b", ");
        crate::bson_diagnostic::document(
            &mut message,
            &if found[1].0 == 0 {
                found[1].1.clone()
            } else {
                metadata.indexes[found[1].0 - 1].information()
            },
        )?;
        return Err(Error::from_bytes(181, "AmbiguousIndexKeyPattern", message));
    }
    let (position, spec) = found[0];
    if series.is_some() && change.prepared.is_some() {
        return Err(invalid(
            "cannot set 'prepareUnique' for indexes of a time-series collection.",
        ));
    }
    if change.expiration.is_some() {
        if position == 0 {
            return Err(invalid("the _id field does not support TTL indexes"));
        }
        if spec.get_document("key").unwrap().len() != 1 {
            return Err(invalid(
                "TTL indexes are single-field indexes, compound indexes do not support TTL",
            ));
        }
    }
    let unique = position == 0 || spec.get_bool("unique").unwrap_or(false);
    if let Some(requested) = change.unique {
        if !requested {
            return Err(Error::bad_value("Cannot make index non-unique"));
        }
        if !unique && !spec.get_bool("prepareUnique").unwrap_or(false) {
            return Err(invalid(
                "Cannot make index unique with 'prepareUnique=false'. Run collMod to set it first.",
            ));
        }
    }
    if change.hidden.is_some() {
        if collection.starts_with("system.") && !collection.starts_with("system.buckets.") {
            return Err(Error::bad_value("Can't hide index on system collection"));
        }
        if position == 0 {
            return Err(Error::bad_value("can't hide _id index"));
        }
    }
    if change.non_unique == Some(false) {
        return Err(Error::bad_value("'forceNonUnique: false' is not supported"));
    }
    // A catalog edit must never publish a definition that cannot be
    // decoded and used again after restart. Apply the creation rules here.
    if crate::wildcard::is_wildcard(spec) {
        let mut candidate = spec.clone();
        if let Some(seconds) = change.expiration {
            candidate.insert("expireAfterSeconds", seconds);
        }
        if change.unique == Some(true) {
            candidate.remove("prepareUnique");
            candidate.insert("unique", true);
        }
        crate::wildcard::options(&candidate, &candidate)?;
    }
    Ok(position)
}

impl DocumentTransaction<'_> {
    pub(crate) fn modify_collection(
        &mut self,
        database: &str,
        collection: &str,
        request: &Request,
    ) -> Result<Document> {
        self.writable(database, collection)?;
        if request.validation.images == Some(true) {
            self.ensure_preimages()?;
        }
        let mut metadata = self.metadata(database, collection, false)?.ok_or_else(|| {
            if request.dry_run {
                invalid("option not supported on a view: index")
            } else if request.unique_conversion() {
                Error::new(
                    26,
                    "NamespaceNotFound",
                    format!(
                        "ns does not exist for unique index conversion: {database}.{collection}"
                    ),
                )
            } else {
                Error::new(26, "NamespaceNotFound", "ns does not exist")
            }
        })?;
        let selected = request
            .index
            .as_ref()
            .map(|change| select(&metadata, change, database, collection))
            .transpose()?;
        request.collection_options()?;
        let original = self
            .journal
            .enabled(database, collection)
            .then(|| metadata.options.clone());
        let context = crate::expression::Context::with_cluster_time(self.clock.current())
            .with_database(database)
            .with_api_strict(request.strict);
        let validation_changed = self.apply_validation_options(&mut metadata, request, &context)?;
        let mut reply = Document::new();
        if let (Some(position), Some(change)) = (selected, &request.index) {
            if position == 0 {
                if request.dry_run && change.modifications() > 1 {
                    return Err(invalid("unique: true cannot be combined with any other modification in dry run mode."));
                }
                if change.non_unique == Some(true) {
                    return Err(Error::new(
                        9037800,
                        "Location9037800",
                        "Should not be refreshing the _id index",
                    ));
                }
                if validation_changed && !request.dry_run {
                    self.inner.put(
                        self.table,
                        &catalog_key(database, collection)?,
                        &metadata.encode()?,
                    )?;
                }
                return Ok(doc! {"ok":1.0});
            }
            if change.hidden == Some(true) {
                let mut dropping = vec![metadata.indexes[position - 1].id];
                self.retain_shard_index(database,collection,&metadata,&mut dropping,false).map_err(|e| if e.code==370 {invalid("Can't hide the only compatible index for this collection's shard key")} else {e})?;
            }
            if change.unique == Some(true) || change.prepared == Some(true) {
                let mut proposed = metadata.indexes[position - 1].spec.clone();
                proposed.insert("unique", true);
                self.check_unique_prefix(database, collection, &proposed)?;
            }
            let index = &mut metadata.indexes[position - 1];
            let before = index.spec.clone();
            let mut information = index.information();
            let unique = before.get_bool("unique").unwrap_or(false);
            let prepared = before.get_bool("prepareUnique").unwrap_or(false);
            let change_prepared = !unique
                && change
                    .prepared
                    .is_some_and(|requested| requested != prepared);
            if change_prepared && change.modifications() > 1 {
                return Err(invalid(
                    "prepareUnique cannot be combined with any other modification.",
                ));
            }
            if request.dry_run && change.modifications() > 1 {
                return Err(invalid(
                    "unique: true cannot be combined with any other modification in dry run mode.",
                ));
            }
            if change.unique == Some(true) {
                Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?
                    .check_conversion()?;
            }
            if request.dry_run {
                return Ok(doc! {"ok":1.0});
            }
            if change.unique == Some(true) && crate::index_spec::hashed(&index.spec) {
                return Err(crate::index_spec::hashed_unique());
            }
            if let Some(seconds) = change.expiration {
                if let Ok(old) = index.spec.get_i32("expireAfterSeconds") {
                    reply.insert("expireAfterSeconds_old", i64::from(old));
                }
                reply.insert("expireAfterSeconds_new", i64::from(seconds));
                index.spec.insert("expireAfterSeconds", seconds);
                information.insert("expireAfterSeconds", seconds);
            }
            if let Some(hidden) = change.hidden {
                let old = index.spec.get_bool("hidden").unwrap_or(false);
                if old != hidden {
                    if hidden {
                        index.spec.insert("hidden", true);
                        information.insert("hidden", true);
                    } else {
                        index.spec.remove("hidden");
                        information.remove("hidden");
                    }
                    reply.insert("hidden_old", old);
                    reply.insert("hidden_new", hidden);
                }
            }
            if change.unique == Some(true) && !unique {
                index.spec.insert("unique", true);
                information.insert("unique", true);
                index.spec.remove("prepareUnique");
                information.remove("prepareUnique");
                reply.insert("unique_new", true);
            }
            if change_prepared {
                let requested = change.prepared.unwrap();
                if requested {
                    index.spec.insert("prepareUnique", true);
                    information.insert("prepareUnique", true);
                } else {
                    index.spec.remove("prepareUnique");
                    information.remove("prepareUnique");
                }
                reply.insert("prepareUnique_old", prepared);
                reply.insert("prepareUnique_new", requested);
            }
            if change.non_unique == Some(true) && unique {
                index.spec.remove("unique");
                information.remove("unique");
                reply.insert("forceNonUnique_new", true);
            }
            let changed = before != index.spec;
            if changed {
                self.index_changes
                    .push(index_stats::Change::Register(database.into(), index.id));
                index.information = Some(information);
                metadata.order = crate::catalog::CatalogOrder::Updated;
                self.inner.put(
                    self.table,
                    &catalog_key(database, collection)?,
                    &metadata.encode()?,
                )?;
            }
            // TTL requests refresh the entry even when its duration is unchanged.
            if changed || change.expiration.is_some() {
                self.cache_invalidations
                    .push(crate::plan_cache::Invalidation::Collection(
                        database.into(),
                        collection.into(),
                    ));
            }
        }
        if validation_changed {
            metadata.order = crate::catalog::CatalogOrder::Updated;
            self.inner.put(
                self.table,
                &catalog_key(database, collection)?,
                &metadata.encode()?,
            )?;
        }
        // A successful bare collMod emits a modify event even though it
        // leaves the stored collection options and index definitions intact.
        let bare = request.index.is_none() && !request.validation.changed() && !request.dry_run;
        if let Some(options) = original.filter(|_| bare || validation_changed || !reply.is_empty())
        {
            let mut prior = doc! {"uuid":metadata.uuid};
            prior.extend(options);
            let mut previous = doc! {"collectionOptions_old":prior};
            let mut body = doc! {"collMod":collection};
            body.extend(request.validation.information(None));
            if let Some(enabled) = request.validation.images {
                body.insert(
                    crate::collection_validation_options::IMAGES,
                    doc! {"enabled":enabled},
                );
            }
            if let Some(validator) = &request.validation.validator {
                body.insert("validator", validator);
            }
            if let Some(position) = selected.filter(|i| *i != 0) {
                let index = &metadata.indexes[position - 1];
                let mut values = doc! {"name":index.spec.get_str("name").expect("index name")};
                let mut old = Document::new();
                for field in [
                    "expireAfterSeconds",
                    "unique",
                    "hidden",
                    "prepareUnique",
                    "forceNonUnique",
                ] {
                    if let Some(value) = reply.get(format!("{field}_new")) {
                        values.insert(field, value.clone());
                    }
                    if let Some(value) = reply.get(format!("{field}_old")) {
                        old.insert(field, value.clone());
                    }
                }
                body.insert("index", values);
                if !old.is_empty() {
                    previous.insert("indexOptions_old", old);
                }
            }
            self.journal
                .command_with_previous(database, &metadata, body, previous);
        }
        reply.insert("ok", 1.0);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(hidden: bool, seconds: i32) -> Request {
        Request::parse(&doc! {"collMod":"rows", "index":{"name":"candidate", "hidden":hidden, "expireAfterSeconds":seconds}, "$db":"modify"}).unwrap()
    }

    #[test]
    fn index_changes_commit_identity_and_cache_invalidation_with_catalog() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("modify", "rows", &doc! {"_id":0,"key":0})
            })
            .unwrap();
        let spec =
            crate::index_spec::normalize(&doc! {"key":{"key":1},"name":"candidate","unique":true})
                .unwrap();
        store
            .create_indexes(&mut worker, "modify", "rows", &[spec])
            .unwrap();
        let before = store
            .transaction(&mut worker, |tx| tx.metadata("modify", "rows", false))
            .unwrap()
            .unwrap();
        let epoch = store.cache_epoch().unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.modify_collection("modify", "rows", &request(true, 1))?;
            Err(Error::bad_value("abort after catalog modification"))
        });
        assert_eq!(aborted.unwrap_err().code, 2);
        assert!(Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("modify", "rows", false)?.unwrap().encode()?,
                    before.encode()?
                );
                tx.modify_collection("modify", "rows", &request(true, 1))?;
                Ok(())
            })
            .unwrap();
        assert!(!Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("modify", "rows", false)?.unwrap();
                assert_eq!(metadata.id, before.id);
                assert_eq!(metadata.generation, before.generation);
                assert_eq!(metadata.indexes[0].id, before.indexes[0].id);
                assert!(tx.ordered_read_indexes("modify", "rows")?.is_empty());
                tx.validate_secondary_cursor("modify", "rows", &before.indexes[0].id)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert(
                    "modify",
                    "rows",
                    &doc! {"_id":1,"key":0}
                ))
                .unwrap_err()
                .code,
            11000
        );
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let index = &tx.metadata("modify", "rows", false)?.unwrap().indexes[0];
                assert_eq!(index.id, before.indexes[0].id);
                assert_eq!(index.spec.get_bool("hidden"), Ok(true));
                assert_eq!(index.spec.get_i32("expireAfterSeconds"), Ok(1));
                tx.modify_collection("modify", "rows", &request(false, 1))?;
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(tx.ordered_read_indexes("modify", "rows")?.len(), 1);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn ttl_batches_recheck_changed_duration_and_expire_hidden_indexes_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for (id, millis) in [(0, 0), (1, 100_000)] {
                    tx.insert(
                        "modify",
                        "rows",
                        &doc! {"_id":id,"key":bson::DateTime::from_millis(millis)},
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let spec =
            crate::index_spec::normalize(&doc! {"key":{"key":1},"name":"candidate"}).unwrap();
        store
            .create_indexes(&mut worker, "modify", "rows", &[spec])
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.modify_collection("modify", "rows", &request(false, 1))
            })
            .unwrap();
        let mut pass = super::super::ttl::Pass::new();
        let now = bson::DateTime::from_millis(2000);
        assert!(store.ttl_batch(&mut worker, &mut pass, now).unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.modify_collection("modify", "rows", &request(false, 100))
            })
            .unwrap();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.scan("modify", "rows", None, 10))
                .unwrap()
                .len(),
            2
        );
        store
            .transaction(&mut worker, |tx| {
                tx.modify_collection("modify", "rows", &request(true, 1))
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut pass = super::super::ttl::Pass::new();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        assert!(store
            .transaction(&mut worker, |tx| tx.get("modify", "rows", &0.into()))
            .unwrap()
            .is_none());
        assert!(store
            .transaction(&mut worker, |tx| tx.get("modify", "rows", &1.into()))
            .unwrap()
            .is_some());
    }
    fn unique_request(options: Document, dry: bool) -> Request {
        let mut index = doc! {"name":"candidate"};
        index.extend(options);
        Request::parse(&doc! {"collMod":"rows","index":index,"dryRun":dry,"$db":"unique"}).unwrap()
    }

    #[test]
    fn wildcard_options_cannot_invalidate_the_persisted_catalog() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let spec = crate::index_spec::normalize(
                &doc! {"key":{"$**":1},"name":"candidate","prepareUnique":true},
            )
            .unwrap();
            store
                .create_indexes(&mut worker, "unique", "rows", &[spec])
                .unwrap();
            for option in [doc! {"unique":true}, doc! {"expireAfterSeconds":60}] {
                let change = unique_request(option, false);
                let error = store
                    .transaction(&mut worker, |tx| {
                        tx.modify_collection("unique", "rows", &change)
                    })
                    .unwrap_err();
                assert_eq!(error.code, 67);
            }
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let spec = &tx.metadata("unique", "rows", false)?.unwrap().indexes[0].spec;
                assert!(!spec.contains_key("expireAfterSeconds"));
                assert!(!spec.contains_key("unique"));
                assert_eq!(spec.get_bool("prepareUnique"), Ok(true));
                tx.insert("unique", "rows", &doc! {"_id":1,"a":3})
            })
            .unwrap();
    }

    #[test]
    fn prepared_constraints_commit_with_identity_and_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("unique", "rows", &doc! {"_id":0,"key":0})?;
                tx.insert("unique", "rows", &doc! {"_id":1,"key":0})?;
                Ok(())
            })
            .unwrap();
        let spec =
            crate::index_spec::normalize(&doc! {"key":{"key":1},"name":"candidate"}).unwrap();
        store
            .create_indexes(&mut worker, "unique", "rows", &[spec])
            .unwrap();
        let before = store
            .transaction(&mut worker, |tx| tx.metadata("unique", "rows", false))
            .unwrap()
            .unwrap();
        let epoch = store.cache_epoch().unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.modify_collection(
                "unique",
                "rows",
                &unique_request(doc! {"prepareUnique":true}, false),
            )?;
            Err(Error::bad_value("roll back preparation"))
        });
        assert!(aborted.is_err());
        assert!(Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("unique", "rows", false)?.unwrap().encode()?,
                    before.encode()?
                );
                tx.modify_collection(
                    "unique",
                    "rows",
                    &unique_request(doc! {"prepareUnique":true}, false),
                )
            })
            .unwrap();
        assert!(!Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
        store
            .transaction(&mut worker, |tx| {
                let update =
                    Update::parse(&Bson::Document(doc! {"$set":{"payload":1}}), false, &[])?;
                tx.update_next(
                    "unique",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":0})?,
                    &update,
                    false,
                )
            })
            .unwrap();
        let error = store
            .transaction(&mut worker, |tx| {
                let update = Update::parse(
                    &Bson::Document(doc! {"$set":{"key":0.0,"payload":2}}),
                    false,
                    &[],
                )?;
                tx.update_next(
                    "unique",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":0})?,
                    &update,
                    false,
                )
            })
            .err()
            .unwrap();
        assert_eq!(error.code, 11000);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.get("unique", "rows", &0.into())?
                        .unwrap()
                        .get_i32("payload"),
                    Ok(1)
                );
                tx.delete("unique", "rows", &1.into())
            })
            .unwrap();
        let prepared = store
            .transaction(&mut worker, |tx| {
                tx.metadata("unique", "rows", false)?.unwrap().encode()
            })
            .unwrap();
        let epoch = store.cache_epoch().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.modify_collection(
                    "unique",
                    "rows",
                    &unique_request(doc! {"unique":true}, true),
                )
            })
            .unwrap();
        assert!(Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("unique", "rows", false)?.unwrap().encode()?,
                    prepared
                );
                tx.modify_collection(
                    "unique",
                    "rows",
                    &unique_request(doc! {"unique":true}, false),
                )
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert(
                    "unique",
                    "rows",
                    &doc! {"_id":2,"key":0}
                ))
                .unwrap_err()
                .code,
            11000
        );
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("unique", "rows", false)?.unwrap();
                assert_eq!(metadata.id, before.id);
                assert_eq!(metadata.indexes[0].id, before.indexes[0].id);
                assert_eq!(metadata.indexes[0].spec.get_bool("unique"), Ok(true));
                assert!(!metadata.indexes[0].spec.contains_key("prepareUnique"));
                tx.validate_secondary_cursor("unique", "rows", &before.indexes[0].id)?;
                tx.modify_collection(
                    "unique",
                    "rows",
                    &unique_request(doc! {"forceNonUnique":true}, false),
                )
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("unique", "rows", &doc! {"_id":2,"key":0})
            })
            .unwrap();
    }

    #[test]
    fn conversion_reports_reference_duplicate_groups_without_mutating_catalog() {
        for line in include_str!("../../tests/fixtures/index_unique_violations.hex").lines() {
            let bytes: Vec<u8> = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for document in case.get_array("documents").unwrap() {
                        tx.insert("unique", "rows", document.as_document().unwrap())?;
                    }
                    Ok(())
                })
                .unwrap();
            let spec = crate::index_spec::normalize(case.get_document("spec").unwrap()).unwrap();
            store
                .create_indexes(&mut worker, "unique", "rows", &[spec])
                .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.modify_collection(
                        "unique",
                        "rows",
                        &unique_request(doc! {"prepareUnique":true}, false),
                    )
                })
                .unwrap();
            let before = store
                .transaction(&mut worker, |tx| {
                    tx.metadata("unique", "rows", false)?.unwrap().encode()
                })
                .unwrap();
            let epoch = store.cache_epoch().unwrap();
            let error = store
                .transaction(&mut worker, |tx| {
                    tx.modify_collection(
                        "unique",
                        "rows",
                        &unique_request(doc! {"unique":true}, false),
                    )
                })
                .unwrap_err();
            assert_eq!(
                crate::codec::encode(&error.response()).unwrap(),
                crate::codec::encode(case.get_document("error").unwrap()).unwrap(),
                "{:?}",
                case.get("case")
            );
            assert!(Arc::ptr_eq(&epoch, &store.cache_epoch().unwrap()));
            store
                .transaction(&mut worker, |tx| {
                    assert_eq!(
                        tx.metadata("unique", "rows", false)?.unwrap().encode()?,
                        before
                    );
                    Ok(())
                })
                .unwrap();
        }
    }
}
