//! A bounded export cannot infer completion from the number of durable rows.
//! Commit to the entire source before copying, then compare both images before
//! publishing the baseline. The source and destination use different page sizes.
use super::{engine, ownership::corrupt, redo, stored_table_id, Error, ErrorCode, Result, Store};
use mako_storage_api::{CheckpointPage, PersistentApplication, Worker};
use sha2::{Digest, Sha256};

fn scan<T>(
    tables: &[(u16, T)],
    mut page: impl FnMut(u16, &T, Option<&[u8]>) -> Result<CheckpointPage>,
    mut copy: impl FnMut(&[redo::Row]) -> Result<()>,
) -> Result<Option<[u8; 32]>> {
    let mut hash = Sha256::new();
    hash.update(b"MAKO-INITIAL-ROWS-01");
    let mut nonempty = false;
    for (table, handle) in tables {
        let mut after: Option<Vec<u8>> = None;
        loop {
            let batch = page(*table, handle, after.as_deref())?;
            if !batch.end && batch.rows.is_empty() {
                return Err(corrupt("bootstrap export made no progress"));
            }
            let mut rows = Vec::new();
            for row in batch.rows {
                if after.as_ref().is_some_and(|prior| prior >= &row.key) {
                    return Err(corrupt("bootstrap export key order"));
                }
                after = Some(row.key.clone());
                // Never inserted or removed before the log began. A timed
                // tombstone, in contrast, is a real row.
                if row.value.is_none() && row.commit_time.is_zero() {
                    continue;
                }
                hash.update(table.to_be_bytes());
                hash.update((row.key.len() as u64).to_be_bytes());
                hash.update(&row.key);
                hash.update(row.commit_time.to_be_bytes());
                hash.update([u8::from(row.value.is_some())]);
                if let Some(value) = &row.value {
                    hash.update((value.len() as u64).to_be_bytes());
                    hash.update(value);
                }
                nonempty = true;
                rows.push(redo::Row {
                    table: *table,
                    key: row.key,
                    value: row.value,
                    commit_time: row.commit_time,
                });
            }
            if !rows.is_empty() {
                copy(&rows)?;
            }
            if batch.end {
                break;
            }
        }
    }
    Ok(nonempty.then(|| hash.finalize().into()))
}

fn working_tables(store: &Store) -> Vec<(u16, mako_storage_api::Table)> {
    let mut tables = store
        .tables()
        .into_iter()
        .map(|(_, table)| (table.log_id, table.tree))
        .collect::<Vec<_>>();
    tables.sort_by_key(|(id, _)| *id);
    tables
}

fn nonempty() -> Error {
    Error::new(
        ErrorCode::Invalid,
        "replica must start with an empty working image",
    )
}

/// Use the export's definition of a row, including a timed delete even
/// when the table's live key count is zero. Stop at the first such page.
pub(super) fn require_empty(store: &Store) -> Result<()> {
    let tables = working_tables(store);
    if tables.is_empty() {
        return Ok(());
    }
    // The caller can still hold its loader. STO allows one worker per
    // thread, so inspect the same tables from a separate worker.
    let database = store.database.clone();
    std::thread::Builder::new()
        .name("mako-check-learner".into())
        .spawn(move || {
            let mut worker = database.worker().map_err(engine)?;
            scan(
                &tables,
                |_, tree, after| worker.checkpoint_page(tree, after, 128).map_err(engine),
                |_| Err(nonempty()),
            )
            .map(|_| ())
        })
        .map_err(super::storage)?
        .join()
        .map_err(|_| super::storage("learner row check panicked"))?
}

pub(super) fn export(
    store: &Store,
    worker: &mut Worker,
    application: &dyn PersistentApplication,
    allow: bool,
) -> Result<()> {
    let tables = working_tables(store);
    let mut read = |_, tree: &mako_storage_api::Table, after: Option<&[u8]>| {
        worker.checkpoint_page(tree, after, 128).map_err(engine)
    };
    let Some(source) = scan(&tables, &mut read, |_| Ok(()))? else {
        if application.pending_import().map_err(engine)?.is_some() {
            return Err(corrupt(
                "incomplete initial import needs its original source",
            ));
        }
        application
            .ensure_tables(&tables.iter().map(|(id, _)| *id).collect::<Vec<_>>())
            .map_err(engine)?;
        return Ok(());
    };
    if application.initial_state_id().map_err(engine)? == source {
        return Ok(());
    }
    if !allow {
        return Err(nonempty());
    }
    application.begin_import(source).map_err(engine)?;
    let copied = scan(&tables, read, |rows| {
        application.bootstrap(rows).map_err(engine)?;
        #[cfg(feature = "test-hooks")]
        sto_rocksdb::adoption_crash_point("seed-page");
        Ok(())
    })?;
    let mut ids = application
        .table_ids()
        .map_err(engine)?
        .into_iter()
        .map(|id| Ok((stored_table_id(id)?, ())))
        .collect::<Result<Vec<_>>>()?;
    ids.sort_unstable();
    let saved = scan(
        &ids,
        |id, _, after| application.page(id, after, 256).map_err(engine),
        |_| Ok(()),
    )?;
    if copied != Some(source) || saved != Some(source) {
        return Err(corrupt("initial import differs from its source"));
    }
    application.finish_import(source).map_err(engine)
}
