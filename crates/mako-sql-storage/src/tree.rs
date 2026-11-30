use crate::codec::{Entry, Node, DEGREE, INLINE, MAX_DEPTH, MAX_ENTRIES, MAX_RECORD_BYTES, ROOT};
use crate::database::{fresh, Root};
use crate::{atomic, Error, Id, Read, Result, Tree, Write};
use std::cmp::Ordering;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
}
#[derive(Clone, Copy, Debug)]
pub enum Seek {
    Ge,
    Gt,
    Le,
    Lt,
}
type Compare<'a, E> = dyn FnMut(&[u8], &[u8]) -> Result<Ordering, E> + 'a;

impl Tree {
    /// `compare(stored, query)` may use a prefix query, but stored records must
    /// have a stable total order for all mutations and during this tree's life.
    pub fn seek<S: Read>(
        &self,
        s: &mut S,
        query: &[u8],
        op: Seek,
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<Option<Record>, S::Error> {
        let root = self.load(s)?;
        let reverse = matches!(op, Seek::Le | Seek::Lt);
        let strict = matches!(op, Seek::Gt | Seek::Lt);
        let mut id = ROOT;
        let mut candidate = None;
        let mut path = BTreeSet::new();
        loop {
            visit(&mut path, id)?;
            let node = root.node(s, id)?;
            let mut position = 0;
            while position < node.entries.len() {
                let key = root.key(s, &node.entries[position])?;
                let order = compare(&key, query)?;
                let before = if reverse {
                    order.is_lt() || (!strict && order.is_eq())
                } else {
                    order.is_lt() || (strict && order.is_eq())
                };
                if !before {
                    break;
                }
                position += 1;
            }
            let selected = if reverse {
                position.checked_sub(1)
            } else {
                (position < node.entries.len()).then_some(position)
            };
            if let Some(i) = selected {
                candidate = Some(node.entries[i].clone());
            }
            if node.leaf() {
                break;
            }
            id = node.children[position];
        }
        candidate.map(|entry| root.record(s, &entry)).transpose()
    }
    pub fn first<S: Read>(&self, s: &mut S) -> Result<Option<Record>, S::Error> {
        self.edge(s, false)
    }
    pub fn last<S: Read>(&self, s: &mut S) -> Result<Option<Record>, S::Error> {
        self.edge(s, true)
    }
    fn edge<S: Read>(&self, s: &mut S, last: bool) -> Result<Option<Record>, S::Error> {
        let root = self.load(s)?;
        root.extreme(s, ROOT, last)?
            .map(|entry| root.record(s, &entry))
            .transpose()
    }
    pub fn count<S: Read>(&self, s: &mut S) -> Result<u64, S::Error> {
        self.load(s)?.count(s)
    }

    /// Replace comparator-equal keys and their payload, preserving the record's
    /// identity. Returns true for an insertion, false for replacement. A value
    /// update with identical key bytes writes only the separate value record.
    /// Byte-identical keys and values retain read dependencies without writes.
    pub fn put<S: Write>(
        &self,
        s: &mut S,
        key: &[u8],
        value: &[u8],
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<bool, S::Error> {
        if key.len() > MAX_RECORD_BYTES || value.len() > MAX_RECORD_BYTES {
            return Err(Error::Limit("record bytes"));
        }
        atomic(s, |s| {
            let root = self.load(s)?;
            if let Some((id, mut node, i)) = root.find(s, key, &mut compare)? {
                let entry = &node.entries[i];
                let old_key = root.key(s, entry)?;
                let record_id = entry.id;
                if old_key == key
                    && s.get(&root.object(2, record_id))
                        .map_err(Error::Backend)?
                        .as_deref()
                        == Some(value)
                {
                    return Ok(false);
                }
                if old_key != key {
                    root.write_key(s, record_id, key)?;
                    if old_key.len() > INLINE && key.len() <= INLINE {
                        s.delete(&root.object(1, record_id))
                            .map_err(Error::Backend)?;
                    }
                    node.entries[i] = Entry::new(record_id, key);
                    root.put_node(s, id, &node)?;
                }
                s.put(&root.object(2, record_id), value)
                    .map_err(Error::Backend)?;
                return Ok(false);
            }
            let entry = Entry::new(fresh(s)?, key);
            root.write_key(s, entry.id, key)?;
            s.put(&root.object(2, entry.id), value)
                .map_err(Error::Backend)?;
            let mut node = root.node(s, ROOT)?;
            if node.entries.len() == MAX_ENTRIES {
                let child = fresh(s)?;
                root.put_node(s, child, &node)?;
                node = Node {
                    entries: Vec::new(),
                    children: vec![child],
                };
                root.split(s, &mut node, 0)?;
                root.put_node(s, ROOT, &node)?;
            }
            root.insert(s, ROOT, node, key, entry, &mut compare)?;
            Ok(true)
        })
    }
    pub fn delete<S: Write>(
        &self,
        s: &mut S,
        key: &[u8],
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<bool, S::Error> {
        atomic(s, |s| {
            let root = self.load(s)?;
            let Some((_, node, i)) = root.find(s, key, &mut compare)? else {
                return Ok(false);
            };
            let entry = &node.entries[i];
            root.remove(s, ROOT, key, &mut compare, 0)?;
            // The root can temporarily become empty when its final two children
            // merge. No public operation observes that private intermediate state.
            let bytes = s
                .get(&root.object(0, ROOT))
                .map_err(Error::Backend)?
                .ok_or(Error::Corrupt("missing root"))?;
            let node = Node::decode(&bytes)?;
            if node.entries.is_empty() && !node.leaf() {
                let child = node.children[0];
                let replacement = root.node(s, child)?;
                root.put_node(s, ROOT, &replacement)?;
                s.delete(&root.object(0, child)).map_err(Error::Backend)?;
            }
            if entry.inline.is_none() {
                s.delete(&root.object(1, entry.id))
                    .map_err(Error::Backend)?;
            }
            s.delete(&root.object(2, entry.id))
                .map_err(Error::Backend)?;
            Ok(true)
        })
    }
}

impl Root {
    pub(crate) fn key<S: Read>(&self, s: &mut S, entry: &Entry) -> Result<Vec<u8>, S::Error> {
        if let Some(key) = &entry.inline {
            return Ok(key.clone());
        }
        let key = s
            .get(&self.object(1, entry.id))
            .map_err(Error::Backend)?
            .ok_or(Error::Corrupt("missing ordering key"))?;
        if key.len() <= INLINE || key.len() > MAX_RECORD_BYTES {
            return Err(Error::Corrupt("ordering key length"));
        }
        Ok(key)
    }
    pub(crate) fn record<S: Read>(&self, s: &mut S, entry: &Entry) -> Result<Record, S::Error> {
        let key = self.key(s, entry)?;
        let value = s
            .get(&self.object(2, entry.id))
            .map_err(Error::Backend)?
            .ok_or(Error::Corrupt("missing record value"))?;
        if value.len() > MAX_RECORD_BYTES {
            return Err(Error::Corrupt("record value length"));
        }
        Ok(Record { key, value })
    }
    fn write_key<S: Write>(&self, s: &mut S, id: Id, key: &[u8]) -> Result<(), S::Error> {
        if key.len() > INLINE {
            s.put(&self.object(1, id), key).map_err(Error::Backend)?;
        }
        Ok(())
    }
    fn position<S: Read>(
        &self,
        s: &mut S,
        node: &Node,
        key: &[u8],
        compare: &mut Compare<'_, S::Error>,
    ) -> Result<(usize, bool), S::Error> {
        for (i, e) in node.entries.iter().enumerate() {
            match compare(&self.key(s, e)?, key)? {
                Ordering::Less => (),
                Ordering::Equal => return Ok((i, true)),
                Ordering::Greater => return Ok((i, false)),
            }
        }
        Ok((node.entries.len(), false))
    }
    fn find<S: Read>(
        &self,
        s: &mut S,
        key: &[u8],
        compare: &mut Compare<'_, S::Error>,
    ) -> Result<Option<(Id, Node, usize)>, S::Error> {
        let mut id = ROOT;
        let mut path = BTreeSet::new();
        loop {
            visit(&mut path, id)?;
            let node = self.node(s, id)?;
            let (i, equal) = self.position(s, &node, key, compare)?;
            if equal {
                return Ok(Some((id, node, i)));
            }
            if node.leaf() {
                return Ok(None);
            }
            id = node.children[i];
        }
    }
    fn extreme<S: Read>(
        &self,
        s: &mut S,
        mut id: Id,
        last: bool,
    ) -> Result<Option<Entry>, S::Error> {
        let mut path = BTreeSet::new();
        loop {
            visit(&mut path, id)?;
            let node = self.node(s, id)?;
            if node.leaf() {
                return Ok(if last {
                    node.entries.last()
                } else {
                    node.entries.first()
                }
                .cloned());
            }
            id = if last {
                *node.children.last().expect("node arity")
            } else {
                node.children[0]
            };
        }
    }
    pub fn count<S: Read>(&self, s: &mut S) -> Result<u64, S::Error> {
        fn walk<S: Read>(
            root: &Root,
            s: &mut S,
            id: Id,
            path: &mut BTreeSet<Id>,
        ) -> Result<u64, S::Error> {
            visit(path, id)?;
            let node = root.node(s, id)?;
            let mut count = node.entries.len() as u64;
            for child in node.children {
                count = count
                    .checked_add(walk(root, s, child, path)?)
                    .ok_or(Error::Limit("row count"))?;
            }
            path.remove(&id);
            Ok(count)
        }
        walk(self, s, ROOT, &mut BTreeSet::new())
    }
    fn split<S: Write>(
        &self,
        s: &mut S,
        parent: &mut Node,
        position: usize,
    ) -> Result<(), S::Error> {
        let left_id = parent.children[position];
        let mut left = self.node(s, left_id)?;
        if left.entries.len() != MAX_ENTRIES || parent.entries.len() >= MAX_ENTRIES {
            return Err(Error::Corrupt("split arity"));
        }
        let right_id = fresh(s)?;
        let entries = left.entries.split_off(DEGREE);
        let pivot = left.entries.pop().expect("full child");
        let children = if left.leaf() {
            Vec::new()
        } else {
            left.children.split_off(DEGREE)
        };
        self.put_node(s, left_id, &left)?;
        self.put_node(s, right_id, &Node { entries, children })?;
        parent.entries.insert(position, pivot);
        parent.children.insert(position + 1, right_id);
        Ok(())
    }
    fn insert<S: Write>(
        &self,
        s: &mut S,
        mut id: Id,
        mut node: Node,
        key: &[u8],
        entry: Entry,
        compare: &mut Compare<'_, S::Error>,
    ) -> Result<(), S::Error> {
        let mut path = BTreeSet::new();
        loop {
            visit(&mut path, id)?;
            let (mut position, equal) = self.position(s, &node, key, compare)?;
            if equal {
                return Err(Error::Corrupt("comparison changed during insertion"));
            }
            if node.leaf() {
                node.entries.insert(position, entry);
                return self.put_node(s, id, &node);
            }
            let mut child = self.node(s, node.children[position])?;
            if child.entries.len() == MAX_ENTRIES {
                self.split(s, &mut node, position)?;
                self.put_node(s, id, &node)?;
                match compare(&self.key(s, &node.entries[position])?, key)? {
                    Ordering::Less => position += 1,
                    Ordering::Greater => (),
                    Ordering::Equal => {
                        return Err(Error::Corrupt("comparison changed during split"))
                    }
                }
                child = self.node(s, node.children[position])?;
            }
            id = node.children[position];
            node = child;
        }
    }
    fn merge<S: Write>(
        &self,
        s: &mut S,
        parent_id: Id,
        parent: &mut Node,
        i: usize,
    ) -> Result<Id, S::Error> {
        let left_id = parent.children[i];
        let right_id = parent.children.remove(i + 1);
        let mut left = self.node(s, left_id)?;
        let right = self.node(s, right_id)?;
        if left.leaf() != right.leaf() {
            return Err(Error::Corrupt("mixed child levels"));
        }
        left.entries.push(parent.entries.remove(i));
        left.entries.extend(right.entries);
        left.children.extend(right.children);
        self.put_node(s, left_id, &left)?;
        self.put_node(s, parent_id, parent)?;
        s.delete(&self.object(0, right_id))
            .map_err(Error::Backend)?;
        Ok(left_id)
    }
    fn remove<S: Write>(
        &self,
        s: &mut S,
        id: Id,
        key: &[u8],
        compare: &mut Compare<'_, S::Error>,
        depth: usize,
    ) -> Result<(), S::Error> {
        if depth >= MAX_DEPTH {
            return Err(Error::Corrupt("tree depth or cycle"));
        }
        let mut node = self.node(s, id)?;
        let (i, equal) = self.position(s, &node, key, compare)?;
        if equal {
            if node.leaf() {
                node.entries.remove(i);
                return self.put_node(s, id, &node);
            }
            let left = self.node(s, node.children[i])?;
            let right = self.node(s, node.children[i + 1])?;
            let replacement = if left.entries.len() >= DEGREE {
                Some((node.children[i], true))
            } else if right.entries.len() >= DEGREE {
                Some((node.children[i + 1], false))
            } else {
                None
            };
            if let Some((child, last)) = replacement {
                let entry = self
                    .extreme(s, child, last)?
                    .ok_or(Error::Corrupt("empty replacement subtree"))?;
                let next_key = self.key(s, &entry)?;
                node.entries[i] = entry;
                self.put_node(s, id, &node)?;
                return self.remove(s, child, &next_key, compare, depth + 1);
            }
            let child = self.merge(s, id, &mut node, i)?;
            return self.remove(s, child, key, compare, depth + 1);
        }
        if node.leaf() {
            return Err(Error::Corrupt("key disappeared during deletion"));
        }
        let child_id = node.children[i];
        let mut child = self.node(s, child_id)?;
        if child.entries.len() >= DEGREE {
            return self.remove(s, child_id, key, compare, depth + 1);
        }
        if i > 0 {
            let sibling_id = node.children[i - 1];
            let mut sibling = self.node(s, sibling_id)?;
            if sibling.entries.len() >= DEGREE {
                child.entries.insert(0, node.entries[i - 1].clone());
                node.entries[i - 1] = sibling.entries.pop().expect("nonempty sibling");
                if !sibling.leaf() {
                    child
                        .children
                        .insert(0, sibling.children.pop().expect("internal sibling"));
                }
                self.put_node(s, sibling_id, &sibling)?;
                self.put_node(s, child_id, &child)?;
                self.put_node(s, id, &node)?;
                return self.remove(s, child_id, key, compare, depth + 1);
            }
        }
        if i + 1 < node.children.len() {
            let sibling_id = node.children[i + 1];
            let mut sibling = self.node(s, sibling_id)?;
            if sibling.entries.len() >= DEGREE {
                child.entries.push(node.entries[i].clone());
                node.entries[i] = sibling.entries.remove(0);
                if !sibling.leaf() {
                    child.children.push(sibling.children.remove(0));
                }
                self.put_node(s, sibling_id, &sibling)?;
                self.put_node(s, child_id, &child)?;
                self.put_node(s, id, &node)?;
                return self.remove(s, child_id, key, compare, depth + 1);
            }
        }
        let position = if i == node.entries.len() { i - 1 } else { i };
        let child = self.merge(s, id, &mut node, position)?;
        self.remove(s, child, key, compare, depth + 1)
    }
}

fn visit<E>(path: &mut BTreeSet<Id>, id: Id) -> Result<(), E> {
    if path.len() >= MAX_DEPTH || !path.insert(id) {
        return Err(Error::Corrupt("tree depth or cycle"));
    }
    Ok(())
}
