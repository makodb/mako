//! Local, durable document storage using Mako's native STO/RocksDB engine.
//! The initial adapter serializes command transactions; distributed admission
//! and concurrent certification are tracked separately in the project plan.
use crate::{
    error::{Error, Result},
    key::{encode_id, validate_id},
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, Document};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, Mutex};
use sto_rocksdb::{Command, Database, Position, RequestId, Transaction, Worker, MAX_KEY_BYTES};

const TABLE: &str = "mako.mongodb.v1";
const LOCAL_CLIENT: u64 = 0x4d4f4e474f303031;

pub struct Store {
    database: Arc<Database>,
    table: u64,
    gate: Mutex<()>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        let database = Database::open(path, 1, true)?;
        if database.lookup_table(TABLE)?.is_none() {
            let index = next_index(&database)?;
            let command = Command::create_table(1, request(index), TABLE.to_owned())?.encode()?;
            database.apply(Position { index, term: 1 }, &command)?;
        }
        let table = database
            .lookup_table(TABLE)?
            .ok_or_else(|| Error::new(1, "InternalError", "missing document storage table"))?
            .id;
        Ok(Arc::new(Self {
            database,
            table,
            gate: Mutex::new(()),
        }))
    }

    pub fn attach_worker(&self) -> Result<Worker> {
        self.database.attach_worker().map_err(Into::into)
    }

    pub fn transaction<T>(
        &self,
        worker: &mut Worker,
        operation: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "document store is poisoned"))?;
        let index = next_index(&self.database)?;
        let mut transaction = DocumentTransaction {
            inner: worker.begin()?,
            table: self.table,
        };
        let result = match operation(&mut transaction) {
            Ok(result) => result,
            Err(error) => {
                transaction.inner.rollback();
                return Err(error);
            }
        };
        let mut prepared = transaction.inner.prepare(request(index))?;
        prepared.certify()?;
        if prepared.is_read_only() {
            prepared.complete_read_only()?;
        } else {
            let bytes = prepared.take_bytes()?;
            prepared.mark_submitted()?;
            prepared.mark_committed()?;
            if let Err(error) = self.database.apply(Position { index, term: 1 }, &bytes) {
                let _ = prepared.mark_apply_failed();
                return Err(error.into());
            }
            prepared.complete_applied()?;
        }
        Ok(result)
    }
}

fn next_index(database: &Database) -> Result<u64> {
    database
        .applied()?
        .index
        .checked_add(1)
        .ok_or_else(|| Error::new(1, "InternalError", "storage position exhausted"))
}

fn request(index: u64) -> RequestId {
    RequestId {
        client: LOCAL_CLIENT,
        sequence: index,
    }
}

pub struct DocumentTransaction<'worker> {
    inner: Transaction<'worker>,
    table: u64,
}

pub struct ScanBatch {
    pub rows: Vec<(Vec<u8>, Document)>,
    pub has_more: bool,
}

