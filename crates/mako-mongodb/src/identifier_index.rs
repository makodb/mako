//! Durable AVL index over document references. Tree links are small independent
//! records, so balancing never rewrites a large identifier or document pointer.
//! Secondary entries hold a compact locator and key ordinal. Long comparisons
//! regenerate the key from the document while preserving the identifier format.
use crate::storage::backend::Transaction;
use crate::{
    error::{Error, Result},
    ordered_key,
};
use bson::{doc, oid::ObjectId, Bson, Document};
use std::cmp::Ordering;

mod append;
mod check;
mod unique;
mod validate;
mod wildcard;

pub(crate) use append::Append;

type Id = [u8; 12];
const NIL: Id = [0; 12];
const PREFIX: usize = 8192;
const VERSION: u8 = 2;
pub(crate) const NODE_KIND: u8 = 5;
pub(crate) const ENTRY_KIND: u8 = 6;
pub(crate) const MULTIKEY_KIND: u8 = 10;

pub(crate) struct Root {
    id: Id,
    pub ready: bool,
    pub after: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Node {
    left: Id,
    right: Id,
    height: u32,
}

#[derive(Clone)]
struct Entry {
    prefix: Vec<u8>,
    complete: bool,
    record: Vec<u8>,
    ordinal: Option<u32>,
    // Length of the ordered _id between the logical secondary key and
    // its incarnation. Older indexes always have a zero-length tie key.
    clustered_len: usize,
}

impl Entry {
    fn primary(key: &[u8], record: &[u8]) -> Self {
        Self {
            clustered_len: 0,
            prefix: key[..key.len().min(PREFIX)].to_vec(),
            complete: key.len() <= PREFIX,
            record: record.to_vec(),
            ordinal: None,
        }
    }

    fn logical<'a>(&self, key: &'a [u8]) -> Result<&'a [u8]> {
        let end = key
            .len()
            .checked_sub(12 + self.clustered_len)
            .ok_or_else(invalid)?;
        Ok(&key[..end])
    }
}

pub(crate) struct Tree<'borrow, 'worker> {
    transaction: &'borrow mut Transaction<'worker>,
    table: u64,
    namespace: Id,
    read_only: bool,
    pattern: Option<crate::index_key::Pattern>,
    identifier_ordering: crate::collation::Collation,
    clustered: bool,
}

const INVALID_INDEX: &str = "invalid ordered index";

fn invalid() -> Error {
    Error::new(1, "InternalError", INVALID_INDEX)
}

pub(crate) fn is_invalid(error: &Error) -> bool {
    error.code == 1 && error.message == INVALID_INDEX.as_bytes()
}

pub(crate) fn prefix(kind: u8, namespace: &Id) -> Vec<u8> {
    let mut key = vec![kind];
    key.extend(namespace);
    key
}

impl<'borrow, 'worker> Tree<'borrow, 'worker> {
    /// Version 2 retains old-binary inner lengths in ordered keys. Version 1
    /// accepted only canonical old binary, so this adds a constant prefix for
    /// each equal-size/type group and preserves the order of every old entry.
    /// Refreshing cached prefixes therefore preserves tree links and ordinals.
    /// Startup finishes this resumable migration before exposing any reader.
    pub(crate) fn upgrade_keys_batch(&mut self) -> Result<bool> {
        if self.read_only {
            return Err(invalid());
        }
        let root_key = self.key(NODE_KIND, None);
        let Some(mut root) = self.get(&root_key)? else {
            return Ok(true);
        };
        if root.len() < 14 || root[1] > 1 {
            return Err(invalid());
        }
        if root[0] == VERSION {
            return Ok(true);
        }
        if root[0] != 1 {
            return Err(invalid());
        }
        let mut marker = root_key.clone();
        // Nodes have exactly 12 bytes after the namespace. This longer suffix
        // cannot overlap a node and is covered by ordinary namespace cleanup.
        marker.extend_from_slice(b"ordered-key-upgrade");
        let prefix = self.key(ENTRY_KIND, None);
        let mut upper = self.key(ENTRY_KIND + 1, None);
        upper.truncate(1);
        let mut start = if let Some(after) = self.get(&marker)? {
            if after.len() != prefix.len() + 12 || !after.starts_with(&prefix) {
                return Err(invalid());
            }
            let mut start = after;
            start.push(0);
            start
        } else {
            prefix.clone()
        };
        let mut last = None;
        for _ in 0..4 {
            let next = self
                .transaction
                .scan(self.table, &start, Some(&upper), 1)?
                .pop();
            let Some((key, _)) = next.filter(|(key, _)| key.starts_with(&prefix)) else {
                root[0] = VERSION;
                self.transaction.put(self.table, &root_key, &root)?;
                self.transaction.delete(self.table, &marker)?;
                return Ok(true);
            };
            let id = key
                .get(prefix.len()..)
                .ok_or_else(invalid)?
                .try_into()
                .map_err(|_| invalid())?;
            let mut entry = self.entry(id)?;
            let document = self.document(&entry)?;
            let encoded = self.ordered_entry_key(&entry, &document)?;
            entry.prefix = encoded[..encoded.len().min(PREFIX)].to_vec();
            entry.complete = encoded.len() <= PREFIX;
            self.save_entry(id, &entry)?;
            start = key.clone();
            start.push(0);
            last = Some(key);
        }
        self.transaction
            .put(self.table, &marker, &last.ok_or_else(invalid)?)?;
        Ok(false)
    }

