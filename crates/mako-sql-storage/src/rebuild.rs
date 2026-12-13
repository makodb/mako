//! Bulk construction from a validated tree, within one caller-owned transaction.
use crate::codec::{Entry, Node, DEGREE, INLINE, MAX_DEPTH, MAX_ENTRIES, ROOT};
use crate::database::{fresh, Root};
use crate::{atomic, Error, Id, Read, Record, Result, Tree, Write};
use std::cmp::Ordering;

impl Tree {
    /// Replace this tree from records already in its storage order. The caller
    /// must provide a stable source with exactly `count` records. No comparison
    /// callbacks run, so this also imports indexes whose collations are absent
    /// on the receiving connection. SQL owns validation of the source format.
    /// Source, allocation and write failures undo the entire replacement.
    pub fn replace_records<S: Write>(
        &self,
        store: &mut S,
        count: u64,
        mut source: impl FnMut(&mut S) -> Result<Option<Record>, S::Error>,
    ) -> Result<(), S::Error> {
        atomic(store, |store| {
            let old = self.load(store)?;
            let replacement = Root {
                format: 3,
                tree: *self,
                kind: old.kind,
                generation: fresh(store)?,
                bytes: 0,
            };
            replacement.store_metadata(store)?;
            let mut builder = Builder {
                source: &mut source,
                destination: &replacement,
            };
            builder.node(store, ROOT, count, height(count))?;
            if (builder.source)(store)?.is_some() {
                return Err(Error::Invalid("record source exceeds its declared count"));
            }
            self.retire(store, &old)?;
            let size = self.database.page_size(store)?.unwrap_or(4096);
            let current = self.load(store)?;
            self.database.resize_allocation(
                store,
                crate::capacity::pages(old.bytes, size)?,
                crate::capacity::pages(current.bytes, size)?,
            )
        })
    }

    /// Repack records into a balanced, densely occupied tree with a new generation.
    /// Preserve keys, values, tree identity and kind. Retire the previous generation
    /// for ordinary transactional GC; never delete objects owned by older readers.
    /// This stages changes, not a commit. The caller can undo the whole rebuild.
    /// Free allocation units remain available until database-level reclamation.
    ///
    /// Validate the source before copying, including order under the supplied total
    /// comparator. The existing integrity-check reference budget applies. Copying
    /// holds only traversal stacks and one record, rather than the whole table.
    pub fn rebuild<S: Write>(
        &self,
        store: &mut S,
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<u64, S::Error> {
        atomic(store, |store| {
            let old = self.load(store)?;
            let count = self.rebuild_unaccounted(store, &mut compare)?;
            let size = self.database.page_size(store)?.unwrap_or(4096);
            let current = self.load(store)?;
            self.database.resize_allocation(
                store,
                crate::capacity::pages(old.bytes, size)?,
                crate::capacity::pages(current.bytes, size)?,
            )?;
            Ok(count)
        })
    }

    // The caller owns an undo mark and must rebase allocation before releasing it.
    pub(crate) fn rebuild_unaccounted<S: Write>(
        &self,
        store: &mut S,
        mut compare: impl FnMut(&[u8], &[u8]) -> Result<Ordering, S::Error>,
    ) -> Result<u64, S::Error> {
        let old = self.load(store)?;
        let mut count = 0u64;
        self.database.integrity_check_selected(
            store,
            &[(self.id, old.kind)],
            |_, a, b| compare(a, b),
            |_, _| {
                count = count.checked_add(1).ok_or(Error::Limit("row count"))?;
                Ok(())
            },
        )?;
        let mut source = Source::new(&old);
        source.push(store, ROOT)?;
        let replacement = Root {
            format: 3,
            tree: *self,
            kind: old.kind,
            generation: fresh(store)?,
            bytes: 0,
        };
        // Only this transaction sees the new metadata while construction is
        // incomplete. Payload writes update its byte count under this mark.
        replacement.store_metadata(store)?;
        let mut builder = Builder {
            source: |store: &mut S| source.next(store),
            destination: &replacement,
        };
        builder.node(store, ROOT, count, height(count))?;
        if (builder.source)(store)?.is_some() {
            return Err(Error::Corrupt("rebuild source grew"));
        }
        self.retire(store, &old)?;
        Ok(count)
    }
}

// A height of zero is a leaf. Saturation also handles the last representable
// level without overflowing on a corrupt or implausibly large input count.
fn maximum(height: usize) -> u64 {
    let mut count = MAX_ENTRIES as u64;
    for _ in 0..height {
        count = count
            .saturating_mul((MAX_ENTRIES + 1) as u64)
            .saturating_add(MAX_ENTRIES as u64);
    }
    count
}

fn height(count: u64) -> usize {
    (0..MAX_DEPTH)
        .find(|h| count <= maximum(*h))
        .expect("saturating capacity reaches u64::MAX")
}

fn children(count: u64, height: usize, root: bool) -> u64 {
    // With c children, c-1 separators belong to this node. Choose the fewest
    // children that can hold the remaining records, respecting minimum arity.
    (count / (maximum(height - 1) + 1) + 1).max(if root { 2 } else { DEGREE as u64 })
}

struct Builder<'a, F> {
    source: F,
    destination: &'a Root,
}

