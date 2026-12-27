use crate::codec::{Entry, Node, DEGREE, INLINE, MAX_DEPTH, MAX_ENTRIES, ROOT};
use crate::database::{fresh, Root};
use crate::verified::{self, Edit};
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

// Key fetch and comparison can fail. Successful comparisons must keep
// the same order for the duration of the search, including prefix seeks.
impl<E, F: FnMut(&Entry) -> Result<Ordering, E>> verified::Compare<Entry, Error<E>> for F {
    fn compare(&mut self, entry: &Entry) -> Result<Ordering, E> {
        self(entry)
    }
}

/// A forward traversal in stored order, without key comparisons. The caller
/// must retain the same transaction view for the whole traversal.
#[derive(Default)]
pub struct RecordStream {
    started: bool,
    frames: Vec<(Id, usize)>,
}

impl RecordStream {
    pub fn next<S: Read>(&mut self, tree: &Tree, s: &mut S) -> Result<Option<Record>, S::Error> {
        let root = tree.load(s)?;
        if !self.started {
            self.frames.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
            self.frames.push((ROOT, 0));
            self.started = true;
        }
        while let Some(&(id, position)) = self.frames.last() {
            let node = root.node(s, id)?;
            let entry = if node.leaf() {
                node.entries.get(position)
            } else if position > node.entries.len() * 2 {
                None
            } else if position % 2 == 0 {
                let child = node.children[position / 2];
                if self.frames.len() >= MAX_DEPTH || self.frames.iter().any(|(id, _)| *id == child)
                {
                    return Err(Error::Corrupt("cyclic or excessively deep record stream"));
                }
                self.frames.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
                self.frames.last_mut().expect("stream parent").1 += 1;
                self.frames.push((child, 0));
                continue;
            } else {
                node.entries.get(position / 2)
            };
            if let Some(entry) = entry {
                let record = root.record(s, entry)?;
                self.frames.last_mut().expect("stream frame").1 += 1;
                return Ok(Some(record));
            }
            self.frames.pop();
        }
        Ok(None)
    }
}