    pub fn new(
        transaction: &'borrow mut Transaction<'worker>,
        table: u64,
        namespace: Id,
        read_only: bool,
    ) -> Self {
        Self {
            transaction,
            table,
            namespace,
            read_only,
            pattern: None,
            identifier_ordering: crate::collation::Collation::default(),
            clustered: false,
        }
    }

    pub fn primary(
        transaction: &'borrow mut Transaction<'worker>,
        table: u64,
        metadata: &crate::catalog::Collection,
        read_only: bool,
    ) -> Result<Self> {
        let mut tree = Self::new(transaction, table, metadata.identifier, read_only);
        tree.identifier_ordering = metadata.ordering()?;
        tree.clustered = metadata.clustered();
        Ok(tree)
    }

    pub fn identifier_key(&self, id: &Bson) -> Result<Vec<u8>> {
        if self.identifier_ordering.spec().is_none() {
            return ordered_key::encode(id);
        }
        let _scope = self.identifier_ordering.enter();
        crate::collation::key(id)
    }

    pub fn secondary(
        transaction: &'borrow mut Transaction<'worker>,
        table: u64,
        namespace: Id,
        spec: &Document,
        read_only: bool,
    ) -> Result<Self> {
        let mut tree = Self::new(transaction, table, namespace, read_only);
        tree.pattern = Some(crate::index_key::Pattern::new(spec)?);
        Ok(tree)
    }

