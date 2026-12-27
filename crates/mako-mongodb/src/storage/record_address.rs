//! Collection-local insertion addresses are independent of the global
//! incarnation used for index locators. Legacy catalogs retain _id keys.
use super::*;

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid document record address")
}

/// Older catalogs used an equality-only encoding. A clustered record is
/// addressed in the collection's physical order, even when the command
/// overrides its collation.
pub(super) fn address(metadata: &Collection, id: &Bson) -> Result<Vec<u8>> {
    if metadata.clustered() {
        let _scope = metadata.ordering()?.enter();
        crate::collation::key(id)
    } else {
        encode_id(id)
    }
}

/// All secondary keys retain the fixed incarnation at the end for
/// deduplication. Clustered records sort by the physical _id before that
/// incarnation. Keep the locator itself fixed width in both directions.
pub(super) fn order_locator(
    metadata: &Collection,
    record: &[u8],
    document: &Document,
    locator: &mut Vec<u8>,
) -> Result<()> {
    if metadata.clustered() {
        let key = record.get(13..).ok_or_else(invalid)?;
        if key.starts_with(OVERFLOW_TAG) {
            locator.extend(address(metadata, document.get("_id").ok_or_else(invalid)?)?);
        } else {
            locator.extend(key);
        }
    }
    Ok(())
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
    // The first five bytes of an overflow address are reserved. The
    // presence probe is in the same snapshot as the scan and therefore
    // also reflects committed deletes and collection replacement.
    pub(super) fn overflow_order(
        &mut self,
        metadata: &Collection,
        after: Option<&[u8]>,
    ) -> Result<bool> {
        if !metadata.clustered() {
            return Ok(false);
        }
        if after.is_some_and(|key| key.len() > MAX_KEY_BYTES) {
            return Ok(true);
        }
        let start = document_key(&metadata.id, OVERFLOW_TAG);
        let end = prefix_successor(&start);
        if !self.inner.has_read_snapshot() {
            return Ok(!self
                .inner
                .scan(self.table, &start, Some(&end), 1)?
                .is_empty());
        }
        let mut present = false;
        self.inner
            .visit_read_only(self.table, &start, Some(&end), false, |_, _| {
                present = true;
                false
            })?;
        Ok(present)
    }

    // Expose the same collection prefix and full logical continuation
    // for inline and overflow rows. A cursor can cross the first insertion
    // or last removal of an overflow row between two read transactions.
    pub(super) fn visit_overflow(
        &mut self,
        metadata: &Collection,
        after: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        let prefix = document_key(&metadata.id, &[]);
        let after = after
            .map(|key| {
                key.strip_prefix(prefix.as_slice()).ok_or_else(|| {
                    Error::bad_value("cursor continuation belongs to another collection")
                })
            })
            .transpose()?;
        let read = self.inner.has_read_snapshot();
        Tree::primary(&mut self.inner, self.table, metadata, read)?.visit_clustered(
            after,
            reverse,
            |id, raw| visitor(&document_key(&metadata.id, id), raw),
        )
    }

    pub(super) fn visit_natural(
        &mut self,
        metadata: &Collection,
        after: Option<&[u8]>,
        reverse: bool,
        visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        if self.overflow_order(metadata, after)? {
            return self.visit_overflow(metadata, after, reverse, visitor);
        }
        let (start, end) = scan_direction_range(&metadata.id, after, reverse)?;
        self.inner
            .visit_read_only(self.table, &start, Some(&end), reverse, visitor)?;
        Ok(())
    }

    pub(crate) fn natural_reference(
        &mut self,
        database: &str,
        collection: &str,
        key: Vec<u8>,
        document: &Document,
    ) -> Result<RecordRef> {
        if key.len() > MAX_KEY_BYTES {
            self.document_reference(database, collection, document)
        } else {
            self.record_reference(key)
        }
    }

    pub(crate) fn record_layout(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<(bool, bool)> {
        Ok(self
            .metadata(database, collection, false)?
            .map(|metadata| (metadata.sequenced(), metadata.clustered()))
            .unwrap_or_default())
    }

    // Only derive a new matcher for a selected primary or natural scan.
    // Preserve the original query for diagnostics and index selection.
    pub(crate) fn clustered_predicate(
        &mut self,
        database: &str,
        collection: &str,
        query: &Query,
    ) -> Result<Option<Query>> {
        if !self.has_clustered.load(AtomicOrdering::Acquire)
            || !query.needs_record_comparison()
            || !self.record_layout(database, collection)?.1
        {
            return Ok(None);
        }
        let mut bound = query.clone();
        bound.bind_record_comparisons()?;
        Ok(Some(bound))
    }

    pub(crate) fn clustered_hint(
        &mut self,
        database: &str,
        collection: &str,
        hint: &crate::hint::Hint,
    ) -> Result<Option<Box<crate::hint::Hint>>> {
        use crate::hint::Hint;
        let Hint::Index(Bson::String(name)) = hint else {
            return Ok(None);
        };
        if !self.has_clustered.load(AtomicOrdering::Acquire) {
            return Ok(None);
        }
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(None);
        };
        let Ok(spec) = metadata.options.get_document("clusteredIndex") else {
            return Ok(None);
        };
        let primary = spec.get_str("name").expect("validated clustered index");
        Ok(if primary == "_id_" {
            None
        } else if name == primary {
            Some(Box::new(Hint::Index("_id_".into())))
        } else if name == "_id_" {
            Some(Box::new(Hint::MissingIdentifier))
        } else {
            None
        })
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
        appending: bool,
    ) -> Result<Option<(Vec<u8>, [u8; 12])>> {
        if metadata.sequenced() {
            if !appending && identifier_key(&mut self.inner, self.table, metadata, id)?.is_some() {
                return Ok(None);
            }
            let generation = self.allocate_record_id()?;
            return Ok(Some((
                self.next_address(&metadata.id, generation)?,
                generation,
            )));
        }
        let address = address(metadata, id)?;
        if metadata.clustered() && address.len() > MAX_KEY_BYTES - 13 {
            let _scope = metadata.ordering()?.enter();
            crate::clustered::record_id::encode(&crate::collation::comparison_value(id)?)?;
        }
        let (key, existing) = self.locate(metadata, &address)?;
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
        let (key, value) = self.locate(metadata, &address(metadata, id)?)?;
        Ok(value.map(|bytes| (key, bytes)))
    }

    pub(super) fn key_for_record(&mut self, metadata: &Collection, id: &Bson) -> Result<Vec<u8>> {
        if metadata.sequenced() {
            identifier_key(&mut self.inner, self.table, metadata, id)?.ok_or_else(invalid)
        } else {
            Ok(self.locate(metadata, &address(metadata, id)?)?.0)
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
    fn clustered_overflow_keeps_natural_order_across_reopen_and_cursor_yields() {
        use crate::document::{Context, Engine};
        let home = tempfile::tempdir().unwrap();
        let huge = "m".repeat(MAX_KEY_BYTES + 10);
        let run = |cx: &mut Context, mut cmd: Document| {
            cmd.insert("$db", "overflow");
            let reply = cx.execute(&cmd, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{:?}", reply.get("errmsg"));
            assert!(
                !reply.contains_key("writeErrors"),
                "{:?}",
                reply.get("writeErrors").map(|_| "write error")
            );
            reply
        };
        let page = |reply: &Document, field| {
            let cursor = reply.get_document("cursor").unwrap();
            let tags = cursor
                .get_array(field)
                .unwrap()
                .iter()
                .map(|v| v.as_document().unwrap().get_i32("tag").unwrap())
                .collect::<Vec<_>>();
            (tags, cursor.get_i64("id").unwrap())
        };
        {
            let store = Store::open(home.path()).unwrap();
            let mut cx = Context::new(Engine::new(store.clone())).unwrap();
            run(
                &mut cx,
                doc! {"create":"rows","clusteredIndex":{"key":{"_id":1},"unique":true}},
            );
            run(
                &mut cx,
                doc! {"insert":"rows","documents":[{"_id":"z","k":1,"tag":3},{"_id":"a","k":1,"tag":1}]},
            );
            let result = run(
                &mut cx,
                doc! {"find":"rows","batchSize":1,"hint":{"$natural":1}},
            );
            let (tags, id) = page(&result, "firstBatch");
            assert_eq!(tags, [1]);
            run(
                &mut cx,
                doc! {"insert":"rows","documents":[{"_id":huge.clone(),"k":1,"tag":2}]},
            );
            let result = run(
                &mut cx,
                doc! {"getMore":id,"collection":"rows","batchSize":2,"$db":"overflow"},
            );
            assert_eq!(page(&result, "nextBatch").0, [2, 3]);
            run(
                &mut cx,
                doc! {"createIndexes":"rows","indexes":[{"key":{"k":1},"name":"k_1"}]},
            );
            drop(cx);
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    let first = tx.scan_batch("overflow", "rows", None, 2)?;
                    assert_eq!(first.rows.len(), 2);
                    assert!(first.has_more);
                    let key = &first.rows[1].0;
                    assert!(key.len() > MAX_KEY_BYTES);
                    let last = tx.scan("overflow", "rows", Some(key), 1)?;
                    assert_eq!(last[0].1.get_i32("tag"), Ok(3));
                    Ok(())
                })
                .unwrap();
        }
        let store = Store::open(home.path()).unwrap();
        let mut cx = Context::new(Engine::new(store)).unwrap();
        for (hint, tags) in [
            (doc! {"$natural":-1}, [3, 2, 1]),
            (doc! {"k":1}, [1, 2, 3]),
            (doc! {"_id":1}, [1, 2, 3]),
        ] {
            let reply = run(
                &mut cx,
                doc! {"find":"rows","hint":hint,"projection":{"_id":0,"tag":1}},
            );
            assert_eq!(page(&reply, "firstBatch").0, tags);
        }
        let reply = run(
            &mut cx,
            doc! {"update":"rows","updates":[{"q":{"tag":2},"hint":{"$natural":1},"u":{"$inc":{"tag":3}}}]},
        );
        assert_eq!(reply.get_i32("n"), Ok(1));
        let valid = run(&mut cx, doc! {"validate":"rows"});
        assert_eq!(valid.get_bool("valid"), Ok(true));
        run(&mut cx, doc! {"convertToCapped":"rows","size":2000000});
        let result = run(
            &mut cx,
            doc! {"find":"rows","batchSize":2,"projection":{"_id":0,"tag":1}},
        );
        let (tags, id) = page(&result, "firstBatch");
        assert_eq!(tags, [1, 5]);
        let deleted = run(
            &mut cx,
            doc! {"delete":"rows","deletes":[{"q":{"tag":5},"limit":1,"hint":{"$natural":1}}]},
        );
        assert_eq!(deleted.get_i32("n"), Ok(1));
        let next = run(&mut cx, doc! {"getMore":id,"collection":"rows"});
        assert_eq!(page(&next, "nextBatch").0, [3]);
        let valid = run(&mut cx, doc! {"validate":"rows"});
        assert_eq!(valid.get_bool("valid"), Ok(true));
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
