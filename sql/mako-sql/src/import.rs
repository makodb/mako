use super::Session;
use crate::kv::Failure;
use mako_sql_storage::{ImportFormat, ImportTree, Kind, Record};
use turso_core::storage::logical::{AutoVacuumMode, Cookie, ImportMetadata, RecordImport};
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
        {
            let mut state = self.lock_state()?;
            state.healthy()?;
            if self.readonly {
                return Err(LimboError::ReadOnly);
            }
        }
        let mut header = std::collections::BTreeMap::new();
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
        let kinds: std::collections::BTreeMap<_, _> =
            roots.iter().map(|tree| (tree.id, tree.kind)).collect();
        let cookies: Vec<_> = metadata
            .cookies
            .iter()
            .map(|(cookie, value)| (*cookie as u32, *value))
            .collect();
        let mode = match metadata.auto_vacuum {
            AutoVacuumMode::None => mako_sql_storage::AutoVacuum::None,
            AutoVacuumMode::Full => mako_sql_storage::AutoVacuum::Full,
            AutoVacuumMode::Incremental => mako_sql_storage::AutoVacuum::Incremental,
        };
        self.write(|writer, database| {
            database.replace_contents(
                writer,
                &roots,
                ImportFormat {
                    page_size: metadata.page_size,
                    auto_vacuum: mode,
                },
                &cookies,
                |root, _| {
                    source
                        .next_record(root)
                        .map_err(|error| mako_sql_storage::Error::Backend(Failure::Sql(error)))?
                        .map(|record| {
                            let record = match (kinds[&root], record.rowid) {
                                (Kind::Table, Some(rowid)) => Record {
                                    key: mako_sql_storage::rowid_key(rowid).to_vec(),
                                    value: record.record.get_payload().to_vec(),
                                },
                                (Kind::Index, None) => Record {
                                    key: record.record.get_payload().to_vec(),
                                    value: Vec::new(),
                                },
                                _ => {
                                    return Err(mako_sql_storage::Error::Backend(Failure::Sql(
                                        LimboError::Corrupt("import record kind".into()),
                                    )))
                                }
                            };
                            Ok(record)
                        })
                        .transpose()
                },
            )
        })?;
        let mut state = self.lock_state()?;
        let catalog = state.catalog(self.catalog_id);
        let mut format = catalog.format;
        format.observe(Some(metadata.page_size));
        format.auto_vacuum = mode;
        // Only known commit publishes this format. Rollback or uncertainty must
        // not expose the replacement's cache alongside the old committed data.
        catalog.vacuum_format = Some(format);
        Ok(())
    }
}
