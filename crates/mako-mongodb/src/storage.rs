//! Local, durable document storage using Mako's native STO/RocksDB engine.
//! The initial adapter serializes command transactions; distributed admission
//! and concurrent certification are tracked separately in the project plan.
use crate::{
    error::{Error, Result},
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, Document};
use std::path::Path;
use std::sync::{Arc, Mutex};
use sto_rocksdb::{Command, Database, Position, RequestId, Transaction, Worker};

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
        let key = document_key(&namespace, &encoded_id);
        if self.inner.exists(self.table, &key)? {
            return Err(Error::new(11000, "DuplicateKey", format!("E11000 duplicate key error collection: {database}.{collection} index: _id_ dup key: {{ _id: {id} }}")));
        }
        self.inner.insert(self.table, &key, &value)?;
        Ok(id)
    }

    pub fn get(&mut self, database: &str, collection: &str, id: &Bson) -> Result<Option<Document>> {
        let encoded_id = encode_id(id)?;
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(None);
        };
        self.inner
            .get(self.table, &document_key(&namespace, &encoded_id))?
            .map(decode_document)
            .transpose()
    }

    pub fn delete(&mut self, database: &str, collection: &str, id: &Bson) -> Result<bool> {
        let encoded_id = encode_id(id)?;
        let Some(namespace) = self.collection(database, collection, false)? else {
            return Ok(false);
        };
        let key = document_key(&namespace, &encoded_id);
        if !self.inner.exists(self.table, &key)? {
            return Ok(false);
        }
        self.inner.delete(self.table, &key)?;
        Ok(true)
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
            start = key.clone();
            start.push(0);
            rows.push((key, decode_document(value)?));
        }
    }
}

fn scan_range(namespace: &[u8; 12], after: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>)> {
    let prefix = document_key(namespace, &[]);
    let mut upper = prefix.clone();
    // The first byte is the record kind, so a finite successor always exists.
    while upper.last() == Some(&255) {
        upper.pop();
    }
    *upper.last_mut().unwrap() += 1;
    let start = match after {
        Some(key) if key.starts_with(&prefix) => {
            let mut next = key.to_vec();
            next.push(0);
            next
        }
        Some(_) => {
            return Err(Error::bad_value(
                "cursor continuation belongs to another collection",
            ))
        }
        None => prefix,
    };
    Ok((start, upper))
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

fn decode_document(value: Vec<u8>) -> Result<Document> {
    bson::from_slice(&value)
        .map_err(|error| Error::new(1, "InternalError", format!("invalid stored BSON: {error}")))
}

/// Initial identifier subset. Complex numeric/object equality needs a canonical
/// index encoding and is rejected explicitly until that implementation lands.
fn encode_id(id: &Bson) -> Result<Vec<u8>> {
    let normalized = match id {
        Bson::Int32(value) => Bson::Int64(i64::from(*value)),
        Bson::Int64(_) | Bson::String(_) | Bson::ObjectId(_) | Bson::Null | Bson::Boolean(_) | Bson::DateTime(_) | Bson::Timestamp(_) | Bson::Binary(_) | Bson::MinKey | Bson::MaxKey => id.clone(),
        Bson::Array(_) | Bson::RegularExpression(_) | Bson::Undefined => return Err(Error::bad_value("_id cannot be an array, regular expression or undefined")),
        _ => return Err(Error::unsupported("this _id BSON type requires the canonical index encoding, which is not implemented yet")),
    };
    bson::to_vec(&doc! { "": normalized }).map_err(|error| Error::bad_value(error.to_string()))
}