impl DocumentTransaction<'_> {
    pub fn create_collection(&mut self, database: &str, collection: &str) -> Result<()> {
        let key = catalog_key(database, collection)?;
        if self.inner.exists(self.table, &key)? {
            return Err(Error::new(
                48,
                "NamespaceExists",
                format!("namespace {database}.{collection} already exists"),
            ));
        }
        self.inner
            .insert(self.table, &key, &ObjectId::new().bytes())?;
        Ok(())
    }

    fn collection(
        &mut self,
        database: &str,
        collection: &str,
        create: bool,
    ) -> Result<Option<[u8; 12]>> {
        let key = catalog_key(database, collection)?;
        if let Some(value) = self.inner.get(self.table, &key)? {
            return value
                .try_into()
                .map(Some)
                .map_err(|_| Error::new(1, "InternalError", "invalid collection identifier"));
        }
        if create {
            let id = ObjectId::new().bytes();
            self.inner.insert(self.table, &key, &id)?;
            Ok(Some(id))
        } else {
            Ok(None)
        }
    }

    pub fn insert(
        &mut self,
        database: &str,
        collection: &str,
        document: &Document,
    ) -> Result<Bson> {
        let id = document
            .get("_id")
            .cloned()
            .unwrap_or_else(|| Bson::ObjectId(ObjectId::new()));
        validate_id(&id)?;
        let encoded_id = encode_id(&id)?;
        let mut ordered = doc! { "_id": id.clone() };
        ordered.extend(document.clone());
        let value = bson::to_vec(&ordered).map_err(|error| Error::bad_value(error.to_string()))?;
        if value.len() > MAX_BSON_BYTES {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "document exceeds 16 MiB",
            ));
        }
        let namespace = self
            .collection(database, collection, true)?
            .expect("created collection");
        let (key, existing) = self.locate(&namespace, &encoded_id)?;
        if existing.is_some() {
            let preview = if encoded_id.len() > 512 {
                "<large identifier>".into()
            } else {
                id.to_string()
            };
            return Err(Error::new(11000, "DuplicateKey", format!("E11000 duplicate key error collection: {database}.{collection} index: _id_ dup key: {{ _id: {preview} }}")));
        }
        self.inner.insert(self.table, &key, &value)?;
        Ok(id)
    }

    pub fn get(&mut self, database: &str, collection: &str, id: &Bson) -> Result<Option<Document>> {
        let encoded_id = encode_id(id)?;
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(None);
        };
        self.locate(&namespace, &encoded_id)?
            .1
            .map(decode_document)
            .transpose()
    }

    pub fn delete(&mut self, database: &str, collection: &str, id: &Bson) -> Result<bool> {
        let encoded_id = encode_id(id)?;
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(false);
        };
        let (key, existing) = self.locate(&namespace, &encoded_id)?;
        if existing.is_none() {
            return Ok(false);
        }
        self.inner.delete(self.table, &key)?;
        Ok(true)
    }

    /// Inline keys retain the original storage format. Larger identifiers use
    /// a digest bucket and a collision slot. Equality always compares the full
    /// canonical identifier, so digest collisions cannot merge distinct rows.
    fn locate(&mut self, namespace: &[u8; 12], id: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        if id.len() <= MAX_KEY_BYTES - 13 {
            let key = document_key(namespace, id);
            let value = self.inner.get(self.table, &key)?;
            return Ok((key, value));
        }
        let prefix = large_identifier_prefix(namespace, id);
        let upper = prefix_successor(&prefix);
        let mut start = prefix.clone();
        let mut next_slot = 0u64;
        while let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop() {
            if key.len() != prefix.len() + 8 {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "invalid identifier collision slot",
                ));
            }
            let document = decode_document(&value)?;
            let stored_id = document
                .get("_id")
                .ok_or_else(|| Error::new(1, "InternalError", "stored document has no _id"))?;
            if encode_id(stored_id)? == id {
                return Ok((key, Some(value)));
            }
            let slot = u64::from_be_bytes(key[prefix.len()..].try_into().unwrap());
            next_slot = slot.checked_add(1).ok_or_else(|| {
                Error::new(1, "InternalError", "identifier collision slots exhausted")
            })?;
            start = exclusive_after(&key);
        }
        let mut key = prefix;
        key.extend(next_slot.to_be_bytes());
        Ok((key, None))
    }

    /// One bounded page, with an exclusive continuation key. The cursor layer
    /// owns continuation and consistency policy across separate transactions.
    pub fn scan(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Document)>> {
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(Vec::new());
        };
        let (start, upper) = scan_range(&namespace, after)?;
        self.inner
            .scan(self.table, &start, Some(&upper), limit)?
            .into_iter()
            .map(|(key, value)| Ok((key, decode_document(value)?)))
            .collect()
    }

    /// Read a cursor batch without asking STO to materialize the whole result.
    /// Fetching one raw row at a time bounds retained data to the batch plus
    /// one candidate document, even when the collection spans many MiB.
    pub fn scan_batch(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<ScanBatch> {
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(ScanBatch {
                rows: Vec::new(),
                has_more: false,
            });
        };
        let (mut start, upper) = scan_range(&namespace, after)?;
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        loop {
            let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop()
            else {
                return Ok(ScanBatch {
                    rows,
                    has_more: false,
                });
            };
            if value.len() > MAX_BSON_BYTES {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "stored document exceeds 16 MiB",
                ));
            }
            if rows.len() == limit || bytes + value.len() > MAX_BSON_BYTES {
                // Do not advance past a row that belongs in the next batch.
                return Ok(ScanBatch {
                    rows,
                    has_more: true,
                });
            }
            bytes += value.len();
            start = exclusive_after(&key);
            rows.push((key, decode_document(value)?));
        }
    }
}

