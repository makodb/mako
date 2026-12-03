use super::*;
use crate::find_modify::Applied;

impl DocumentTransaction<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_scanned(
        &mut self,
        database: &str,
        collection: &str,
        record: &RecordRef,
        old: Document,
        query: &Query,
        update: &Update,
        upsert: bool,
    ) -> Result<(Applied, bool)> {
        let metadata = self
            .metadata(database, collection, false)?
            .expect("selected collection");
        let new = update.apply(&old, query, false, upsert, &self.clock)?;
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

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn find_modify_selected(
        &mut self,
        database: &str,
        collection: &str,
        selected: Option<Document>,
        query: &Query,
        update: Option<&Update>,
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
            let image = if let Some(update) = update {
                let new = update.apply(&old, query, false, upsert, &self.clock)?;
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
            let update = update.expect("upsert requires update");
            let seed = update.seed(query)?;
            let document = update.apply(&seed, query, true, true, &self.clock)?;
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
