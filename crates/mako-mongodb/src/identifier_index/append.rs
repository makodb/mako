//! Append a sorted group to a primary index under the same transaction and
//! write gate that checked its range. Secondary indexes remain per-record.
use super::*;

pub(crate) struct Append {
    root: Root,
    entries: Vec<Entry>,
    filled: usize,
}

impl Append {
    pub(crate) fn push_record(&mut self, record: Vec<u8>) {
        self.entries[self.filled].record = record;
        self.filled += 1;
    }
}

impl Tree<'_, '_> {
    pub(crate) fn prepare_append<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a Bson>,
    ) -> Result<Option<Append>> {
        let Some(root) = self.root()?.filter(|r| r.ready && r.after.is_none()) else {
            return Ok(None);
        };
        let mut entries = Vec::with_capacity(ids.size_hint().0);
        let mut previous = None;
        for id in ids {
            // Use the same full keys as point lookup, even when the stored
            // prefix is truncated. Leave errors to the normal ordered path.
            let Ok(key) = self.identifier_key(id) else {
                return Ok(None);
            };
            if let Some(last) = previous {
                if last >= key {
                    return Ok(None);
                }
            } else {
                let mut current = root.id;
                let mut depth = 0;
                while current != NIL {
                    depth += 1;
                    if depth > 128 {
                        return Err(invalid());
                    }
                    let next = self.node(current)?.right;
                    if next == NIL && self.compare(current, &key)? != Ordering::Less {
                        return Ok(None);
                    }
                    current = next;
                }
            }
            entries.push(Entry::primary(&key, &[]));
            previous = Some(key);
        }
        Ok(Some(Append {
            root,
            entries,
            filled: 0,
        }))
    }

    pub(crate) fn finish_append(&mut self, mut append: Append) -> Result<()> {
        if append.filled != append.entries.len() {
            return Err(invalid());
        }
        let (pivot, rest) = append.entries.split_first().ok_or_else(invalid)?;
        let right = self.build_sorted(rest)?;
        append.root.id = self.join(append.root.id, pivot, right, 0)?;
        self.save_root(&append.root)
    }

    fn build_sorted(&mut self, entries: &[Entry]) -> Result<Id> {
        if entries.is_empty() {
            return Ok(NIL);
        }
        let middle = entries.len() / 2;
        let left = self.build_sorted(&entries[..middle])?;
        let right = self.build_sorted(&entries[middle + 1..])?;
        self.create_node(&entries[middle], left, right)
    }

    // Descend the taller tree until the pivot can join two balanced
    // subtrees. Each ancestor then grows by at most one level.
    fn join(&mut self, left: Id, pivot: &Entry, right: Id, depth: usize) -> Result<Id> {
        if depth > 128 {
            return Err(invalid());
        }
        let mut a = self.node(left)?;
        let mut b = self.node(right)?;
        if a.height > b.height + 1 {
            a.right = self.join(a.right, pivot, right, depth + 1)?;
            self.balance(left, a)
        } else if b.height > a.height + 1 {
            b.left = self.join(left, pivot, b.left, depth + 1)?;
            self.balance(right, b)
        } else {
            self.create_node(pivot, left, right)
        }
    }
}