impl Tree {
    /// `compare(stored, query)` may use a prefix query, but stored records must
    /// have a stable total order for all mutations and during this tree's life.
    pub fn seek<S: Read>(
        &self,
        s: &mut S,
        query: &[u8],
        op: Seek,
        compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<Option<Record>, S::Error> {
        self.load(s)?.seek(s, query, op, compare, None)
    }
    /// Start a sequence of searches in a single immutable read view.
    /// Discard the path before changing views or making private writes.
    pub fn seek_path<S: Read>(&self, s: &mut S) -> Result<SeekPath, S::Error> {
        Ok(SeekPath {
            root: self.load(s)?,
            nodes: Vec::new(),
        })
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
    /// update with identical key bytes writes the separate value record and,
    /// when its length changes, the tree's allocation metadata.
    /// Byte-identical keys and values retain read dependencies without writes.
    pub fn put<S: Write>(
        &self,
        s: &mut S,
        key: &[u8],
        value: &[u8],
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<bool, S::Error> {
        crate::codec::record_lengths(key.len(), value.len())?;
        atomic(s, |s| {
            let root = self.load(s)?;
            if let Some((id, mut node, i)) = root.find(s, key, &mut compare)? {
                let entry = &node.entries[i];
                let old_key = root.key(s, entry)?;
                let record_id = entry.id;
                if old_key == key && root.payload(s, 2, record_id, |_| Ok(()))? == value {
                    return Ok(false);
                }
                if old_key != key {
                    root.write_key(s, record_id, key)?;
                    if old_key.len() > INLINE && key.len() <= INLINE {
                        root.delete_payload(s, 1, record_id)?;
                    }
                    verified::edit(
                        &mut node.entries,
                        i,
                        Edit::Replace(Entry::new(record_id, key)),
                    );
                    root.put_node(s, id, &node)?;
                }
                root.put_payload(s, 2, record_id, value)?;
                root.finish_allocation(s)?;
                return Ok(false);
            }
            let entry = Entry::new(fresh(s)?, key);
            if entry.inline.is_none() {
                root.insert_payload(s, 1, entry.id, key)?;
            }
            root.insert_payload(s, 2, entry.id, value)?;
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
            root.finish_allocation(s)?;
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
                root.delete_object(s, 0, child)?;
            }
            if entry.inline.is_none() {
                root.delete_payload(s, 1, entry.id)?;
            }
            root.delete_payload(s, 2, entry.id)?;
            root.finish_allocation(s)?;
            Ok(true)
        })
    }
}

/// The last root-to-leaf path, bounded by the tree depth. Only structural
/// nodes are retained. Record payloads and out-of-line keys still use Read.
/// Like RecordStream, this requires the original, unchanged transaction view
/// including its read dependencies and participant authorities.
pub struct SeekPath {
    root: Root,
    nodes: Vec<(Id, Node)>,
}

impl SeekPath {
    /// Same ordering and prefix contract as Tree::seek.
    pub fn seek<S: Read>(
        &mut self,
        s: &mut S,
        query: &[u8],
        op: Seek,
        compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<Option<Record>, S::Error> {
        self.root.seek(s, query, op, compare, Some(&mut self.nodes))
    }
}

impl Root {
    fn seek<S: Read>(
        &self,
        s: &mut S,
        query: &[u8],
        op: Seek,
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
        mut nodes: Option<&mut Vec<(Id, Node)>>,
    ) -> Result<Option<Record>, S::Error> {
        let reverse = matches!(op, Seek::Le | Seek::Lt);
        let strict = matches!(op, Seek::Gt | Seek::Lt);
        let mut id = ROOT;
        let mut candidate = None;
        let mut path = BTreeSet::new();
        loop {
            visit(&mut path, id)?;
            let fresh;
            let node = if let Some(nodes) = &mut nodes {
                // Keep only the common prefix of consecutive searches.
                let level = path.len() - 1;
                if nodes.get(level).is_none_or(|(old, _)| *old != id) {
                    nodes.truncate(level);
                    nodes.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
                    nodes.push((id, self.node(s, id)?));
                }
                &nodes[level].1
            } else {
                fresh = self.node(s, id)?;
                &fresh
            };
            let (position, selected) =
                verified::seek_node(&node.entries, reverse, strict, |entry: &Entry| {
                    compare(&self.key(s, entry)?, query)
                })?;
            if let Some(i) = selected {
                candidate = Some(node.entries[i].clone());
            }
            if node.leaf() {
                break;
            }
            id = node.children[position];
        }
        candidate.map(|entry| self.record(s, &entry)).transpose()
    }

    pub(crate) fn key<S: Read>(&self, s: &mut S, entry: &Entry) -> Result<Vec<u8>, S::Error> {
        if let Some(key) = &entry.inline {
            return Ok(key.clone());
        }
        let key = self.payload(s, 1, entry.id, |_| Ok(()))?;
        if key.len() <= INLINE {
            return Err(Error::Corrupt("ordering key length"));
        }
        Ok(key)
    }
    pub(crate) fn record<S: Read>(&self, s: &mut S, entry: &Entry) -> Result<Record, S::Error> {
        self.record_objects(s, entry, |_| Ok(()))
    }
    pub(crate) fn record_objects<S: Read>(
        &self,
        s: &mut S,
        entry: &Entry,
        mut object: impl FnMut(Vec<u8>) -> Result<(), S::Error>,
    ) -> Result<Record, S::Error> {
        let key = if let Some(key) = &entry.inline {
            key.clone()
        } else {
            let key = self.payload(s, 1, entry.id, &mut object)?;
            if key.len() <= INLINE {
                return Err(Error::Corrupt("ordering key length"));
            }
            key
        };
        let value = self.payload(s, 2, entry.id, object)?;
        Ok(Record { key, value })
    }
    fn write_key<S: Write>(&self, s: &mut S, id: Id, key: &[u8]) -> Result<(), S::Error> {
        if key.len() > INLINE {
            self.put_payload(s, 1, id, key)?;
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
        verified::locate(&node.entries, false, |entry: &Entry| {
            compare(&self.key(s, entry)?, key)
        })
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
        let (pivot, entries, children) =
            verified::split(&mut left.entries, &mut left.children, DEGREE);
        self.put_node(s, left_id, &left)?;
        self.put_node(s, right_id, &Node { entries, children })?;
        verified::promote(
            &mut parent.entries,
            &mut parent.children,
            position,
            pivot,
            right_id,
        );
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
                verified::edit(&mut node.entries, position, Edit::Insert(entry));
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
        verified::merge(
            &mut left.entries,
            &mut left.children,
            parent.entries.remove(i),
            right.entries,
            right.children,
        );
        self.put_node(s, left_id, &left)?;
        self.put_node(s, parent_id, parent)?;
        self.delete_object(s, 0, right_id)?;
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
                verified::edit(&mut node.entries, i, Edit::Remove);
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
                verified::edit(&mut node.entries, i, Edit::Replace(entry));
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
                if sibling.leaf() != child.leaf() {
                    return Err(Error::Corrupt("mixed child levels"));
                }
                verified::rotate(
                    &mut sibling.entries,
                    &mut sibling.children,
                    &mut node.entries[i - 1],
                    &mut child.entries,
                    &mut child.children,
                    true,
                );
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
                if sibling.leaf() != child.leaf() {
                    return Err(Error::Corrupt("mixed child levels"));
                }
                verified::rotate(
                    &mut child.entries,
                    &mut child.children,
                    &mut node.entries[i],
                    &mut sibling.entries,
                    &mut sibling.children,
                    false,
                );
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
