//! One catalog replacement, including every resumed tree and its metadata.
use crate::record_writer::undo;
use crate::{Database, Error, ImportFormat, ImportTree, Record, RecordWriter, Result, Write};

/// The owner supplies complete trees in metadata order and retains the same
/// exclusive destination transaction across calls. Finish each tree, then the
/// catalog. Failure or cancellation restores the entire previous catalog.
#[must_use = "finish or cancel the replacement before completing its transaction"]
pub struct CatalogWriter<M> {
    mark: Option<M>,
    database: Database,
    page_size: u32,
    allocated_pages: Option<u32>,
    trees: Vec<ImportTree>,
    position: usize,
    current: Option<RecordWriter<M>>,
}

impl Database {
    pub fn begin_replace_contents<S: Write>(
        &self,
        store: &mut S,
        trees: &[ImportTree],
        format: ImportFormat,
        cookies: &[(u32, i64)],
    ) -> Result<CatalogWriter<S::Mark>, S::Error> {
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(trees.len())
            .map_err(|_| Error::OutOfMemory)?;
        owned.extend_from_slice(trees);
        let mark = store.savepoint().map_err(Error::Backend)?;
        self.prepare_replace_contents(store, trees, format, cookies)
            .map_err(|error| undo(store, mark, error))?;
        Ok(CatalogWriter {
            mark: Some(mark),
            database: *self,
            page_size: format.page_size,
            allocated_pages: format.allocated_pages,
            trees: owned,
            position: 0,
            current: None,
        })
    }
}

impl<M: Copy> CatalogWriter<M> {
    pub fn push<S: Write<Mark = M>>(
        &mut self,
        store: &mut S,
        root: i64,
        record: Record,
    ) -> Result<(), S::Error> {
        let result = self
            .writer(store, root)
            .and_then(|writer| writer.push(store, record));
        result.map_err(|error| self.fail(store, error))
    }

    pub fn finish_tree<S: Write<Mark = M>>(
        &mut self,
        store: &mut S,
        root: i64,
    ) -> Result<(), S::Error> {
        let result = self
            .writer(store, root)
            .and_then(|writer| writer.finish(store));
        result.map_err(|error| self.fail(store, error))?;
        self.current = None;
        self.position += 1;
        Ok(())
    }

    /// Complete allocation accounting and release only this import's mark.
    /// The caller still owns commit or rollback of the surrounding transaction.
    pub fn finish<S: Write<Mark = M>>(&mut self, store: &mut S) -> Result<(), S::Error> {
        let result = (|| {
            let mark = self
                .mark
                .ok_or(Error::Invalid("catalog replacement is closed"))?;
            if self.position != self.trees.len() {
                return Err(Error::Invalid("catalog replacement has unfinished trees"));
            }
            self.database
                .rebase_allocation(store, self.page_size, store.maximum_pages())?;
            if let Some(allocated) = self.allocated_pages {
                let mut usage = self.database.allocation(store)?;
                if allocated < usage.used {
                    return Err(Error::Invalid(
                        "import allocation is smaller than live contents",
                    ));
                }
                if allocated > store.maximum_pages().min(crate::MAX_PAGE_COUNT) {
                    return Err(Error::Full);
                }
                if allocated != usage.allocated {
                    usage.allocated = allocated;
                    self.database.store_allocation(store, usage)?;
                }
            }
            store.release(mark).map_err(Error::Backend)?;
            self.mark = None;
            Ok(())
        })();
        result.map_err(|error| self.fail(store, error))
    }

    pub fn cancel<S: Write<Mark = M>>(&mut self, store: &mut S) -> Result<(), S::Error> {
        let Some(mark) = self.mark.take() else {
            return Ok(());
        };
        self.current = None;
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
        self.current = None;
        match self.mark.take() {
            Some(mark) => undo(store, mark, error),
            None => error,
        }
    }

    fn writer<S: Write<Mark = M>>(
        &mut self,
        store: &mut S,
        root: i64,
    ) -> Result<&mut RecordWriter<M>, S::Error> {
        if self.mark.is_none() {
            return Err(Error::Invalid("catalog replacement is closed"));
        }
        let tree = self
            .trees
            .get(self.position)
            .filter(|tree| tree.id == root)
            .ok_or(Error::Invalid("catalog replacement tree order"))?;
        if self.current.is_none() {
            self.current = Some(
                self.database
                    .tree(root)
                    .begin_replace_records(store, tree.records)?,
            );
        }
        Ok(self.current.as_mut().expect("current import tree"))
    }
}