    fn key(&self, kind: u8, id: Option<Id>) -> Vec<u8> {
        let mut key = prefix(kind, &self.namespace);
        if let Some(id) = id {
            key.extend(id);
        }
        key
    }

    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.read_only {
            self.transaction
                .get_read_only(self.table, key)
                .map_err(Into::into)
        } else {
            self.transaction.get(self.table, key).map_err(Into::into)
        }
    }

    pub fn root(&mut self) -> Result<Option<Root>> {
        let Some(bytes) = self.get(&self.key(NODE_KIND, None))? else {
            return Ok(None);
        };
        if bytes.len() < 14 || bytes[0] != VERSION || bytes[1] > 1 {
            return Err(invalid());
        }
        Ok(Some(Root {
            id: bytes[2..14].try_into().map_err(|_| invalid())?,
            ready: bytes[1] == 1,
            after: (bytes.len() > 14).then(|| bytes[14..].to_vec()),
        }))
    }

    pub fn save_root(&mut self, root: &Root) -> Result<()> {
        let mut bytes = vec![VERSION, u8::from(root.ready)];
        bytes.extend(root.id);
        if let Some(after) = &root.after {
            bytes.extend(after);
        }
        self.transaction
            .put(self.table, &self.key(NODE_KIND, None), &bytes)?;
        Ok(())
    }

    pub fn initialize(&mut self, ready: bool) -> Result<Root> {
        let root = Root {
            id: NIL,
            ready,
            after: None,
        };
        self.save_root(&root)?;
        if let Some(pattern) = &self.pattern {
            self.save_multikey_paths(&pattern.empty_paths())?;
        }
        Ok(root)
    }

    /// Absence means an older secondary tree whose array history is unknown.
    /// It must not be treated as proof that the index has only scalar keys.
    pub fn multikey_paths(&mut self) -> Result<Option<crate::index_key::MultikeyPaths>> {
        let Some(bytes) = self.get(&self.key(MULTIKEY_KIND, None))? else {
            return Ok(None);
        };
        let value = crate::codec::decode(&bytes).map_err(|_| invalid())?;
        if value.len() != 2 || value.get_i32("v") != Ok(1) {
            return Err(invalid());
        }
        let mut paths = Vec::new();
        for field in value.get_array("paths").map_err(|_| invalid())? {
            let values = field.as_array().ok_or_else(invalid)?;
            let mut offsets = std::collections::BTreeSet::new();
            for value in values {
                let offset = value
                    .as_i32()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(invalid)?;
                if !offsets.insert(offset) {
                    return Err(invalid());
                }
            }
            paths.push(offsets);
        }
        if !self
            .pattern
            .as_ref()
            .is_some_and(|pattern| pattern.valid_paths(&paths))
        {
            return Err(invalid());
        }
        Ok(Some(paths))
    }

    pub(crate) fn save_multikey_paths(
        &mut self,
        paths: &crate::index_key::MultikeyPaths,
    ) -> Result<()> {
        let paths: Vec<_> = paths
            .iter()
            .map(|field| {
                Bson::Array(
                    field
                        .iter()
                        .map(|offset| Bson::Int32(*offset as i32))
                        .collect(),
                )
            })
            .collect();
        let bytes = crate::codec::encode(&doc! {"v":1,"paths":paths})?;
        self.transaction
            .put(self.table, &self.key(MULTIKEY_KIND, None), &bytes)?;
        Ok(())
    }

    fn node(&mut self, id: Id) -> Result<Node> {
        if id == NIL {
            return Ok(Node {
                left: NIL,
                right: NIL,
                height: 0,
            });
        }
        let bytes = self
            .get(&self.key(NODE_KIND, Some(id)))?
            .ok_or_else(invalid)?;
        if bytes.len() != 28 {
            return Err(invalid());
        }
        let node = Node {
            left: bytes[..12].try_into().map_err(|_| invalid())?,
            right: bytes[12..24].try_into().map_err(|_| invalid())?,
            height: u32::from_le_bytes(bytes[24..].try_into().map_err(|_| invalid())?),
        };
        if node.height == 0 || node.height > 128 || node.left == id || node.right == id {
            return Err(invalid());
        }
        Ok(node)
    }

    fn save_node(&mut self, id: Id, mut node: Node) -> Result<Node> {
        node.height = self
            .node(node.left)?
            .height
            .max(self.node(node.right)?.height)
            + 1;
        let mut bytes = Vec::with_capacity(28);
        bytes.extend(node.left);
        bytes.extend(node.right);
        bytes.extend(node.height.to_le_bytes());
        self.transaction
            .put(self.table, &self.key(NODE_KIND, Some(id)), &bytes)?;
        Ok(node)
    }

    fn entry(&mut self, id: Id) -> Result<Entry> {
        let bytes = self
            .get(&self.key(ENTRY_KIND, Some(id)))?
            .ok_or_else(invalid)?;
        if bytes.len() < 5 || bytes[0] > 7 {
            return Err(invalid());
        }
        let secondary = bytes[0] & 2 != 0;
        if secondary != self.pattern.is_some() {
            return Err(invalid());
        }
        let (offset, clustered_len) = if bytes[0] & 4 != 0 {
            if !secondary || bytes.len() < 13 {
                return Err(invalid());
            }
            (
                13,
                u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize,
            )
        } else {
            (if secondary { 9 } else { 5 }, 0)
        };
        let length = u32::from_le_bytes(bytes[1..5].try_into().map_err(|_| invalid())?) as usize;
        if length > PREFIX || offset + length >= bytes.len() {
            return Err(invalid());
        }
        let record = bytes[offset + length..].to_vec();
        let overflow = if clustered_len > sto_rocksdb::MAX_KEY_BYTES - 13 {
            clustered_len
        } else {
            0
        };
        if secondary
            && (record.len() != 25 + overflow || record[0] != crate::storage::RECORD_LOCATOR_KIND)
        {
            return Err(invalid());
        }
        Ok(Entry {
            clustered_len,
            complete: bytes[0] & 1 != 0,
            prefix: bytes[offset..offset + length].to_vec(),
            record,
            ordinal: if secondary {
                Some(u32::from_le_bytes(
                    bytes[5..9].try_into().map_err(|_| invalid())?,
                ))
            } else {
                None
            },
        })
    }

    fn save_entry(&mut self, id: Id, entry: &Entry) -> Result<()> {
        let mut bytes = vec![u8::from(entry.complete) | (u8::from(entry.ordinal.is_some()) << 1)];
        bytes.extend((entry.prefix.len() as u32).to_le_bytes());
        if let Some(ordinal) = entry.ordinal {
            bytes.extend(ordinal.to_le_bytes());
        }
        if entry.clustered_len > 0 {
            bytes[0] |= 4;
            bytes.extend(
                u32::try_from(entry.clustered_len)
                    .map_err(|_| invalid())?
                    .to_le_bytes(),
            );
        }
        bytes.extend(&entry.prefix);
        bytes.extend(&entry.record);
        self.transaction
            .put(self.table, &self.key(ENTRY_KIND, Some(id)), &bytes)?;
        Ok(())
    }

    fn record(&mut self, entry: &Entry) -> Result<Vec<u8>> {
        if entry.ordinal.is_some() {
            self.get(&entry.record[..25])?.ok_or_else(invalid)
        } else {
            Ok(entry.record.clone())
        }
    }

    fn document(&mut self, entry: &Entry) -> Result<Document> {
        let record = self.record(entry)?;
        let bytes = self.get(&record)?.ok_or_else(invalid)?;
        // Long keys may require a record read during tree comparisons too.
        // Explain counts those reads instead of assuming one fetch per key.
        crate::explain::examined_document(false);
        crate::codec::decode(&bytes)
    }

    fn append_locator(&mut self, key: &mut Vec<u8>, entry: &Entry) -> Result<()> {
        // Short keys already have this suffix cached in Entry::prefix.
        // For long ones, follow the locator instead of duplicating every
        // clustered identifier in every multikey entry.
        if entry.clustered_len > 0 {
            if entry.record.len() > 25 {
                key.extend(&entry.record[25..]);
            } else {
                let record = self.record(entry)?;
                if record.len() != 13 + entry.clustered_len {
                    return Err(invalid());
                }
                key.extend(&record[13..]);
            }
        }
        key.extend(&entry.record[13..25]);
        Ok(())
    }

    fn ordered_entry_key(&mut self, entry: &Entry, document: &Document) -> Result<Vec<u8>> {
        match (&self.pattern, entry.ordinal) {
            (Some(pattern), Some(ordinal)) => {
                let mut key = pattern
                    .keys(document)?
                    .into_iter()
                    .nth(ordinal as usize)
                    .ok_or_else(invalid)?;
                self.append_locator(&mut key, entry)?;
                Ok(key)
            }
            (None, None) => self.identifier_key(document.get("_id").ok_or_else(invalid)?),
            _ => Err(invalid()),
        }
    }

    fn compare(&mut self, id: Id, key: &[u8]) -> Result<Ordering> {
        let entry = self.entry(id)?;
        if entry.complete || !key.starts_with(&entry.prefix) {
            return Ok(entry.prefix.as_slice().cmp(key));
        }
        let document = self.document(&entry)?;
        Ok(self
            .ordered_entry_key(&entry, &document)?
            .as_slice()
            .cmp(key))
    }

    fn conflicting_record(&mut self, key: &[u8], record: &[u8]) -> Result<bool> {
        let mut start = key.to_vec();
        start.extend([0; 12]);
        let mut id = self.root()?.ok_or_else(invalid)?.id;
        let mut candidate = None;
        let mut depth = 0;
        while id != NIL {
            depth += 1;
            if depth > 128 {
                return Err(invalid());
            }
            let node = self.node(id)?;
            if self.compare(id, &start)? == Ordering::Less {
                id = node.right;
            } else {
                candidate = Some(id);
                id = node.left;
            }
        }
        let Some(id) = candidate else {
            return Ok(false);
        };
        let entry = self.entry(id)?;
        let full = if entry.complete {
            entry.prefix.clone()
        } else {
            let document = self.document(&entry)?;
            self.ordered_entry_key(&entry, &document)?
        };
        Ok(entry.logical(&full)? == key && entry.record[..25] != record[..25])
    }

    pub fn insert_secondary(
        &mut self,
        document: &Document,
        locator: &[u8],
        unique: bool,
    ) -> Result<()> {
        self.insert_secondary_with_previous(document, locator, unique, None)
    }

    pub fn insert_secondary_with_previous(
        &mut self,
        document: &Document,
        locator: &[u8],
        unique: bool,
        previous: Option<&Document>,
    ) -> Result<()> {
        if locator.len() < 25 || locator[0] != crate::storage::RECORD_LOCATOR_KIND {
            return Err(invalid());
        }
        let retained = previous
            .map(|old| {
                self.pattern
                    .as_ref()
                    .ok_or_else(invalid)?
                    .retained_keys(old, document)
            })
            .transpose()?
            .unwrap_or_default();
        let keys = self
            .pattern
            .as_ref()
            .ok_or_else(invalid)?
            .keys_with_paths(document)?;
        self.remember_arrays(&keys.wildcard_paths)?;
        if let Some(mut paths) = self.multikey_paths()? {
            let mut changed = false;
            for (previous, generated) in paths.iter_mut().zip(keys.multikey) {
                for offset in generated {
                    changed |= previous.insert(offset);
                }
            }
            if changed {
                self.save_multikey_paths(&paths)?;
            }
        }
        if keys.values.is_empty() {
            return Ok(());
        }
        let mut root = self.root()?.ok_or_else(invalid)?;
        for (ordinal, mut key) in keys.values.into_iter().enumerate() {
            // The root is published within this transaction after each key so
            // duplicate checks and resumable builds see earlier staged entries.
            if unique && !retained.contains(&key) && self.conflicting_record(&key, locator)? {
                return Err(Error::duplicate(
                    self.pattern
                        .as_ref()
                        .ok_or_else(invalid)?
                        .document_for_key(document, &key)?,
                ));
            }
            key.extend(&locator[25..]);
            key.extend(&locator[13..25]);
            let clustered_len = locator.len() - 25;
            let entry = Entry {
                clustered_len,
                prefix: key[..key.len().min(PREFIX)].to_vec(),
                complete: key.len() <= PREFIX,
                record: if clustered_len > sto_rocksdb::MAX_KEY_BYTES - 13 {
                    locator.to_vec()
                } else {
                    locator[..25].to_vec()
                },
                ordinal: Some(u32::try_from(ordinal).map_err(|_| invalid())?),
            };
            root.id = self.insert_at(root.id, &key, &entry, 0)?;
            self.save_root(&root)?;
        }
        Ok(())
    }

    pub fn remove_secondary(
        &mut self,
        document: &Document,
        locator: &[u8],
        building: bool,
    ) -> Result<()> {
        if locator.len() < 25 || locator[0] != crate::storage::RECORD_LOCATOR_KIND {
            return Err(invalid());
        }
        let keys = self.pattern.as_ref().ok_or_else(invalid)?.keys(document)?;
        if keys.is_empty() {
            return Ok(());
        }
        let mut root = self.root()?.ok_or_else(invalid)?;
        for mut key in keys {
            key.extend(&locator[25..]);
            key.extend(&locator[13..25]);
            if building && !self.contains(&key)? {
                continue;
            }
            root.id = self.remove_at(root.id, &key, 0)?;
            self.save_root(&root)?;
        }
        Ok(())
    }

    pub fn contains(&mut self, key: &[u8]) -> Result<bool> {
        let mut id = self.root()?.ok_or_else(invalid)?.id;
        let mut depth = 0;
        while id != NIL {
            depth += 1;
            if depth > 128 {
                return Err(invalid());
            }
            let node = self.node(id)?;
            id = match self.compare(id, key)? {
                Ordering::Less => node.right,
                Ordering::Greater => node.left,
                Ordering::Equal => return Ok(true),
            };
        }
        Ok(false)
    }

    fn rotate_left(&mut self, id: Id, mut node: Node) -> Result<Id> {
        let pivot_id = node.right;
        let mut pivot = self.node(pivot_id)?;
        node.right = pivot.left;
        pivot.left = id;
        self.save_node(id, node)?;
        self.save_node(pivot_id, pivot)?;
        Ok(pivot_id)
    }

    fn rotate_right(&mut self, id: Id, mut node: Node) -> Result<Id> {
        let pivot_id = node.left;
        let mut pivot = self.node(pivot_id)?;
        node.left = pivot.right;
        pivot.right = id;
        self.save_node(id, node)?;
        self.save_node(pivot_id, pivot)?;
        Ok(pivot_id)
    }

    fn balance(&mut self, id: Id, mut node: Node) -> Result<Id> {
        let left = self.node(node.left)?;
        let right = self.node(node.right)?;
        if left.height > right.height + 1 {
            if self.node(left.left)?.height < self.node(left.right)?.height {
                node.left = self.rotate_left(node.left, left)?;
            }
            return self.rotate_right(id, node);
        }
        if right.height > left.height + 1 {
            if self.node(right.right)?.height < self.node(right.left)?.height {
                node.right = self.rotate_right(node.right, right)?;
            }
            return self.rotate_left(id, node);
        }
        self.save_node(id, node)?;
        Ok(id)
    }

    pub fn insert(&mut self, document: &Document, record: &[u8]) -> Result<()> {
        let key = self.identifier_key(document.get("_id").ok_or_else(invalid)?)?;
        let mut root = self.root()?.ok_or_else(invalid)?;
        let entry = Entry::primary(&key, record);
        root.id = self.insert_at(root.id, &key, &entry, 0)?;
        self.save_root(&root)
    }

    fn create_node(&mut self, entry: &Entry, left: Id, right: Id) -> Result<Id> {
        let id = loop {
            let candidate = ObjectId::new().bytes();
            if candidate != NIL && self.get(&self.key(NODE_KIND, Some(candidate)))?.is_none() {
                break candidate;
            }
        };
        self.save_entry(id, entry)?;
        self.save_node(
            id,
            Node {
                left,
                right,
                height: 1,
            },
        )?;
        Ok(id)
    }

    fn insert_at(&mut self, id: Id, key: &[u8], entry: &Entry, depth: usize) -> Result<Id> {
        if depth > 128 {
            return Err(invalid());
        }
        if id == NIL {
            return self.create_node(entry, NIL, NIL);
        }
        let mut node = self.node(id)?;
        match self.compare(id, key)? {
            Ordering::Greater => node.left = self.insert_at(node.left, key, entry, depth + 1)?,
            Ordering::Less => node.right = self.insert_at(node.right, key, entry, depth + 1)?,
            Ordering::Equal => {
                // Restartable backfills may revisit an already indexed record.
                if self.entry(id)?.record != entry.record {
                    return Err(invalid());
                }
                return Ok(id);
            }
        }
        self.balance(id, node)
    }

    pub fn remove(&mut self, document: &Document) -> Result<()> {
        let key = self.identifier_key(document.get("_id").ok_or_else(invalid)?)?;
        let mut root = self.root()?.ok_or_else(invalid)?;
        root.id = self.remove_at(root.id, &key, 0)?;
        self.save_root(&root)
    }

    fn remove_at(&mut self, id: Id, key: &[u8], depth: usize) -> Result<Id> {
        if id == NIL || depth > 128 {
            return Err(invalid());
        }
        let mut node = self.node(id)?;
        match self.compare(id, key)? {
            Ordering::Greater => node.left = self.remove_at(node.left, key, depth + 1)?,
            Ordering::Less => node.right = self.remove_at(node.right, key, depth + 1)?,
            Ordering::Equal => {
                if node.left == NIL || node.right == NIL {
                    self.transaction
                        .delete(self.table, &self.key(NODE_KIND, Some(id)))?;
                    self.transaction
                        .delete(self.table, &self.key(ENTRY_KIND, Some(id)))?;
                    return Ok(if node.left == NIL {
                        node.right
                    } else {
                        node.left
                    });
                }
                let (right, successor) = self.remove_min(node.right, depth + 1)?;
                node.right = right;
                self.save_entry(id, &successor)?;
            }
        }
        self.balance(id, node)
    }

    fn remove_min(&mut self, id: Id, depth: usize) -> Result<(Id, Entry)> {
        if id == NIL || depth > 128 {
            return Err(invalid());
        }
        let mut node = self.node(id)?;
        if node.left == NIL {
            let entry = self.entry(id)?;
            self.transaction
                .delete(self.table, &self.key(NODE_KIND, Some(id)))?;
            self.transaction
                .delete(self.table, &self.key(ENTRY_KIND, Some(id)))?;
            return Ok((node.right, entry));
        }
        let (left, entry) = self.remove_min(node.left, depth + 1)?;
        node.left = left;
        Ok((self.balance(id, node)?, entry))
    }

    #[cfg(test)]
    pub fn visit(
        &mut self,
        after: Option<&[u8]>,
        reverse: bool,
        visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        let bounds = if self.pattern.is_some() {
            crate::index_bounds::Bounds::range(
                crate::index_bounds::Endpoint::new(Vec::<u8>::new(), true),
                crate::index_bounds::Endpoint::new(vec![255], true),
            )
        } else {
            crate::index_bounds::Bounds::all()
        };
        self.visit_bounds(&bounds, after, reverse, visitor)
    }

    #[cfg(test)]
    pub fn visit_bounds(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_bounds_skipping(bounds, after, reverse, &mut 0, |key, doc, _| {
            visitor(key, doc)
        })
    }

    pub fn visit_bounds_skipping(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
        skip: &mut usize,
        mut visitor: impl FnMut(&[u8], Document, Option<i64>) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_entries(
            bounds,
            after,
            reverse,
            true,
            |tree, key, entry, document| {
                if !tree.clustered {
                    crate::explain::examined_key();
                }
                if *skip != 0 {
                    *skip -= 1;
                    return Ok(true);
                }
                let document = match document {
                    Some(document) => document,
                    None => tree.document(entry)?,
                };
                visitor(key, document, crate::storage::record_id(&entry.record))
            },
        )
    }

    /// The primary tree supplies ordered, full-length keys when clustered
    /// storage addresses use digest buckets. Fetch the original BSON bytes
    /// for the same callback as an inline natural scan.
    pub(crate) fn visit_clustered(
        &mut self,
        after: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        self.visit_entries(
            &crate::index_bounds::Bounds::all(),
            after,
            reverse,
            true,
            |tree, key, entry, _| {
                let raw = tree.get(&entry.record)?.ok_or_else(invalid)?;
                Ok(visitor(key, &raw))
            },
        )?;
        Ok(())
    }

    pub fn first_reference(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let mut found = None;
        self.visit_entries(bounds, after, reverse, true, |tree, key, entry, _| {
            found = Some((key.to_vec(), tree.record(entry)?));
            Ok(false)
        })?;
        Ok(found)
    }

    /// Internal maintenance scans need record identities, not result BSON keys.
    /// The caller bounds work and holds the store gate through its mutations.
    pub fn visit_record_references(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        reverse: bool,
        mut visitor: impl FnMut(Vec<u8>) -> Result<bool>,
    ) -> Result<bool> {
        if !self.root()?.is_some_and(|root| root.ready) {
            return Err(invalid());
        }
        self.visit_entries(bounds, None, reverse, false, |tree, _, entry, _| {
            visitor(tree.record(entry)?)
        })
    }

    /// Inspect the exact stored BSON in index order. Size estimates can skip
    /// the record fetch entirely.
    pub fn visit_records(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        fetch: bool,
        visitor: impl FnMut(Option<&[u8]>) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_selected_records(bounds, |_| fetch, visitor)
    }

    /// Unselected entries count towards the ordinal without a record lookup.
    pub fn visit_selected_records(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        mut fetch: impl FnMut(u64) -> bool,
        mut visitor: impl FnMut(Option<&[u8]>) -> Result<bool>,
    ) -> Result<bool> {
        if !self.root()?.is_some_and(|root| root.ready) {
            return Err(invalid());
        }
        let mut ordinal = 0;
        self.visit_entries(bounds, None, false, false, |tree, _, entry, _| {
            let bytes = if fetch(ordinal) {
                let key = tree.record(entry)?;
                Some(tree.get(&key)?.ok_or_else(invalid)?)
            } else {
                None
            };
            ordinal += 1;
            visitor(bytes.as_deref())
        })
    }

    /// Recover only sampled BSON keys, preserving the actual array element and
    /// hashed value of each index entry. The callback chooses the next ordinal
    /// or stops the scan. The return value includes the unsampled tail.
    pub(crate) fn sample_keys(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        deduplicate: bool,
        mut visitor: impl FnMut(u64, Document) -> Result<Option<u64>>,
    ) -> Result<u64> {
        if !self.root()?.is_some_and(|root| root.ready) {
            return Err(invalid());
        }
        let mut ordinal = 0;
        let mut next = 0;
        self.visit_index_records(bounds, deduplicate, |tree, key, entry, document| {
            let position = ordinal;
            ordinal += 1;
            if position < next {
                return Ok(true);
            }
            let mut doc = match document {
                Some(doc) => doc,
                None => tree.document(entry)?,
            };
            let point = match &tree.pattern {
                Some(pattern) => pattern.document_for_key(&doc, pattern.logical_key(key)?)?,
                None => bson::doc! { "_id": doc.remove("_id").ok_or_else(invalid)? },
            };
            let Some(target) = visitor(position, point)? else {
                return Ok(false);
            };
            next = target;
            Ok(true)
        })?;
        Ok(ordinal)
    }

    /// COUNT_SCAN compares encoded endpoints without reconstructing BSON keys.
    /// Readiness remains mandatory even though decode-depth checks are skipped.
    pub fn count_bounds(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        skip: u64,
        limit: Option<u64>,
        deduplicate: bool,
    ) -> Result<u64> {
        if !self.root()?.is_some_and(|root| root.ready) {
            return Err(invalid());
        }
        let mut skipped = 0;
        let mut count = 0u64;
        self.visit_index_records(bounds, deduplicate, |_, _, _, _| {
            if skipped < skip {
                skipped += 1;
            } else {
                count = count.checked_add(1).ok_or_else(invalid)?;
            }
            Ok(limit != Some(count))
        })?;
        Ok(count)
    }

    fn visit_index_records(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        deduplicate: bool,
        mut visitor: impl FnMut(&mut Self, &[u8], &Entry, Option<Document>) -> Result<bool>,
    ) -> Result<bool> {
        let mut seen = deduplicate.then(crate::record_set::RecordSet::new);
        self.visit_entries(bounds, None, false, false, |tree, key, entry, document| {
            if let Some(seen) = &mut seen {
                let start = key.len().checked_sub(12).ok_or_else(invalid)?;
                if !seen.insert(key[start..].to_vec())? {
                    return Ok(true);
                }
            }
            visitor(tree, key, entry, document)
        })
    }

    /// Count nodes without materializing identifiers or documents. Used by
    /// unfiltered counts and by plan trials' collection-size allowance.
    /// A durable counter can replace this traversal independently.
    pub fn record_count(&mut self) -> Result<usize> {
        let Some(root) = self.root()? else {
            return Ok(0);
        };
        let mut pending = vec![(root.id, 0)];
        let mut count = 0usize;
        while let Some((id, depth)) = pending.pop() {
            if id == NIL {
                continue;
            }
            if depth >= 128 {
                return Err(invalid());
            }
            let node = self.node(id)?;
            count = count.checked_add(1).ok_or_else(invalid)?;
            pending.push((node.left, depth + 1));
            pending.push((node.right, depth + 1));
        }
        Ok(count)
    }

    /// Pending unique indexes accept duplicates until the final validation.
    /// This read can stream without registering one transaction item per key;
    /// callers hold the store gate and publish readiness only after it succeeds.
    pub fn validate_unique(&mut self) -> Result<()> {
        if self.pattern.is_none() {
            return Err(invalid());
        }
        let bounds = crate::index_bounds::Bounds::range(
            crate::index_bounds::Endpoint::new(Vec::<u8>::new(), true),
            crate::index_bounds::Endpoint::new(vec![255], true),
        );
        let mut previous: Option<Vec<u8>> = None;
        self.visit_entries(&bounds, None, false, false, |tree, key, entry, _| {
            let key = entry.logical(key)?;
            if previous.as_deref() == Some(key) {
                let document = tree.document(entry)?;
                return Err(Error::duplicate(
                    tree.pattern
                        .as_ref()
                        .ok_or_else(invalid)?
                        .document_for_key(&document, key)?,
                ));
            }
            previous = Some(key.to_vec());
            Ok(true)
        })?;
        Ok(())
    }

    fn visit_entries(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
        require_ready: bool,
        mut visitor: impl FnMut(&mut Self, &[u8], &Entry, Option<Document>) -> Result<bool>,
    ) -> Result<bool> {
        for offset in 0..bounds.intervals.len() {
            let index = if reverse {
                bounds.intervals.len() - offset - 1
            } else {
                offset
            };
            let interval = &bounds.intervals[index];
            let end = if reverse {
                &interval.lower
            } else {
                &interval.upper
            };
            if after.is_some_and(|after| {
                if reverse {
                    after <= end.key.as_ref()
                } else {
                    after >= end.key.as_ref()
                }
            }) {
                continue;
            }
            if !self.visit_interval(interval, after, reverse, require_ready, &mut visitor)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn visit_interval(
        &mut self,
        interval: &crate::index_bounds::Interval,
        after: Option<&[u8]>,
        reverse: bool,
        require_ready: bool,
        visitor: &mut impl FnMut(&mut Self, &[u8], &Entry, Option<Document>) -> Result<bool>,
    ) -> Result<bool> {
        let root = self.root()?.ok_or_else(invalid)?;
        if require_ready && !root.ready {
            return Err(invalid());
        }
        let mut id = root.id;
        let mut stack = Vec::new();
        let mut depth = 0;
        while id != NIL {
            depth += 1;
            if depth > 128 {
                return Err(invalid());
            }
            let node = self.node(id)?;
            let continuation = match after {
                Some(after) => {
                    self.compare(id, after)?
                        == if reverse {
                            Ordering::Less
                        } else {
                            Ordering::Greater
                        }
                }
                None => true,
            };
            let start = if reverse {
                &interval.upper
            } else {
                &interval.lower
            };
            let comparison = self.compare(id, &start.key)?;
            let include = continuation
                && (comparison
                    == if reverse {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    }
                    || comparison == Ordering::Equal && start.inclusive);
            if include {
                stack.push((id, node));
                id = if reverse { node.right } else { node.left };
            } else {
                id = if reverse { node.left } else { node.right };
            }
        }
        while let Some((id, node)) = stack.pop() {
            crate::session_cache::check_interrupt()?;
            let end = if reverse {
                &interval.lower
            } else {
                &interval.upper
            };
            let comparison = self.compare(id, &end.key)?;
            if comparison
                == if reverse {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
                || comparison == Ordering::Equal && !end.inclusive
            {
                return Ok(true);
            }
            let entry = self.entry(id)?;
            let document = if entry.complete {
                None
            } else {
                Some(self.document(&entry)?)
            };
            let key = match &document {
                Some(document) => {
                    std::borrow::Cow::Owned(self.ordered_entry_key(&entry, document)?)
                }
                None => std::borrow::Cow::Borrowed(entry.prefix.as_slice()),
            };
            if require_ready {
                // Read cursors reconstruct BSON keys before checking residual
                // bounds or filters. Unique-build validation only compares
                // encoded keys and must still accept these boundary values.
                match &self.pattern {
                    Some(pattern) => pattern.validate_decoded_depth(&key)?,
                    None => ordered_key::validate_decoded_depth(&key, false)?,
                }
            }
            if !visitor(self, &key, &entry, document)? {
                return Ok(false);
            }
            let mut id = if reverse { node.left } else { node.right };
            while id != NIL {
                if stack.len() > 128 {
                    return Err(invalid());
                }
                let node = self.node(id)?;
                stack.push((id, node));
                id = if reverse { node.right } else { node.left };
            }
        }
        Ok(true)
    }
}
