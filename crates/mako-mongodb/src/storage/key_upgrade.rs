//! Upgrade cached index keys before opening the store to command workers.
use super::*;

impl Store {
    pub(super) fn upgrade_ordered_keys(&self) -> Result<()> {
        let mut worker = self.attach_worker()?;
        let mut start = vec![0];
        loop {
            let next = self.transaction(&mut worker, |tx| {
                let Some((key, value)) = tx.inner.scan(tx.table, &start, Some(&[1]), 1)?.pop()
                else {
                    return Ok(None);
                };
                let metadata = Collection::decode(&value)?;
                let split =
                    key[1..].iter().position(|byte| *byte == 0).ok_or_else(|| {
                        Error::new(1, "InternalError", "invalid catalog namespace")
                    })? + 1;
                let database = std::str::from_utf8(&key[1..split])
                    .map_err(|_| Error::new(1, "InternalError", "invalid catalog database"))?;
                let active = metadata.database_epoch == tx.database_epoch(database)?;
                Ok(Some((key, active.then_some(metadata))))
            })?;
            let Some((key, metadata)) = next else { break };
            start = exclusive_after(&key);
            let Some(metadata) = metadata else { continue };
            while !self.transaction(&mut worker, |tx| {
                Tree::new(&mut tx.inner, tx.table, metadata.identifier, false).upgrade_keys_batch()
            })? {}
            for index in metadata.indexes {
                while !self.transaction(&mut worker, |tx| {
                    Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?
                        .upgrade_keys_batch()
                })? {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{spec::BinarySubtype, Binary};

    fn contents(store: &Store, worker: &mut Worker) -> Vec<(Vec<u8>, Vec<u8>)> {
        store
            .transaction(worker, |tx| {
                tx.inner
                    .scan(tx.table, &[], None, 10000)
                    .map_err(Into::into)
            })
            .unwrap()
    }

    #[test]
    fn old_binary_key_upgrade_resumes_atomically_without_changing_tree_or_records() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for number in 0..12u8 {
            let value = Bson::Binary(Binary {
                subtype: BinarySubtype::BinaryOld,
                bytes: vec![number; number as usize],
            });
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("upgrade", "rows", &doc! {"_id":value.clone(),"v":value})
                })
                .unwrap();
        }
        let spec =
            crate::index_spec::normalize(&doc! {"name":"v","key":{"v":1},"unique":true}).unwrap();
        store
            .create_indexes(&mut worker, "upgrade", "rows", &[spec])
            .unwrap();
        let namespaces = store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("upgrade", "rows", false)?.unwrap();
                Ok([metadata.id, metadata.indexes[0].id])
            })
            .unwrap();
        let original = contents(&store, &mut worker);
        store
            .transaction(&mut worker, |tx| {
                for namespace in namespaces {
                    let root_key =
                        identifier_index::prefix(identifier_index::NODE_KIND, &namespace);
                    let mut root = tx.inner.get(tx.table, &root_key)?.unwrap();
                    assert_eq!(root[0], 2);
                    root[0] = 1;
                    tx.inner.put(tx.table, &root_key, &root)?;
                    let prefix = identifier_index::prefix(identifier_index::ENTRY_KIND, &namespace);
                    for (key, mut bytes) in original
                        .iter()
                        .filter(|(key, _)| key.starts_with(&prefix))
                        .cloned()
                    {
                        let offset = if bytes[0] & 2 != 0 { 9 } else { 5 };
                        let length = u32::from_le_bytes(bytes[1..5].try_into().unwrap());
                        assert_eq!(bytes[offset], 32);
                        assert_eq!(bytes[offset + 5], 2);
                        // The old format stored the outer length and subtype but
                        // omitted the canonical inner length from the key bytes.
                        bytes.drain(offset + 6..offset + 10);
                        bytes[1..5].copy_from_slice(&(length - 4).to_le_bytes());
                        tx.inner.put(tx.table, &key, &bytes)?;
                    }
                }
                Ok(())
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| Tree::new(
                &mut tx.inner,
                tx.table,
                namespaces[0],
                false
            )
            .upgrade_keys_batch())
            .unwrap());
        let interrupted = contents(&store, &mut worker);
        assert_ne!(interrupted, original);
        let failure: Result<()> =
            store.transaction(&mut worker, |tx| {
                assert!(!Tree::new(&mut tx.inner, tx.table, namespaces[0], false)
                    .upgrade_keys_batch()?);
                Err(Error::bad_value("abort migration batch"))
            });
        assert!(failure.is_err());
        assert_eq!(contents(&store, &mut worker), interrupted);
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(contents(&store, &mut worker), original);
        // A second reopen performs no data or metadata changes.
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(contents(&store, &mut worker), original);
    }
}