impl<F> Builder<'_, F> {
    fn node<S: Write>(
        &mut self,
        store: &mut S,
        id: Id,
        count: u64,
        height: usize,
    ) -> Result<(), S::Error>
    where
        F: FnMut(&mut S) -> Result<Option<Record>, S::Error>,
    {
        let mut node = Node::default();
        node.entries
            .try_reserve_exact(MAX_ENTRIES)
            .map_err(|_| Error::OutOfMemory)?;
        if height == 0 {
            for _ in 0..count {
                node.entries.push(self.record(store)?);
            }
        } else {
            let children = children(count, height, id == ROOT);
            let remaining = count - (children - 1);
            node.children
                .try_reserve_exact(children as usize)
                .map_err(|_| Error::OutOfMemory)?;
            for position in 0..children {
                let child = fresh(store)?;
                let records = remaining / children + u64::from(position < remaining % children);
                self.node(store, child, records, height - 1)?;
                node.children.push(child);
                if position + 1 < children {
                    node.entries.push(self.record(store)?);
                }
            }
        }
        self.destination.put_node(store, id, &node)
    }

    fn record<S: Write>(&mut self, store: &mut S) -> Result<Entry, S::Error>
    where
        F: FnMut(&mut S) -> Result<Option<Record>, S::Error>,
    {
        let record = (self.source)(store)?.ok_or(Error::Invalid(
            "record source is shorter than its declared count",
        ))?;
        crate::codec::record_lengths(record.key.len(), record.value.len())?;
        let id = fresh(store)?;
        if record.key.len() > INLINE {
            self.destination.put_payload(store, 1, id, &record.key)?;
        }
        self.destination.put_payload(store, 2, id, &record.value)?;
        Ok(Entry::new(id, &record.key))
    }
}

struct Frame {
    node: Node,
    position: usize,
}

struct Source<'a> {
    root: &'a Root,
    stack: Vec<Frame>,
}

impl<'a> Source<'a> {
    fn new(root: &'a Root) -> Self {
        Self {
            root,
            stack: Vec::new(),
        }
    }

    fn push<S: Read>(&mut self, store: &mut S, id: Id) -> Result<(), S::Error> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(Error::Corrupt("rebuild source depth"));
        }
        self.stack.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
        self.stack.push(Frame {
            node: self.root.node(store, id)?,
            position: 0,
        });
        Ok(())
    }

    fn next<S: Read>(&mut self, store: &mut S) -> Result<Option<Record>, S::Error> {
        while let Some(frame) = self.stack.last_mut() {
            let position = frame.position;
            frame.position += 1;
            if frame.node.leaf() {
                if let Some(entry) = frame.node.entries.get(position) {
                    return self.root.record(store, entry).map(Some);
                }
                self.stack.pop();
            } else if position > 2 * frame.node.entries.len() {
                self.stack.pop();
            } else if position % 2 == 0 {
                let child = frame.node.children[position / 2];
                self.push(store, child)?;
            } else {
                return self
                    .root
                    .record(store, &frame.node.entries[position / 2])
                    .map(Some);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_shape_obeys_occupancy_at_all_representable_heights() {
        fn minimum(height: usize) -> u64 {
            let mut count = DEGREE as u64 - 1;
            for _ in 0..height {
                count = count
                    .saturating_mul(DEGREE as u64)
                    .saturating_add(DEGREE as u64 - 1);
            }
            count
        }
        fn check(count: u64, height: usize, root: bool) {
            if height == 0 {
                assert!(count <= MAX_ENTRIES as u64);
                assert!(root || count >= DEGREE as u64 - 1);
                return;
            }
            let arity = children(count, height, root);
            assert!(arity <= MAX_ENTRIES as u64 + 1);
            assert!(arity >= if root { 2 } else { DEGREE as u64 });
            let rest = count - (arity - 1);
            let low = rest / arity;
            let high = low + u64::from(!rest.is_multiple_of(arity));
            assert!(low >= minimum(height - 1));
            assert!(high <= maximum(height - 1));
            check(low, height - 1, false);
            if low != high {
                check(high, height - 1, false);
            }
        }
        for count in 0..10_000 {
            check(count, height(count), true);
        }
        for h in 1..=height(u64::MAX) {
            for count in [maximum(h - 1) + 1, maximum(h) - 1, maximum(h)] {
                check(count, height(count), true);
            }
        }
    }
}
