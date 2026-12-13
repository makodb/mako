//! Resumable construction in storage order, under one private undo mark.
use crate::codec::{Entry, Node, INLINE, MAX_ENTRIES, ROOT};
use crate::database::{fresh, Root};
use crate::rebuild::{children, height};
use crate::{Error, Id, Record, Result, Tree, Write};

/// An unfinished replacement belongs to one transaction and store. The owner
/// must finish it, cancel it, or roll back that transaction before doing other
/// work on the destination. Dropping this value does not commit or undo writes.
/// Each push consumes one record and retains only an unfinished path of nodes.
#[must_use = "finish or cancel the replacement before completing its transaction"]
pub struct RecordWriter<M> {
    mark: Option<M>,
    old: Root,
    replacement: Root,
    frames: Vec<Frame>,
    remaining: u64,
}

struct Frame {
    id: Id,
    node: Node,
    count: u64,
    height: usize,
    children: u64,
    position: u64,
}

impl Tree {
    /// Start a replacement with an exact record count. Calls to `push` must
    /// supply records in their existing storage order; no comparator runs.
    /// The destination is private and may be structurally incomplete until
    /// `finish`. A failure cancels all writes made by this replacement.
    pub fn begin_replace_records<S: Write>(
        &self,
        store: &mut S,
        count: u64,
    ) -> Result<RecordWriter<S::Mark>, S::Error> {
        let mark = store.savepoint().map_err(Error::Backend)?;
        let result = (|| {
            let old = self.load(store)?;
            let replacement = Root {
                format: 3,
                tree: *self,
                kind: old.kind,
                generation: fresh(store)?,
                bytes: 0,
            };
            replacement.store_metadata(store)?;
            let mut writer = RecordWriter {
                mark: Some(mark),
                old,
                replacement,
                frames: Vec::new(),
                remaining: count,
            };
            writer.push_frame(ROOT, count, height(count))?;
            writer.advance(store)?;
            Ok(writer)
        })();
        result.map_err(|error| undo(store, mark, error))
    }
}

impl<M: Copy> RecordWriter<M> {
    pub fn remaining(&self) -> u64 {
        self.remaining
    }

    pub fn push<S: Write<Mark = M>>(
        &mut self,
        store: &mut S,
        record: Record,
    ) -> Result<(), S::Error> {
        let result = (|| {
            self.check(store)?;
            if self.remaining == 0 {
                return Err(Error::Invalid("record source exceeds its declared count"));
            }
            crate::codec::record_lengths(record.key.len(), record.value.len())?;
            let id = fresh(store)?;
            if record.key.len() > INLINE {
                self.replacement.put_payload(store, 1, id, &record.key)?;
            }
            self.replacement.put_payload(store, 2, id, &record.value)?;
            let frame = self.frames.last_mut().expect("pending record frame");
            frame.node.entries.push(Entry::new(id, &record.key));
            if frame.height != 0 {
                frame.position += 1;
            }
            self.remaining -= 1;
            self.advance(store)
        })();
        result.map_err(|error| self.fail(store, error))
    }

    /// Complete the private tree and update allocation. This does not commit
    /// the enclosing transaction. Old snapshots retain their own generation.
    pub fn finish<S: Write<Mark = M>>(&mut self, store: &mut S) -> Result<(), S::Error> {
        let result = (|| {
            self.check(store)?;
            if self.remaining != 0 {
                return Err(Error::Invalid(
                    "record source is shorter than its declared count",
                ));
            }
            assert!(
                self.frames.is_empty(),
                "completed tree has no unfinished nodes"
            );
            let tree = self.replacement.tree;
            tree.retire(store, &self.old)?;
            let size = tree.database.page_size(store)?.unwrap_or(4096);
            let current = tree.load(store)?;
            tree.database.resize_allocation(
                store,
                crate::capacity::pages(self.old.bytes, size)?,
                crate::capacity::pages(current.bytes, size)?,
            )?;
            store
                .release(self.mark.expect("active replacement"))
                .map_err(Error::Backend)?;
            self.mark = None;
            Ok(())
        })();
        result.map_err(|error| self.fail(store, error))
    }

    pub fn cancel<S: Write<Mark = M>>(&mut self, store: &mut S) -> Result<(), S::Error> {
        let Some(mark) = self.mark.take() else {
            return Ok(());
        };
        self.frames.clear();
        let rollback = store.rollback_to(mark).map_err(Error::Backend);
        let release = store.release(mark).map_err(Error::Backend);
        match (rollback, release) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(operation), Err(cleanup)) => Err(Error::Cleanup {
                operation: Box::new(operation),
                cleanup: Box::new(cleanup),
            }),
        }
    }

    pub(crate) fn fail<S: Write<Mark = M>>(
        &mut self,
        store: &mut S,
        error: Error<S::Error>,
    ) -> Error<S::Error> {
        self.frames.clear();
        match self.mark.take() {
            Some(mark) => undo(store, mark, error),
            None => error,
        }
    }

    fn check<S: Write<Mark = M>>(&self, store: &mut S) -> Result<(), S::Error> {
        if self.mark.is_none() {
            return Err(Error::Invalid("record replacement is closed"));
        }
        if self.replacement.tree.load(store)?.generation != self.replacement.generation {
            return Err(Error::Invalid("record replacement generation changed"));
        }
        Ok(())
    }

    fn push_frame<E>(&mut self, id: Id, count: u64, height: usize) -> Result<(), E> {
        self.frames.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
        let mut node = Node::default();
        node.entries
            .try_reserve_exact(MAX_ENTRIES)
            .map_err(|_| Error::OutOfMemory)?;
        let children = if height == 0 {
            0
        } else {
            children(count, height, id == ROOT)
        };
        node.children
            .try_reserve_exact(children as usize)
            .map_err(|_| Error::OutOfMemory)?;
        self.frames.push(Frame {
            id,
            node,
            count,
            height,
            children,
            position: 0,
        });
        Ok(())
    }

    // Flush completed nodes and descend to the next record. An input record
    // can complete several ancestors, but no already completed subtree is read
    // or rebuilt when the caller resumes the next batch.
    fn advance<S: Write<Mark = M>>(&mut self, store: &mut S) -> Result<(), S::Error> {
        while let Some(frame) = self.frames.last_mut() {
            if frame.height == 0 {
                if (frame.node.entries.len() as u64) < frame.count {
                    return Ok(());
                }
            } else if frame.position < 2 * frame.children - 1 {
                if frame.position % 2 == 1 {
                    return Ok(());
                }
                let position = frame.position / 2;
                let remaining = frame.count - (frame.children - 1);
                let count =
                    remaining / frame.children + u64::from(position < remaining % frame.children);
                let height = frame.height - 1;
                let child = fresh(store)?;
                frame.node.children.push(child);
                frame.position += 1;
                self.push_frame(child, count, height)?;
                continue;
            }
            self.replacement.put_node(store, frame.id, &frame.node)?;
            self.frames.pop();
        }
        Ok(())
    }
}

pub(crate) fn undo<S: Write>(
    store: &mut S,
    mark: S::Mark,
    mut operation: Error<S::Error>,
) -> Error<S::Error> {
    for cleanup in [store.rollback_to(mark), store.release(mark)] {
        if let Err(error) = cleanup {
            operation = Error::Cleanup {
                operation: Box::new(operation),
                cleanup: Box::new(Error::Backend(error)),
            };
        }
    }
    operation
}
