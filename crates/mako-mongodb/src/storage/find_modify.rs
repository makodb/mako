use super::*;
use crate::find_modify::Applied;

/// Selection and expression evaluation use a read snapshot. Mutation accepts
/// that result only if the collection, record incarnation and stored bytes
/// still match. An empty upsert selection checks the collection's document
/// revision, so unrelated writes and namespace cleanup cannot starve it.
pub(crate) struct WriteGuard {
    generation: Option<[u8; 12]>,
    record: Option<RecordRef>,
    bytes: Option<Vec<u8>>,
    revision: Option<u64>,
}

impl DocumentTransaction<'_> {
    fn collection_revision(&mut self, id: &[u8; 12]) -> Result<Option<u64>> {
        self.inner
            .get(
                self.table,
                &identifier_index::prefix(COLLECTION_REVISION_KIND, id),
            )?
            .map(|bytes| {
                bytes
                    .as_slice()
                    .try_into()
                    .map(u64::from_le_bytes)
                    .map_err(|_| Error::new(1, "InternalError", "invalid collection revision"))
            })
            .transpose()
    }

    /// The native position is monotonic across commits and reopen. All changes
    /// to this collection in one transaction share a stamp and commit with it.
    /// Old stores have no stamp until their first document mutation.
    pub(super) fn touch_collection(&mut self, id: &[u8; 12]) -> Result<()> {
        self.inner.put(
            self.table,
            &identifier_index::prefix(COLLECTION_REVISION_KIND, id),
            &self.inner.position().index.to_le_bytes(),
        )?;
        Ok(())
    }

    pub(crate) fn write_guard(
        &mut self,
        database: &str,
        collection: &str,
        document: Option<&Document>,
        record: Option<RecordRef>,
    ) -> Result<WriteGuard> {
        let metadata = self.metadata(database, collection, false)?;
        let generation = metadata.as_ref().map(|metadata| metadata.generation);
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
        let revision = if record.is_none() {
            metadata
                .as_ref()
                .map(|metadata| self.collection_revision(&metadata.id))
                .transpose()?
                .flatten()
        } else {
            None
        };
        Ok(WriteGuard {
            generation,
            record,
            bytes,
            revision,
        })
    }

    pub(crate) fn matches_write_guard(
        &mut self,
        database: &str,
        collection: &str,
        guard: &WriteGuard,
    ) -> Result<bool> {
        let metadata = self.metadata(database, collection, false)?;
        if metadata.as_ref().map(|metadata| metadata.generation) != guard.generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        let Some(record) = &guard.record else {
            let revision = metadata
                .as_ref()
                .map(|metadata| self.collection_revision(&metadata.id))
                .transpose()?
                .flatten();
            return Ok(revision == guard.revision);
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
        self.writable_record(database, collection, &old)?;
        // Statement collation belongs to selection and update expressions.
        // Index membership and collection validation use their own rules.
        let _storage = crate::collation::Collation::default().enter();
        let metadata = self
            .metadata(database, collection, false)?
            .expect("selected collection");
        let mut indexes_affected = false;
        if new.modified {
            self.validate_document(database, collection, &metadata, Some(&old), &new.document)?;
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
            self.touch_collection(&metadata.id)?;
            self.index_record(
                database,
                collection,
                &metadata,
                &new.document,
                &record.key,
                Some(&old),
            )?;
            self.journal
                .update(database, collection, &metadata, &old, &new)?;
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
        let _storage = crate::collation::Collation::default().enter();
        if let Some(old) = selected {
            self.writable_record(database, collection, &old)?;
            let metadata = self
                .metadata(database, collection, false)?
                .expect("selected collection");
            let id = old.get("_id").expect("stored identifier");
            let Some((key, _)) = self.lookup_record(&metadata, id)? else {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "selected record disappeared within a command transaction",
                ));
            };
            let mut modified = false;
            let image = if let Some(new) = change {
                if new.modified {
                    self.validate_document(
                        database,
                        collection,
                        &metadata,
                        Some(&old),
                        &new.document,
                    )?;
                    modified = true;
                    let encoded = crate::codec::encode(&new.document)?;
                    self.remove_secondary_indexes(&metadata, &old, &key)?;
                    self.inner.put(self.table, &key, &encoded)?;
                    self.touch_collection(&metadata.id)?;
                    self.index_record(
                        database,
                        collection,
                        &metadata,
                        &new.document,
                        &key,
                        Some(&old),
                    )?;
                    self.journal
                        .update(database, collection, &metadata, &old, &new)?;
                }
                if return_new {
                    new.document
                } else {
                    old
                }
            } else {
                self.erase_record(database, collection, &metadata, &old, &key)?;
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
    fn empty_guards_ignore_unrelated_cleanup_and_rollback_but_detect_aba() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("target", "rows", &doc! {"_id":1})
            })
            .unwrap();
        let guard = store
            .read_transaction(&mut worker, |tx| {
                tx.write_guard("target", "rows", None, None)
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("other", "rows", &doc! {"_id":2})?;
                tx.drop_collection("other", "rows")?;
                Ok(())
            })
            .unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        assert!(store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &guard))
            .unwrap());
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.insert("target", "rows", &doc! {"_id":2})?;
            Err(Error::bad_value("abort staged insertion"))
        });
        assert_eq!(aborted.unwrap_err().code, 2);
        assert!(store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &guard))
            .unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.insert("target", "rows", &doc! {"_id":2})
            })
            .unwrap();
        let inserted = store
            .read_transaction(&mut worker, |tx| {
                tx.write_guard("target", "rows", None, None)
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &guard))
            .unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.delete("target", "rows", &Bson::Int32(2))
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &inserted))
            .unwrap());
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &guard))
            .unwrap());
    }

    #[test]
    fn legacy_revision_absence_and_committed_stamps_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("target", "rows", &doc! {"_id":1})?;
                let id = tx.collection("target", "rows", false)?.unwrap();
                tx.inner.delete(
                    tx.table,
                    &identifier_index::prefix(COLLECTION_REVISION_KIND, &id),
                )?;
                Ok(())
            })
            .unwrap();
        let legacy = store
            .read_transaction(&mut worker, |tx| {
                tx.write_guard("target", "rows", None, None)
            })
            .unwrap();
        assert_eq!(legacy.revision, None);
        store
            .transaction(&mut worker, |tx| {
                tx.insert("other", "rows", &doc! {"_id":1})
            })
            .unwrap();
        assert!(store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("target", "rows", &legacy))
            .unwrap());
        store
            .transaction(&mut worker, |tx| {
                tx.insert("target", "rows", &doc! {"_id":2})
            })
            .unwrap();
        let current = store
            .read_transaction(&mut worker, |tx| {
                tx.write_guard("target", "rows", None, None)
            })
            .unwrap();
        assert!(current.revision.is_some());
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.matches_write_guard("target", "rows", &current)?);
                assert!(!tx.matches_write_guard("target", "rows", &legacy)?);
                Ok(())
            })
            .unwrap();
    }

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
                assert!(tx.matches_write_guard("writes", "rows", &empty)?);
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
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .matches_write_guard("writes", "rows", &empty))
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
