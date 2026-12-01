//! Durable AVL index over document references. Tree links are small independent
//! records, so balancing never rewrites a large identifier or document pointer.
use crate::{
    error::{Error, Result},
    ordered_key,
};
use bson::{oid::ObjectId, Document};
use std::cmp::Ordering;
use sto_rocksdb::Transaction;

type Id = [u8; 12];
const NIL: Id = [0; 12];
const PREFIX: usize = 8192;
const VERSION: u8 = 1;
pub(crate) const NODE_KIND: u8 = 5;
pub(crate) const ENTRY_KIND: u8 = 6;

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

struct Entry {
    prefix: Vec<u8>,
    complete: bool,
    record: Vec<u8>,
}

pub(crate) struct Tree<'borrow, 'worker> {
    transaction: &'borrow mut Transaction<'worker>,
    table: u64,
    namespace: Id,
    read_only: bool,
}

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid identifier index")
}

pub(crate) fn prefix(kind: u8, namespace: &Id) -> Vec<u8> {
    let mut key = vec![kind];
    key.extend(namespace);
    key
}

impl<'borrow, 'worker> Tree<'borrow, 'worker> {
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
        }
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
        Ok(root)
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
        if bytes.len() < 5 || bytes[0] > 1 {
            return Err(invalid());
        }
        let length = u32::from_le_bytes(bytes[1..5].try_into().map_err(|_| invalid())?) as usize;
        if length > PREFIX || 5 + length >= bytes.len() {
            return Err(invalid());
        }
        Ok(Entry {
            complete: bytes[0] == 1,
            prefix: bytes[5..5 + length].to_vec(),
            record: bytes[5 + length..].to_vec(),
        })
    }

    fn save_entry(&mut self, id: Id, entry: &Entry) -> Result<()> {
        let mut bytes = vec![u8::from(entry.complete)];
        bytes.extend((entry.prefix.len() as u32).to_le_bytes());
        bytes.extend(&entry.prefix);
        bytes.extend(&entry.record);
        self.transaction
            .put(self.table, &self.key(ENTRY_KIND, Some(id)), &bytes)?;
        Ok(())
    }

    fn document(&mut self, entry: &Entry) -> Result<Document> {
        let bytes = self.get(&entry.record)?.ok_or_else(invalid)?;
        crate::codec::decode(&bytes)
    }

    fn compare(&mut self, id: Id, key: &[u8]) -> Result<Ordering> {
        let entry = self.entry(id)?;
        if entry.complete || !key.starts_with(&entry.prefix) {
            return Ok(entry.prefix.as_slice().cmp(key));
        }
        let document = self.document(&entry)?;
        Ok(
            ordered_key::encode(document.get("_id").ok_or_else(invalid)?)?
                .as_slice()
                .cmp(key),
        )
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
        let key = ordered_key::encode(document.get("_id").ok_or_else(invalid)?)?;
        let mut root = self.root()?.ok_or_else(invalid)?;
        let entry = Entry {
            prefix: key[..key.len().min(PREFIX)].to_vec(),
            complete: key.len() <= PREFIX,
            record: record.to_vec(),
        };
        root.id = self.insert_at(root.id, &key, &entry, 0)?;
        self.save_root(&root)
    }

    fn insert_at(&mut self, id: Id, key: &[u8], entry: &Entry, depth: usize) -> Result<Id> {
        if depth > 128 {
            return Err(invalid());
        }
        if id == NIL {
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
                    left: NIL,
                    right: NIL,
                    height: 1,
                },
            )?;
            return Ok(id);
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
        let key = ordered_key::encode(document.get("_id").ok_or_else(invalid)?)?;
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

    pub fn visit(
        &mut self,
        after: Option<&[u8]>,
        reverse: bool,
        visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_bounds(&crate::index_bounds::Bounds::all(), after, reverse, visitor)
    }

    pub fn visit_bounds(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_entries(bounds, after, reverse, |tree, key, entry, document| {
            let document = match document {
                Some(document) => document,
                None => tree.document(entry)?,
            };
            visitor(key, document)
        })
    }

    pub fn first_reference(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let mut found = None;
        self.visit_entries(bounds, after, reverse, |_, key, entry, _| {
            found = Some((key.to_vec(), entry.record.clone()));
            Ok(false)
        })?;
        Ok(found)
    }

    /// Count nodes without materializing identifiers or documents. Used only
    /// when a trial reaches its fixed work budget and needs the collection-size
    /// allowance. A durable count can replace this traversal independently.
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

    fn visit_entries(
        &mut self,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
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
            if !self.visit_interval(interval, after, reverse, &mut visitor)? {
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
        visitor: &mut impl FnMut(&mut Self, &[u8], &Entry, Option<Document>) -> Result<bool>,
    ) -> Result<bool> {
        let root = self.root()?.ok_or_else(invalid)?;
        if !root.ready {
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
                Some(document) => std::borrow::Cow::Owned(ordered_key::encode(
                    document.get("_id").ok_or_else(invalid)?,
                )?),
                None => std::borrow::Cow::Borrowed(entry.prefix.as_slice()),
            };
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
