use crate::kv::{Failure, Writer};
use crate::{integrity, record, session::Session};
use mako_sql_storage::{AutoVacuum, Id, JournalPolicy, Kind, Read, Rows, Write};
use std::collections::BTreeMap;
use turso_core::storage::logical::{Tree, VacuumOptions, VacuumStart};
use turso_core::Result;

impl Session {
    pub(crate) fn vacuum_catalog(
        &self,
        roots: &[(i64, Tree)],
        options: VacuumOptions,
        before_rebuild: &dyn Fn(VacuumStart) -> Result<()>,
        check_interrupt: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let kinds: Vec<_> = roots
            .iter()
            .map(|(id, tree)| {
                (
                    *id,
                    match tree {
                        Tree::Table { .. } => Kind::Table,
                        Tree::Index { .. } | Tree::WithoutRowid { .. } => Kind::Index,
                    },
                )
            })
            .collect();
        let descriptors: BTreeMap<_, _> = roots.iter().map(|(id, tree)| (*id, tree)).collect();
        let (usage, size, mode) = self.write(|writer, database| {
            let wal = database.journal_policy(writer)? == JournalPolicy::Wal;
            before_rebuild(VacuumStart {
                clear_page_size_request: wal,
            })
            .map_err(|error| mako_sql_storage::Error::Backend(Failure::Sql(error)))?;
            let mut store = CheckedStore {
                writer,
                check_interrupt,
            };
            let compare = |id: i64, a: &[u8], b: &[u8]| {
                record::compare(
                    a,
                    b,
                    match descriptors[&id] {
                        Tree::Table { .. } => None,
                        Tree::Index { info } | Tree::WithoutRowid { info, .. } => Some(info),
                    },
                )
            };
            let current_size = database.page_size(&mut store)?.unwrap_or(4096);
            let size = if wal {
                current_size
            } else {
                options.page_size.unwrap_or(current_size)
            };
            let mode = match options.auto_vacuum {
                Some(turso_core::storage::logical::AutoVacuumMode::None) => AutoVacuum::None,
                Some(turso_core::storage::logical::AutoVacuumMode::Full) => AutoVacuum::Full,
                Some(turso_core::storage::logical::AutoVacuumMode::Incremental) => {
                    AutoVacuum::Incremental
                }
                None => database.auto_vacuum(&mut store)?,
            };
            let usage = database.vacuum_with_validation(
                &mut store,
                &kinds,
                size,
                mode,
                compare,
                |id, record| {
                    integrity::validate(record, descriptors[&id])
                        .map_err(|error| mako_sql_storage::Error::Backend(Failure::Sql(error)))
                },
            )?;
            Ok((usage, size, mode))
        })?;
        let mut state = self.lock_state()?;
        let catalog = state.catalog(self.catalog_id);
        let mut format = catalog.format;
        format.observe(Some(size));
        format.auto_vacuum = mode;
        format.maximum_pages = format.maximum_pages.max(usage.allocated);
        // A later cookie write or completion can fail. Keep the old public cache
        // until the original transaction has a known successful completion.
        catalog.vacuum_format = Some(format);
        Ok(())
    }
}

/// Poll during validation and copying without making cleanup interruptible.
struct CheckedStore<'a> {
    writer: &'a mut Writer,
    check_interrupt: &'a dyn Fn() -> Result<()>,
}
impl CheckedStore<'_> {
    fn check(&self) -> std::result::Result<(), Failure> {
        (self.check_interrupt)().map_err(Failure::Sql)
    }
}
impl Read for CheckedStore<'_> {
    type Error = Failure;
    fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Failure> {
        self.check()?;
        self.writer.get(key)
    }
    fn scan_prefix_batch(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        through: Option<&[u8]>,
    ) -> std::result::Result<Rows, Failure> {
        self.check()?;
        self.writer.scan_prefix_batch(prefix, after, through)
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> std::result::Result<Rows, Failure> {
        self.check()?;
        self.writer.scan_prefix_after(prefix, after, limit)
    }
}
impl Write for CheckedStore<'_> {
    type Mark = <Writer as Write>::Mark;
    fn maximum_pages(&self) -> u32 {
        self.writer.maximum_pages()
    }
    fn put(&mut self, key: &[u8], value: &[u8]) -> std::result::Result<(), Failure> {
        self.check()?;
        self.writer.put(key, value)
    }
    fn delete(&mut self, key: &[u8]) -> std::result::Result<(), Failure> {
        self.check()?;
        self.writer.delete(key)
    }
    fn allocate_id(&mut self) -> std::result::Result<Id, Failure> {
        self.check()?;
        self.writer.allocate_id()
    }
    fn savepoint(&mut self) -> std::result::Result<Self::Mark, Failure> {
        self.writer.savepoint()
    }
    fn rollback_to(&mut self, mark: Self::Mark) -> std::result::Result<(), Failure> {
        self.writer.rollback_to(mark)
    }
    fn release(&mut self, mark: Self::Mark) -> std::result::Result<(), Failure> {
        self.writer.release(mark)
    }
}
