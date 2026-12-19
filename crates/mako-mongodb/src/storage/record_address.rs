//! Collection-local insertion addresses are independent of the global
//! incarnation used for index locators. Legacy catalogs retain _id keys.
use super::*;

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid document record address")
}

pub(super) fn identifier_key(
    transaction: &mut Transaction<'_>,
    table: u64,
    metadata: &Collection,
    id: &Bson,
) -> Result<Option<Vec<u8>>> {
    let snapshot = transaction.has_read_snapshot();
    let mut tree = Tree::primary(transaction, table, metadata, snapshot)?;
    let bounds = crate::index_bounds::Bounds::point(tree.identifier_key(id)?);
    // Point lookup only needs the stored reference. Reconstructing an index
    // result key here would reject valid deeply nested identifier aliases.
    let mut found = None;
    tree.visit_record_references(&bounds, false, |key| {
        found = Some(key);
        Ok(false)
    })?;
    let Some(key) = found else {
        return Ok(None);
    };
    if key.len() != 25 || !key.starts_with(&document_key(&metadata.id, &[])) {
        return Err(invalid());
    }
    Ok(Some(key))
}

pub(super) fn counter_key(id: &[u8; 12]) -> Vec<u8> {
    let mut key = identifier_index::prefix(CAPPED_USAGE_KIND, id);
    key.push(b'R');
    key
}

