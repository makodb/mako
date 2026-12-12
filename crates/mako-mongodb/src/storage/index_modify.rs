//! Index options change atomically without replacing their storage identity.
use super::*;
use crate::index_modify::{invalid, Change, Request};

fn information(spec: &Document) -> Document {
    let mut result = Document::new();
    for field in ["v", "unique", "hidden"] {
        if let Some(value) = spec.get(field) {
            result.insert(field, value.clone());
        }
    }
    result.extend(
        spec.iter()
            .filter(|(field, _)| !matches!(field.as_str(), Some("v" | "unique" | "hidden")))
            .map(|(field, value)| (field.clone(), value.clone())),
    );
    result
}

fn select(
    metadata: &Collection,
    change: &Change,
    database: &str,
    collection: &str,
) -> Result<usize> {
    if change.name.is_some() && change.key.is_some() {
        return Err(invalid("Cannot specify both key pattern and name."));
    }
    if change.name.is_none() && change.key.is_none() {
        return Err(invalid("Must specify either index name or key pattern."));
    }
    if change.hidden.is_none() && change.expiration.is_none() {
        return Err(invalid(
            "no expireAfterSeconds, hidden, unique, or prepareUnique field",
        ));
    }
    if change.expiration.is_some_and(|seconds| seconds < 0) {
        return Err(invalid(
            "TTL index 'expireAfterSeconds' option cannot be less than 0",
        ));
    }
    let identifier = Collection::identifier_index_spec();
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
    let key = Bson::Document(change.key.clone().unwrap_or_default());
    for (position, spec) in specs {
        let matches = if let Some(name) = name {
            spec.get_str("name") == Ok(name)
        } else {
            crate::compare::compare(spec.get("key").expect("normalized index"), &key)?
                == std::cmp::Ordering::Equal
        };
        if matches {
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
        crate::bson_diagnostic::document(&mut message, &information(found[0].1))?;
        message.extend_from_slice(b", ");
        crate::bson_diagnostic::document(&mut message, &information(found[1].1))?;
        return Err(Error::from_bytes(181, "AmbiguousIndexKeyPattern", message));
    }
    let (position, spec) = found[0];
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
    if change.hidden.is_some() {
        if collection.starts_with("system.") && !collection.starts_with("system.buckets.") {
            return Err(Error::bad_value("Can't hide index on system collection"));
        }
        if position == 0 {
            return Err(Error::bad_value("can't hide _id index"));
        }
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
        let mut metadata = self
            .metadata(database, collection, false)?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "ns does not exist"))?;
        let selected = request
            .index
            .as_ref()
            .map(|change| select(&metadata, change, database, collection))
            .transpose()?;
        request.collection_options()?;
        let mut reply = Document::new();
        if let (Some(position), Some(change)) = (selected, &request.index) {
            let index = &mut metadata.indexes[position - 1];
            let before = index.spec.clone();
            if let Some(seconds) = change.expiration {
                if let Ok(old) = index.spec.get_i32("expireAfterSeconds") {
                    reply.insert("expireAfterSeconds_old", i64::from(old));
                }
                reply.insert("expireAfterSeconds_new", i64::from(seconds));
                index.spec.insert("expireAfterSeconds", seconds);
            }
            if let Some(hidden) = change.hidden {
                let old = index.spec.get_bool("hidden").unwrap_or(false);
                if old != hidden {
                    if hidden {
                        index.spec.insert("hidden", true);
                    } else {
                        index.spec.remove("hidden");
                    }
                    reply.insert("hidden_old", old);
                    reply.insert("hidden_new", hidden);
                }
            }
            let changed = before != index.spec;
            if changed {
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
}
