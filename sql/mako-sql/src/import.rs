use super::{Session, Source};
use crate::kv::{sql_error, Failure, Writer};
use mako_kv::staged::Savepoint;
use mako_sql_storage::{CatalogWriter, ImportFormat, ImportTree, Kind, Record};
use std::collections::BTreeMap;
use turso_core::storage::logical::{
    self, AutoVacuumMode, Cookie, ImportMetadata, RawRecord, RecordImport,
};
use turso_core::types::{IOResult, IOResultOr};
use turso_core::{LimboError, Result};

impl Session {
    pub(crate) fn export_catalog(&self) -> Result<ImportMetadata> {
        self.read(|store, database| {
            let trees = database
                .export_trees(store)?
                .into_iter()
                .map(|tree| turso_core::storage::logical::ImportTree {
                    root: tree.id,
                    index: tree.kind == Kind::Index,
                    records: tree.records,
                })
                .collect();
            let cookies = [
                Cookie::SchemaVersion,
                Cookie::DatabaseFormat,
                Cookie::DefaultPageCacheSize,
                Cookie::DatabaseTextEncoding,
                Cookie::UserVersion,
                Cookie::ApplicationId,
            ]
            .into_iter()
            .map(|cookie| {
                database
                    .read_cookie(store, cookie as u32)
                    .map(|value| (cookie, value))
            })
            .collect::<mako_sql_storage::Result<Vec<_>, Failure>>()?;
            Ok(ImportMetadata {
                trees,
                page_size: database.page_size(store)?.unwrap_or(4096),
                allocated_pages: Some(database.page_usage(store)?.allocated.max(1)),
                auto_vacuum: AutoVacuumMode::from(database.auto_vacuum(store)? as u8),
                cookies,
            })
        })
    }

    pub(crate) fn replace_catalog(
        &self,
        metadata: &ImportMetadata,
        source: &mut dyn RecordImport,
    ) -> Result<()> {
        let mut import = self.begin_catalog_import(metadata)?;
        let result = (|| {
            for tree in &metadata.trees {
                for _ in 0..tree.records {
                    let record = source.next_record(tree.root)?.ok_or_else(|| {
                        LimboError::InvalidArgument(
                            "record source is shorter than its declared count".into(),
                        )
                    })?;
                    import.push_record(tree.root, &record)?;
                }
                if source.next_record(tree.root)?.is_some() {
                    return Err(LimboError::InvalidArgument(
                        "record source exceeds its declared count".into(),
                    ));
                }
                import.complete_tree(tree.root)?;
            }
            import.complete()
        })();
        match result {
            Ok(()) => Ok(()),
            Err(operation) => match import.cancel_import() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(sql_error(mako_sql_storage::Error::Cleanup {
                    operation: Box::new(mako_sql_storage::Error::Backend(Failure::Sql(operation))),
                    cleanup: Box::new(mako_sql_storage::Error::Backend(Failure::Sql(cleanup))),
                })),
            },
        }
    }

    pub(super) fn begin_catalog_import(&self, metadata: &ImportMetadata) -> Result<Import> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        state.no_import()?;
        if self.readonly {
            return Err(LimboError::ReadOnly);
        }
        let plan = Plan::new(metadata)?;
        self.capture(&mut state)?;
        if !state.catalog(self.catalog_id).sql_write {
            return Err(LimboError::InvalidArgument(
                "catalog import requires an admitted writer".into(),
            ));
        }
        state.advance()?;
        let token = state.generation;
        let Source::Active(writer) = &mut state.source else {
            return Err(LimboError::InternalError(
                "catalog import lost its admitted writer".into(),
            ));
        };
        let writer = self
            .database
            .catalog
            .begin_replace_contents(writer, &plan.roots, plan.format, &plan.cookies)
            .map_err(|error| {
                state.storage_error(&error);
                sql_error(error)
            })?;
        state.active_import = Some(token);
        Ok(Import {
            session: self.clone(),
            writer: Some(writer),
            token,
            kinds: plan.kinds,
            format: plan.format,
            cleanup_failed: false,
        })
    }
}

struct Plan {
    roots: Vec<ImportTree>,
    kinds: BTreeMap<i64, Kind>,
    cookies: Vec<(u32, i64)>,
    format: ImportFormat,
}
impl Plan {
    fn new(metadata: &ImportMetadata) -> Result<Self> {
        let mut header = BTreeMap::new();
        for &(cookie, value) in &metadata.cookies {
            if header.insert(cookie as u32, value).is_some() {
                return Err(LimboError::InvalidArgument(
                    "duplicate import cookie".into(),
                ));
            }
        }
        if header.get(&(Cookie::DatabaseTextEncoding as u32)) != Some(&1) {
            return Err(LimboError::InvalidArgument(
                "logical import requires UTF-8 encoding metadata".into(),
            ));
        }
        if !matches!(header.get(&(Cookie::DatabaseFormat as u32)), Some(1..=4)) {
            return Err(LimboError::InvalidArgument(
                "logical import requires SQLite schema format metadata".into(),
            ));
        }
        let roots: Vec<_> = metadata
            .trees
            .iter()
            .map(|tree| ImportTree {
                id: tree.root,
                kind: if tree.index { Kind::Index } else { Kind::Table },
                records: tree.records,
            })
            .collect();
        let kinds = roots.iter().map(|tree| (tree.id, tree.kind)).collect();
        let cookies = metadata
            .cookies
            .iter()
            .map(|(cookie, value)| (*cookie as u32, *value))
            .collect();
        let auto_vacuum = match metadata.auto_vacuum {
            AutoVacuumMode::None => mako_sql_storage::AutoVacuum::None,
            AutoVacuumMode::Full => mako_sql_storage::AutoVacuum::Full,
            AutoVacuumMode::Incremental => mako_sql_storage::AutoVacuum::Incremental,
        };
        Ok(Self {
            roots,
            kinds,
            cookies,
            format: ImportFormat {
                page_size: metadata.page_size,
                allocated_pages: metadata.allocated_pages,
                auto_vacuum,
            },
        })
    }
}

