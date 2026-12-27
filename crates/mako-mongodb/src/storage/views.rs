//! View catalog records share the transaction and persistence of ordinary data.
use super::*;
use crate::view::Definition;

impl DocumentTransaction<'_> {
    pub(crate) fn view_definition(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<Definition>> {
        if collection == "system.views" {
            return Ok(None);
        }
        self.get(
            database,
            "system.views",
            &Bson::String(format!("{database}.{collection}")),
        )?
        .as_ref()
        .map(|document| Definition::decode(database, document))
        .transpose()
    }

    pub(crate) fn reject_view(&mut self, database: &str, collection: &str) -> Result<()> {
        if let Some(view) = self.view_definition(database, collection)? {
            Err(view.read_only_error(database))
        } else {
            Ok(())
        }
    }

    pub(crate) fn view_definitions(
        &mut self,
        database: &str,
    ) -> Result<BTreeMap<String, Definition>> {
        let mut result = BTreeMap::new();
        let mut after = None;
        loop {
            crate::session_cache::check_interrupt()?;
            let rows = self.scan(database, "system.views", after.as_deref(), 32)?;
            if rows.is_empty() {
                break;
            }
            for (key, document) in rows {
                after = Some(key);
                let view = Definition::decode(database, &document)?;
                result.insert(view.name.clone(), view);
            }
        }
        Ok(result)
    }

    pub(crate) fn create_view(
        &mut self,
        database: &str,
        definition: &Definition,
        requested: Option<&Document>,
    ) -> Result<()> {
        crate::authorization::pipeline::check_view(database, definition)?;
        if let Some(existing) = self.view_definition(database, &definition.name)? {
            return existing.equivalent(database, Some(definition), requested);
        }
        if let Some(existing) = self.lookup_collection(database, &definition.name)? {
            return existing.creation_conflict(database, &definition.name);
        }
        let mut views = self.view_definitions(database)?;
        views.insert(definition.name.clone(), definition.clone());
        crate::view::validate_graph(database, &definition.name, &views)?;
        if definition.collation.is_some() {
            self.has_collations.store(true, AtomicOrdering::Release);
        }
        self.insert(database, "system.views", &definition.document(database))?;
        Ok(())
    }

    pub(crate) fn modify_view(&mut self, database: &str, definition: &Definition) -> Result<()> {
        crate::authorization::pipeline::check_view(database, definition)?;
        let mut views = self.view_definitions(database)?;
        views.insert(definition.name.clone(), definition.clone());
        crate::view::validate_graph(database, &definition.name, &views)?;
        self.delete(
            database,
            "system.views",
            &Bson::String(format!("{database}.{}", definition.name)),
        )?;
        self.insert(database, "system.views", &definition.document(database))?;
        Ok(())
    }

    pub(crate) fn drop_view(&mut self, database: &str, collection: &str) -> Result<bool> {
        if self.view_definition(database, collection)?.is_none() {
            return Ok(false);
        }
        self.delete(
            database,
            "system.views",
            &Bson::String(format!("{database}.{collection}")),
        )
    }

    /// An expanded view compares values using the view locale, but its
    /// bounds and index-key metadata must refer to the physical collection.
    pub(crate) fn source_ordering(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<crate::collation::Collation> {
        Ok(crate::collation::current()
            .for_pipeline()
            .with_identifier(self.namespace_ordering(database, collection)?))
    }

    /// Check view conflicts before a pipeline can yield a row, including
    /// pipelines whose outer input is empty or ends before a union starts.
    pub(crate) fn check_view_references(
        &mut self,
        database: &str,
        pipeline: &[Bson],
    ) -> Result<()> {
        if self.has_collations.load(AtomicOrdering::Acquire) || !crate::collation::simple() {
            for name in Definition::pipeline_references(pipeline) {
                if let Some(view) = self.view_definition(database, &name)? {
                    view.check_ordering(Some(database))?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn resolve_view(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<(String, Vec<Bson>)> {
        let requested = collection;
        let mut collection = collection.to_owned();
        let mut definitions = Vec::new();
        while let Some(mut view) = self.view_definition(database, &collection)? {
            if let Some(bucket) = self.bucket_for_view(database, &view)? {
                // Runtime bucket flags are part of the expanded command,
                // never of the definition stored in system.views.
                let spec = view.pipeline[0]
                    .as_document_mut()
                    .unwrap()
                    .get_document_mut("$_internalUnpackBucket")
                    .unwrap();
                spec.insert("assumeNoMixedSchemaData", true);
                spec.insert("usesExtendedRange", bucket.metadata.extended_range);
                spec.insert("fixedBuckets", false);
                if !definitions.is_empty() {
                    view.check_ordering(None)?;
                }
            } else {
                view.check_ordering(None)?;
            }
            if definitions.len() == 19 {
                return Err(Error::new(
                    165,
                    "ViewDepthLimitExceeded",
                    "View depth too deep or view cycle detected; maximum depth is 20",
                ));
            }
            collection = view.source;
            definitions.push(view.pipeline);
        }
        crate::operation::resolved_source(database, requested, &collection);
        let pipeline = definitions.into_iter().rev().flatten().collect();
        Ok((collection, pipeline))
    }
}

impl Store {
    // Statistics use raw snapshot reads; view checks must use that same snapshot.
    pub(super) fn reject_view_snapshot(
        &self,
        transaction: &mut Transaction<'_>,
        database: &str,
        collection: &str,
        epoch: [u8; 12],
    ) -> Result<()> {
        if let Some(view) = self.view_snapshot(transaction, database, collection, epoch)? {
            return Err(view.read_only_error(database));
        }
        Ok(())
    }

    pub(super) fn view_snapshot(
        &self,
        transaction: &mut Transaction<'_>,
        database: &str,
        collection: &str,
        epoch: [u8; 12],
    ) -> Result<Option<Definition>> {
        if collection == "system.views" {
            return Ok(None);
        }
        let mut catalog = vec![0];
        catalog.extend(database.as_bytes());
        catalog.push(0);
        catalog.extend(b"system.views");
        let Some(bytes) = transaction.get_read_only(self.table, &catalog)? else {
            return Ok(None);
        };
        let metadata = Collection::decode(&bytes)?;
        if metadata.database_epoch != epoch {
            return Ok(None);
        }
        let id = Bson::String(format!("{database}.{collection}"));
        let encoded = encode_id(&id)?;
        let mut found = None;
        if metadata.sequenced() {
            if let Some(key) =
                record_address::identifier_key(transaction, self.table, &metadata, &id)?
            {
                found = transaction.get_read_only(self.table, &key)?;
            }
        } else if encoded.len() <= MAX_KEY_BYTES - 13 {
            found = transaction.get_read_only(self.table, &document_key(&metadata.id, &encoded))?;
        } else {
            let prefix = large_identifier_prefix(&metadata.id, &encoded);
            let mut failure = None;
            transaction.visit_read_only(
                self.table,
                &prefix,
                Some(&prefix_successor(&prefix)),
                false,
                |_, bytes| match decode_document(bytes)
                    .and_then(|row| row.get("_id").map(encode_id).transpose())
                {
                    Ok(Some(value)) if value == encoded => {
                        found = Some(bytes.to_vec());
                        false
                    }
                    Err(error) => {
                        failure = Some(error);
                        false
                    }
                    _ => true,
                },
            )?;
            if let Some(error) = failure {
                return Err(error);
            }
        }
        found
            .map(|bytes| Definition::decode(database, &decode_document(&bytes)?))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_views_reject_writes_and_roll_back_invalid_changes() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("test", "base", &doc! {"_id":1,"value":7})?;
                    tx.create_view(
                        "test",
                        &Definition {
                            name: "v".into(),
                            source: "base".into(),
                            pipeline: vec![doc! {"$match":{"value":7}}.into()],
                            collation: None,
                        },
                        None,
                    )?;
                    Ok(())
                })
                .unwrap();
            let error = store
                .transaction(&mut worker, |tx| tx.insert("test", "v", &doc! {"_id":2}))
                .unwrap_err();
            assert_eq!(error.code, 166);
            let error = store
                .transaction(&mut worker, |tx| {
                    tx.modify_view(
                        "test",
                        &Definition {
                            name: "v".into(),
                            source: "v".into(),
                            pipeline: Vec::new(),
                            collation: None,
                        },
                    )
                })
                .unwrap_err();
            assert_eq!(error.code, 5);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let (source, pipeline) = tx.resolve_view("test", "v")?;
                assert_eq!(source, "base");
                assert_eq!(pipeline, vec![Bson::Document(doc! {"$match":{"value":7}})]);
                assert_eq!(tx.scan("test", "base", None, 10)?.len(), 1);
                assert_eq!(tx.view_definitions("test")?.len(), 1);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn view_validation_does_not_evaluate_constant_expressions() {
        let definition = Definition {
            name: "v".into(),
            source: "base".into(),
            pipeline: vec![doc! {"$project":{"x":{"$divide":[1,0]}}}.into()],
            collation: None,
        };
        let context = crate::expression::Context::default();
        definition.validate_pipeline("test", &context).unwrap();
        assert!(crate::aggregate::Pipeline::parse(
            &definition.pipeline,
            &context,
            true,
            &crate::hint::Hint::None
        )
        .is_err());
    }
}