fn scan_range(namespace: &[u8; 12], after: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>)> {
    let prefix = document_key(namespace, &[]);
    let upper = prefix_successor(&prefix);
    let start = match after {
        Some(key) if key.starts_with(&prefix) => exclusive_after(key),
        Some(_) => {
            return Err(Error::bad_value(
                "cursor continuation belongs to another collection",
            ))
        }
        None => prefix,
    };
    Ok((start, upper))
}

fn prefix_successor(prefix: &[u8]) -> Vec<u8> {
    let mut upper = prefix.to_vec();
    // All record keys start with a kind byte below 255, so a successor exists.
    while upper.last() == Some(&255) {
        upper.pop();
    }
    *upper.last_mut().unwrap() += 1;
    upper
}

fn exclusive_after(key: &[u8]) -> Vec<u8> {
    if key.len() == MAX_KEY_BYTES {
        // A longer extension could not be a legal storage key. Advancing to
        // the next prefix avoids exceeding STO's key bound during pagination.
        prefix_successor(key)
    } else {
        let mut next = key.to_vec();
        next.push(0);
        next
    }
}

fn large_identifier_prefix(namespace: &[u8; 12], id: &[u8]) -> Vec<u8> {
    // Equality encodings reserve this tag; it cannot be an inline identifier.
    let mut key = document_key(namespace, &[0, 0, 0, 0, 255]);
    key.extend(Sha256::digest(id));
    key
}

fn catalog_key(database: &str, collection: &str) -> Result<Vec<u8>> {
    if database.is_empty()
        || database.len() > 63
        || database.chars().any(|c| " /\\.\"$\0".contains(c))
    {
        return Err(Error::new(73, "InvalidNamespace", "invalid database name"));
    }
    if collection.is_empty()
        || collection.contains('\0')
        || collection.contains('$')
        || database.len() + collection.len() + 1 > 255
    {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "invalid collection name",
        ));
    }
    let mut key = vec![0];
    key.extend(database.as_bytes());
    key.push(0);
    key.extend(collection.as_bytes());
    Ok(key)
}

fn document_key(namespace: &[u8; 12], id: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(13 + id.len());
    key.push(1);
    key.extend(namespace);
    key.extend(id);
    key
}

fn decode_document(value: impl AsRef<[u8]>) -> Result<Document> {
    bson::from_slice(value.as_ref())
        .map_err(|error| Error::new(1, "InternalError", format!("invalid stored BSON: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_collision_does_not_alias_another_document() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let wanted = Bson::String("a".repeat(MAX_KEY_BYTES));
        let other = Bson::String("b".repeat(MAX_KEY_BYTES));
        let encoded = encode_id(&wanted).unwrap();
        store
            .transaction(&mut worker, |tx| {
                let namespace = tx.collection("test", "collision", true)?.unwrap();
                // Place a distinct identifier in the same digest bucket to model
                // a collision without weakening the production hash function.
                let mut occupied = large_identifier_prefix(&namespace, &encoded);
                occupied.extend(0u64.to_be_bytes());
                tx.inner.insert(
                    tx.table,
                    &occupied,
                    &bson::to_vec(&doc! { "_id": other.clone() }).unwrap(),
                )?;
                assert!(tx.get("test", "collision", &wanted)?.is_none());
                tx.insert(
                    "test",
                    "collision",
                    &doc! { "_id": wanted.clone(), "marker": "wanted" },
                )?;
                Ok(())
            })
            .unwrap();
        let duplicate = store
            .transaction(&mut worker, |tx| {
                tx.insert("test", "collision", &doc! { "_id": wanted.clone() })
            })
            .unwrap_err();
        assert_eq!(duplicate.code, 11000);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.get("test", "collision", &wanted)?
                        .unwrap()
                        .get_str("marker")
                        .unwrap(),
                    "wanted"
                );
                assert!(tx.delete("test", "collision", &wanted)?);
                assert!(tx.get("test", "collision", &wanted)?.is_none());
                let remaining = tx.scan_batch("test", "collision", None, 10)?;
                assert_eq!(remaining.rows.len(), 1);
                assert_eq!(remaining.rows[0].1.get("_id"), Some(&other));
                Ok(())
            })
            .unwrap();
    }
}
