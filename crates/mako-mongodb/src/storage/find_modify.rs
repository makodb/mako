use super::*;
use crate::find_modify::Applied;

/// Selection and expression evaluation use a read snapshot. Mutation accepts
/// that result only if the collection, record incarnation and stored bytes
/// still match. An empty upsert selection also checks its snapshot position.
pub(crate) struct WriteGuard {
    generation: Option<[u8; 12]>,
    record: Option<RecordRef>,
    bytes: Option<Vec<u8>>,
    position: u64,
}

impl DocumentTransaction<'_> {
    pub(crate) fn write_guard(
        &mut self,
        database: &str,
        collection: &str,
        document: Option<&Document>,
        record: Option<RecordRef>,
    ) -> Result<WriteGuard> {
        let generation = self.collection_generation(database, collection)?;
        let record = match (record, document) {
            (Some(record), _) => Some(record),
            (None, Some(document)) => {
                Some(self.document_reference(database, collection, document)?)
            }
            _ => None,
        };
        let bytes = record
            .as_ref()
            .map(|record| self.inner.get(self.table, &record.key))
            .transpose()?
            .flatten();
        if record.is_some() && bytes.is_none() {
            return Err(Error::new(
                1,
                "InternalError",
                "selected record is missing from its snapshot",
            ));
        }
        Ok(WriteGuard {
            generation,
            record,
            bytes,
            position: self.inner.position().index,
        })
    }

    pub(crate) fn matches_write_guard(
        &mut self,
        database: &str,
        collection: &str,
        guard: &WriteGuard,
    ) -> Result<bool> {
        if self.collection_generation(database, collection)? != guard.generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        let Some(record) = &guard.record else {
            return Ok(self.inner.position().index == guard.position);
        };
        let generation = self
            .inner
            .get(self.table, &record_generation_key(&record.key)?)?;
        if generation.as_deref() != record.generation.as_ref().map(|id| id.as_slice()) {
            return Ok(false);
        }
        Ok(self.inner.get(self.table, &record.key)? == guard.bytes)
    }

    pub(crate) fn evaluate_update(
        &self,
        old: &Document,
        query: &Query,
        update: &Update,
        inserting: bool,
        upsert: bool,
    ) -> Result<crate::update::Applied> {
        update.apply(old, query, inserting, upsert, &self.clock)
    }

    pub(crate) fn update_scanned(
        &mut self,
        database: &str,
        collection: &str,
        record: &RecordRef,
        old: Document,
        new: crate::update::Applied,
    ) -> Result<(Applied, bool)> {
        let metadata = self
            .metadata(database, collection, false)?
            .expect("selected collection");
        let mut indexes_affected = false;
        if new.modified {
            for index in &metadata.indexes {
                let pattern = crate::index_key::Pattern::new(&index.spec)?;
                if pattern.keys(&old)? != pattern.keys(&new.document)? {
                    indexes_affected = true;
                    break;
                }
            }
            let encoded = crate::codec::encode(&new.document)?;
            self.remove_secondary_indexes(&metadata, &old, &record.key)?;
            self.inner.put(self.table, &record.key, &encoded)?;
            self.insert_secondary_indexes(
                database,
                collection,
                &metadata,
                &new.document,
                &record.key,
            )?;
        }
        Ok((
            Applied {
                image: None,
                matched: true,
                inserted: None,
                modified: new.modified,
            },
            indexes_affected,
        ))
    }

    pub(crate) fn find_modify_selected(
        &mut self,
        database: &str,
        collection: &str,
        selected: Option<Document>,
        change: Option<crate::update::Applied>,
        upsert: bool,
        return_new: bool,
    ) -> Result<Applied> {
        if let Some(old) = selected {
            let metadata = self
                .metadata(database, collection, false)?
                .expect("selected collection");
            let id = old.get("_id").expect("stored identifier");
            let (key, existing) = self.locate(&metadata.id, &encode_id(id)?)?;
            if existing.is_none() {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "selected record disappeared within a command transaction",
                ));
            }
            let mut modified = false;
            let image = if let Some(new) = change {
                if new.modified {
                    modified = true;
                    let encoded = crate::codec::encode(&new.document)?;
                    self.remove_secondary_indexes(&metadata, &old, &key)?;
                    self.inner.put(self.table, &key, &encoded)?;
                    self.insert_secondary_indexes(
                        database,
                        collection,
                        &metadata,
                        &new.document,
                        &key,
                    )?;
                }
                if return_new {
                    new.document
                } else {
                    old
                }
            } else {
                self.erase_record(&metadata, &old, &key)?;
                old
            };
            return Ok(Applied {
                image: Some(image),
                matched: true,
                inserted: None,
                modified,
            });
        }
        if upsert {
            let document = change.expect("upsert requires prepared update");
            let id = self.insert(database, collection, &document.document)?;
            let image = return_new.then(|| {
                let mut image = doc! {"_id": id.clone()};
                image.extend(document.document);
                image
            });
            return Ok(Applied {
                image,
                matched: false,
                inserted: Some(id),
                modified: false,
            });
        }
        Ok(Applied {
            image: None,
            matched: false,
            inserted: None,
            modified: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_write_guards_distinguish_unrelated_changes_values_and_incarnations() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let original = doc! {"_id": 1, "n": 0};
        store
            .transaction(&mut worker, |tx| tx.insert("writes", "rows", &original))
            .unwrap();
        let (selected, empty) = store
            .read_transaction(&mut worker, |tx| {
                Ok((
                    tx.write_guard("writes", "rows", Some(&original), None)?,
                    tx.write_guard("writes", "rows", None, None)?,
                ))
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("other", "rows", &doc! {"_id": 9})
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.matches_write_guard("writes", "rows", &selected)?);
                assert!(!tx.matches_write_guard("writes", "rows", &empty)?);
                let update = Update::parse(&Bson::Document(doc! {"$inc": {"n": 1}}), false, &[])?;
                tx.update_next(
                    "writes",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id": 1})?,
                    &update,
                    false,
                )?;
                Ok(())
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("writes", "rows", &selected))
            .unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.delete("writes", "rows", &1.into())?;
                tx.insert("writes", "rows", &original)?;
                Ok(())
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("writes", "rows", &selected))
            .unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.drop_collection("writes", "rows")?;
                tx.create_collection("writes", "rows")
            })
            .unwrap();
        let error = store
            .transaction(&mut worker, |tx| {
                tx.matches_write_guard("writes", "rows", &selected)
            })
            .unwrap_err();
        assert_eq!(error.code, 175);
    }
}
