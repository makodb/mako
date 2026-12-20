//! Validation options and index changes share a catalog transaction.
use super::*;
use crate::collection_validation_options::Options;
use crate::collection_validator::Validator;

impl DocumentTransaction<'_> {
    pub(crate) fn bypass_document_validation(&mut self, bypass: bool) {
        self.bypass_validation = bypass;
    }

    pub(crate) fn validate_document(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
        old: Option<&Document>,
        new: &Document,
    ) -> Result<()> {
        if matches!(self.placement, Placement::ConfigServer) {
            self.validate_shard_write(database, collection, old, new)?;
        }
        // Inserts run the parameter check after rejecting duplicate IDs.
        if old.is_some() {
            crate::cluster_parameters::validate_record(database, collection, new)?;
        }
        if self.bypass_validation || metadata.options.get_str("validationLevel") == Ok("off") {
            return Ok(());
        }
        let Ok(predicate) = metadata.options.get_document("validator") else {
            return Ok(());
        };
        let _scope = metadata.ordering()?.enter();
        let context = crate::expression::Context::with_cluster_time(self.clock.current())
            .with_database(database);
        let validator = Validator::parse(predicate, &context)?;
        if metadata.options.get_str("validationLevel") == Ok("moderate") {
            if let Some(old) = old {
                match validator.check(old) {
                    Ok(()) => {}
                    Err(error) if error.code == 121 => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
        }
        let result = validator.check(new);
        if metadata.options.get_str("validationAction") == Ok("warn") {
            if let Err(error) = result {
                if error.code != 121 {
                    return Err(error);
                }
                eprintln!(
                    "Document validation warning for database {database}: {:?}",
                    error.response()
                );
            }
            Ok(())
        } else {
            result
        }
    }

    pub(crate) fn create_validated_collection(
        &mut self,
        database: &str,
        collection: &str,
        options: &Options,
        context: &crate::expression::Context,
    ) -> Result<()> {
        let information = options.information(None);
        if options.images == Some(true) {
            self.ensure_preimages()?;
        }
        if options.collation.is_some() {
            self.has_collations.store(true, AtomicOrdering::Release);
        }
        if let Some(metadata) = self.metadata(database, collection, false)? {
            if metadata.options == information {
                return Ok(());
            }
            return metadata.creation_conflict(database, collection);
        }
        if let Some(validator) = &options.validator {
            let _scope = crate::collation::Collation::for_read(options.collation.as_ref())?.enter();
            Validator::parse(validator, context)?;
        }
        let mut metadata = self
            .metadata_for_create(database, collection, true, options.series.is_some())?
            .expect("created collection");
        if let Some(version) = options.identifier_version {
            metadata.identifier_version = version;
        }
        metadata.options = information;
        metadata.sequence_keys = !metadata.clustered();
        if metadata.clustered() {
            self.has_clustered.store(true, AtomicOrdering::Release);
            metadata.order = crate::catalog::CatalogOrder::Initial;
        }
        self.inner.put(
            self.table,
            &catalog_key(database, collection)?,
            &metadata.encode()?,
        )?;
        self.journal.created(database, collection, &metadata);
        Ok(())
    }

    pub(super) fn apply_validation_options(
        &self,
        metadata: &mut Collection,
        request: &crate::index_modify::Request,
        context: &crate::expression::Context,
    ) -> Result<bool> {
        if !request.validation.changed() {
            return Ok(false);
        }
        if request.validation.capped.first().is_some() && !metadata.capped() {
            return Err(crate::index_modify::invalid("Collection must be capped."));
        }
        request
            .validation
            .clustered
            .validate_expiration(metadata.clustered())?;
        if let Some(validator) = &request.validation.validator {
            let _scope = metadata.ordering()?.enter();
            Validator::parse(validator, context)
                .map_err(|error| error.with_context("Parsing of collection validator failed"))?;
        }
        let information = request.validation.information(Some(&metadata.options));
        let changed = information != metadata.options;
        metadata.options = information;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(command: &Document) -> Options {
        let mut parsed = Options::default();
        for (field, value) in command {
            parsed.field(field, value, "create").unwrap();
        }
        parsed
    }

    #[test]
    fn validation_options_and_writes_are_atomic_and_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let uuid = {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let context = store.expression_context();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_validated_collection(
                        "validation",
                        "rows",
                        &options(&doc! {"validator":{"key":{"$gte":0}}}),
                        &context,
                    )?;
                    tx.insert("validation", "rows", &doc! {"_id":1,"key":1})?;
                    Ok(())
                })
                .unwrap();
            let invalid = store
                .transaction(&mut worker, |tx| {
                    tx.insert("validation", "rows", &doc! {"_id":2,"key":2})?;
                    tx.insert("validation", "rows", &doc! {"_id":3,"key":-1})
                })
                .unwrap_err();
            assert_eq!(invalid.code, 121);
            store
                .read_transaction(&mut worker, |tx| {
                    assert!(tx.get("validation", "rows", &Bson::Int32(2))?.is_none());
                    assert!(tx.get("validation", "rows", &Bson::Int32(3))?.is_none());
                    Ok(())
                })
                .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.bypass_document_validation(true);
                    tx.insert("validation", "rows", &doc! {"_id":3,"key":-1})
                })
                .unwrap();
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.insert(
                        "validation",
                        "rows",
                        &doc! {"_id":4,"key":-1}
                    ))
                    .unwrap_err()
                    .code,
                121
            );
            store
                .transaction(&mut worker, |tx| {
                    let request = crate::index_modify::Request::parse(
                        &doc! {"collMod":"rows","validationLevel":"moderate","$db":"validation"},
                    )?;
                    tx.modify_collection("validation", "rows", &request)?;
                    let old = tx.get("validation", "rows", &Bson::Int32(3))?.unwrap();
                    tx.find_modify_selected(
                        "validation",
                        "rows",
                        Some(old),
                        Some(crate::update::Applied {
                            log: crate::update::Log::Pipeline,
                            document: doc! {"_id":3,"key":-2},
                            modified: true,
                        }),
                        false,
                        false,
                    )?;
                    Ok(())
                })
                .unwrap();
            let request = crate::index_modify::Request::parse(
                &doc! {"collMod":"rows", "validationLevel":"strict", "validator":{"$unknown":1}, "$db":"validation"},
            )
            .unwrap();
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.modify_collection(
                        "validation",
                        "rows",
                        &request
                    ))
                    .unwrap_err()
                    .code,
                2
            );
            store
                .read_transaction(&mut worker, |tx| {
                    let metadata = tx.metadata("validation", "rows", false)?.unwrap();
                    assert_eq!(metadata.options.get_str("validationLevel"), Ok("moderate"));
                    assert_eq!(metadata.options.get_str("validationAction"), Ok("error"));
                    Ok(metadata.uuid)
                })
                .unwrap()
        };
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let metadata = tx.metadata("validation", "rows", false)?.unwrap();
                assert_eq!(metadata.uuid, uuid);
                assert_eq!(metadata.options.get_str("validationLevel"), Ok("moderate"));
                assert_eq!(
                    tx.get("validation", "rows", &Bson::Int32(3))?
                        .unwrap()
                        .get_i32("key"),
                    Ok(-2)
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert(
                    "validation",
                    "rows",
                    &doc! {"_id":4,"key":-1}
                ))
                .unwrap_err()
                .code,
            121
        );
    }
}
