//! A detached snapshot and private changes can follow a logical session
//! between connections. Native workers and transactions stay on their owner
//! thread. Each storage operation gets a delta so an error rolls back just
//! that operation, including partial index maintenance.
use super::{Position, ReadSnapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound,
};
use sto_rocksdb::{Error, Result, MAX_COMMAND_BYTES, MAX_KEY_BYTES, MAX_OPERATIONS};

type Writes = BTreeMap<Vec<u8>, Option<Vec<u8>>>;

pub(in crate::storage) struct View {
    pub(in crate::storage) snapshot: ReadSnapshot,
    pub(in crate::storage) position: Position,
    table: u64,
    pub(in crate::storage) writes: Writes,
    // A drop or a new index can invalidate writes to untouched data keys.
    pub(in crate::storage) catalogs: BTreeSet<Vec<u8>>,
    bytes: usize,
}

impl View {
    pub(in crate::storage) fn new(table: u64, snapshot: ReadSnapshot, position: Position) -> Self {
        Self {
            snapshot,
            position,
            table,
            writes: Writes::new(),
            catalogs: BTreeSet::new(),
            bytes: 0,
        }
    }
}

pub(super) struct Overlay<'w> {
    pub(super) base: &'w mut View,
    delta: Writes,
    bytes: usize,
    count: usize,
    read_only: bool,
}

fn cost(key: &[u8], value: Option<&[u8]>) -> usize {
    22 + key.len() + value.map_or(0, |v| 4 + v.len())
}

impl<'w> Overlay<'w> {
    pub(super) fn new(base: &'w mut View, read_only: bool) -> Self {
        Self {
            bytes: base.bytes,
            count: base.writes.len(),
            base,
            delta: Writes::new(),
            read_only,
        }
    }

    fn check(&self, table: u64, key: &[u8]) -> Result<()> {
        if self.base.table != table {
            return Err(Error::UnknownTable(table));
        }
        if key.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    pub(super) fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Option<Vec<u8>>>> {
        self.check(table, key)?;
        if matches!(key.first(), Some(0 | 3)) && !self.base.catalogs.contains(key) {
            if self.base.catalogs.len() >= MAX_OPERATIONS {
                return Err(Error::TooLarge);
            }
            self.base.catalogs.insert(key.to_vec());
        }
        Ok(self
            .delta
            .get(key)
            .or_else(|| self.base.writes.get(key))
            .cloned())
    }

    pub(super) fn write(&mut self, table: u64, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.check(table, key)?;
        if self.read_only {
            return Err(Error::InvalidState(
                "write in a read-only storage operation",
            ));
        }
        let previous = self.delta.get(key).or_else(|| self.base.writes.get(key));
        let bytes =
            self.bytes - previous.map_or(0, |value| cost(key, value.as_deref())) + cost(key, value);
        let count = self.count + usize::from(previous.is_none());
        if bytes > MAX_COMMAND_BYTES || count > MAX_OPERATIONS {
            return Err(Error::TooLarge);
        }
        self.bytes = bytes;
        self.count = count;
        self.delta.insert(key.to_vec(), value.map(<[u8]>::to_vec));
        Ok(())
    }

    pub(super) fn apply(self) {
        self.base.writes.extend(self.delta);
        self.base.bytes = self.bytes;
    }

    // Merge private rows with a streaming native snapshot. Both a deletion
    // and a replacement suppress the snapshot row at that key. A visitor
    // stopping on a private row must also stop the native scan.
    pub(super) fn visit(
        &self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], &[u8]) -> bool,
        scan: impl FnOnce(&mut dyn FnMut(&[u8], &[u8]) -> bool) -> Result<()>,
    ) -> Result<()> {
        self.check(table, start)?;
        if let Some(end) = end {
            self.check(table, end)?;
            if start >= end {
                return Ok(());
            }
        }
        let range = (
            Bound::Included(start),
            end.map_or(Bound::Unbounded, Bound::Excluded),
        );
        let mut base = self.base.writes.range::<[u8], _>(range);
        let mut delta = self.delta.range::<[u8], _>(range);
        let mut base = std::iter::from_fn(|| {
            if reverse {
                base.next_back()
            } else {
                base.next()
            }
        })
        .peekable();
        let mut delta = std::iter::from_fn(|| {
            if reverse {
                delta.next_back()
            } else {
                delta.next()
            }
        })
        .peekable();
        let before = |a: &[u8], b: &[u8]| if reverse { a > b } else { a < b };
        let mut private = std::iter::from_fn(|| match (base.peek(), delta.peek()) {
            (Some((a, _)), Some((b, _))) if a == b => {
                base.next();
                delta.next()
            }
            (Some((a, _)), Some((b, _))) if before(a, b) => base.next(),
            (_, Some(_)) => delta.next(),
            _ => base.next(),
        })
        .peekable();
        let mut stopped = false;
        scan(&mut |key, value| {
            while let Some(&(k, v)) = private.peek() {
                if before(key, k) {
                    break;
                }
                private.next();
                if let Some(v) = v {
                    if !visitor(k, v) {
                        stopped = true;
                        return false;
                    }
                }
                if k.as_slice() == key {
                    return true;
                }
            }
            stopped = !visitor(key, value);
            !stopped
        })?;
        if !stopped {
            for (k, v) in private {
                if let Some(v) = v {
                    if !visitor(k, v) {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}