impl DocumentTransaction<'_> {
    pub(crate) fn sequenced_collection(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<bool> {
        Ok(self
            .metadata(database, collection, false)?
            .is_some_and(|metadata| metadata.sequenced()))
    }

    /// Natural writes can yield between batches. Bound them to the initial
    /// high water mark so delete/reinsert cannot make the same row eligible
    /// a second time or keep extending the end of a multi-write.
    pub(crate) fn natural_write_end(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<Vec<u8>>> {
        match self.metadata(database, collection, false)? {
            Some(metadata) => self.sequence_end(&metadata),
            None => Ok(None),
        }
    }

    pub(super) fn sequence_end(&mut self, metadata: &Collection) -> Result<Option<Vec<u8>>> {
        if !metadata.sequenced() {
            return Ok(None);
        }
        let key = counter_key(&metadata.id);
        let bytes = if self.inner.has_read_snapshot() {
            self.inner.get_read_only(self.table, &key)?
        } else {
            self.inner.get(self.table, &key)?
        };
        let last: [u8; 12] = match bytes {
            Some(bytes) => bytes.try_into().map_err(|_| invalid())?,
            None if !metadata.sequence_keys => return Ok(None),
            None => [0; 12],
        };
        Ok(Some(document_key(&metadata.id, &last)))
    }

    /// Keep a collection-local RecordId for natural scans. The generation
    /// stored alongside the document remains the global incarnation used
    /// by indexes. Legacy and converted records used the global sequence as
    /// their address, so start above all existing keys in that case.
    pub(super) fn next_address(&mut self, id: &[u8; 12], generation: [u8; 12]) -> Result<Vec<u8>> {
        let counter = counter_key(id);
        let sequence = match self.inner.get(self.table, &counter)? {
            Some(bytes) => {
                let last: [u8; 12] = bytes.try_into().map_err(|_| invalid())?;
                super::record_sequence::successor(last)?
            }
            None if self.capped_usage(id)?.count != 0 => generation,
            None => super::record_sequence::successor([0; 12])?,
        };
        self.inner.put(self.table, &counter, &sequence)?;
        Ok(document_key(id, &sequence))
    }

    /// The collection counter, unlike the internal record generation, also
    /// advances for reservations abandoned by a failed client insert.
    pub(super) fn skip_addresses(&mut self, metadata: &Collection, count: usize) -> Result<()> {
        if !metadata.sequence_keys {
            return Ok(());
        }
        let key = counter_key(&metadata.id);
        let mut next = match self.inner.get(self.table, &key)? {
            Some(bytes) => bytes.try_into().map_err(|_| invalid())?,
            None => [0; 12],
        };
        for _ in 0..count {
            next = super::record_sequence::successor(next)?;
        }
        self.inner.put(self.table, &key, &next)?;
        Ok(())
    }

    pub(super) fn key_for_insert(
        &mut self,
        metadata: &Collection,
        id: &Bson,
    ) -> Result<Option<(Vec<u8>, [u8; 12])>> {
        if metadata.sequenced() {
            if identifier_key(&mut self.inner, self.table, metadata, id)?.is_some() {
                return Ok(None);
            }
            let generation = self.allocate_record_id()?;
            return Ok(Some((
                self.next_address(&metadata.id, generation)?,
                generation,
            )));
        }
        let (key, existing) = self.locate(&metadata.id, &encode_id(id)?)?;
        if existing.is_some() {
            return Ok(None);
        }
        Ok(Some((key, self.allocate_record_id()?)))
    }

    pub(super) fn lookup_record(
        &mut self,
        metadata: &Collection,
        id: &Bson,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        if metadata.sequenced() {
            let Some(key) = identifier_key(&mut self.inner, self.table, metadata, id)? else {
                return Ok(None);
            };
            let bytes = if self.inner.has_read_snapshot() {
                self.inner.get_read_only(self.table, &key)?
            } else {
                self.inner.get(self.table, &key)?
            }
            .ok_or_else(invalid)?;
            return Ok(Some((key, bytes)));
        }
        let (key, value) = self.locate(&metadata.id, &encode_id(id)?)?;
        Ok(value.map(|bytes| (key, bytes)))
    }

    pub(super) fn key_for_record(&mut self, metadata: &Collection, id: &Bson) -> Result<Vec<u8>> {
        if metadata.sequenced() {
            identifier_key(&mut self.inner, self.table, metadata, id)?.ok_or_else(invalid)
        } else {
            Ok(self.locate(&metadata.id, &encode_id(id)?)?.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positions(tx: &mut DocumentTransaction<'_>, collection: &str) -> Result<Vec<(i32, u64)>> {
        let meta = tx.metadata("address", collection, false)?.unwrap();
        assert!(meta.sequenced());
        let rows = tx.scan("address", collection, None, 100)?;
        rows.into_iter()
            .map(|(key, row)| {
                let id = row.get_i32("_id").unwrap();
                assert_eq!(tx.key_for_record(&meta, &(id as i64).into())?, key);
                Ok((id, u64::from_be_bytes(key[17..].try_into().unwrap())))
            })
            .collect()
    }

    #[test]
    fn collection_local_addresses_survive_rename_rollback_and_restart() {
        let home = tempfile::tempdir().unwrap();
        {
            let store = Store::open(home.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for id in [91, 2, -7] {
                        for c in ["first", "other"] {
                            tx.insert("address", c, &doc! {"_id":id})?;
                        }
                    }
                    assert_eq!(positions(tx, "other")?, vec![(91, 1), (2, 2), (-7, 3)]);
                    tx.rename_collection(("address", "first"), ("address", "renamed"), false)?;
                    Ok(())
                })
                .unwrap();
            let aborted: Result<()> = store.transaction(&mut worker, |tx| {
                tx.delete("address", "renamed", &2.into())?;
                tx.insert("address", "renamed", &doc! {"_id":10})?;
                Err(Error::bad_value("abort address allocation"))
            });
            assert_eq!(aborted.unwrap_err().code, 2);
        }
        let store = Store::open(home.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(positions(tx, "renamed")?, vec![(91, 1), (2, 2), (-7, 3)]);
                assert!(tx.delete("address", "renamed", &2.into())?);
                tx.insert("address", "renamed", &doc! {"_id":2})?;
                assert_eq!(positions(tx, "renamed")?, vec![(91, 1), (-7, 3), (2, 4)]);
                tx.drop_collection("address", "renamed")?;
                tx.insert("address", "renamed", &doc! {"_id":2})?;
                assert_eq!(positions(tx, "renamed")?, vec![(2, 1)]);
                Ok(())
            })
            .unwrap();
    }
}