pub(super) struct Import {
    session: Session,
    writer: Option<CatalogWriter<Savepoint>>,
    token: u64,
    kinds: BTreeMap<i64, Kind>,
    format: ImportFormat,
    cleanup_failed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Continue,
    Finish,
    Cancel,
}

impl Import {
    fn push_record(&mut self, root: i64, record: &RawRecord) -> Result<()> {
        let kind = self.kinds.get(&root).copied();
        self.apply(Action::Continue, |import, writer| {
            let stored = match (kind, record.rowid) {
                (Some(Kind::Table), Some(rowid)) => Record {
                    key: mako_sql_storage::rowid_key(rowid).to_vec(),
                    value: record.record.get_payload().to_vec(),
                },
                (Some(Kind::Index), None) => Record {
                    key: record.record.get_payload().to_vec(),
                    value: Vec::new(),
                },
                _ => return Err(mako_sql_storage::Error::Corrupt("import record kind")),
            };
            import.push(writer, root, stored)
        })
    }
    fn complete_tree(&mut self, root: i64) -> Result<()> {
        self.apply(Action::Continue, |import, writer| {
            import.finish_tree(writer, root)
        })
    }
    fn complete(&mut self) -> Result<()> {
        self.apply(Action::Finish, |import, writer| import.finish(writer))
    }
    fn cancel_import(&mut self) -> Result<()> {
        if self.cleanup_failed {
            return Err(LimboError::InternalError(
                "failed import cleanup requires transaction rollback".into(),
            ));
        }
        if self.writer.is_none() {
            return Ok(());
        }
        self.apply(Action::Cancel, |import, writer| import.cancel(writer))
    }
    fn apply(
        &mut self,
        action: Action,
        operation: impl FnOnce(
            &mut CatalogWriter<Savepoint>,
            &mut Writer,
        ) -> mako_sql_storage::Result<(), Failure>,
    ) -> Result<()> {
        let mut state = self.session.lock_state()?;
        state.healthy()?;
        if self.writer.is_none() || state.active_import != Some(self.token) {
            // An outer rollback invalidates this owner. In particular, Drop
            // must never undo a replacement started by a later transaction.
            self.writer = None;
            return Err(LimboError::InvalidArgument(
                "catalog import owner is no longer active".into(),
            ));
        }
        self.session.select_catalog(&mut state)?;
        state.advance()?;
        let Source::Active(writer) = &mut state.source else {
            return Err(LimboError::InternalError(
                "catalog import lost its transaction".into(),
            ));
        };
        let import = self.writer.as_mut().expect("active import owner");
        let result = operation(import, writer);
        let result = match result {
            Ok(()) => Ok(()),
            Err(mut error) => {
                self.cleanup_failed = action == Action::Cancel
                    || matches!(error, mako_sql_storage::Error::Cleanup { .. });
                if action != Action::Cancel {
                    if let Err(cleanup) = import.cancel(writer) {
                        self.cleanup_failed = true;
                        error = mako_sql_storage::Error::Cleanup {
                            operation: Box::new(error),
                            cleanup: Box::new(cleanup),
                        };
                    }
                }
                Err(error)
            }
        };
        if result.is_err() || action != Action::Continue {
            self.writer = None;
            // Failed cleanup keeps publication blocked until outer rollback.
            if !self.cleanup_failed {
                state.active_import = None;
            }
        }
        if result.is_ok() && action == Action::Finish {
            let catalog = state.catalog(self.session.catalog_id);
            let mut format = catalog.format;
            format.observe(Some(self.format.page_size));
            format.auto_vacuum = self.format.auto_vacuum;
            catalog.vacuum_format = Some(format);
        }
        result.map_err(|error| {
            state.storage_error(&error);
            sql_error(error)
        })
    }
}

impl logical::CatalogImport for Import {
    fn push(&mut self, root: i64, record: &RawRecord) -> IOResultOr<()> {
        Ok(IOResult::Done(self.push_record(root, record)?))
    }
    fn finish_tree(&mut self, root: i64) -> IOResultOr<()> {
        Ok(IOResult::Done(self.complete_tree(root)?))
    }
    fn finish(&mut self) -> IOResultOr<()> {
        Ok(IOResult::Done(self.complete()?))
    }
    fn cancel(&mut self) -> Result<()> {
        self.cancel_import()
    }
}
impl Drop for Import {
    fn drop(&mut self) {
        let _ = self.cancel_import();
    }
}
