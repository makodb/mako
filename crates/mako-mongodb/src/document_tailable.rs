//! A capped scan can pause at EOF. Keep the last physical key visited,
//! including skipped and nonmatching records. No transaction, snapshot,
//! catalog gate or cursor-registry lock survives an awaitData wait.
use super::{Context, Cursor, CursorSource, DocumentTransaction, Duration, Error, Instant, Result};
use crate::{
    cursor_batch::Budget,
    explain::{advanced, Advanced},
    storage::Scan,
};
use bson::{Document, Uuid};

pub(super) struct State {
    id: [u8; 12],
    uuid: Uuid,
    empty: bool,
    exhausted: bool,
    await_data: bool,
    show_record: bool,
    return_key: bool,
}

fn record_id(key: &[u8]) -> Result<i64> {
    let bytes = key
        .get(17..)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| Error::new(1, "InternalError", "invalid capped record address"))?;
    Ok(i64::from_be_bytes(bytes))
}

impl State {
    pub(super) fn new((id, uuid, empty): ([u8; 12], Uuid, bool), command: &Document) -> Self {
        Self {
            id,
            uuid,
            empty,
            exhausted: false,
            await_data: command.get_bool("awaitData") == Ok(true),
            show_record: command.get_bool("showRecordId") == Ok(true),
            return_key: command.get_bool("returnKey") == Ok(true),
        }
    }

    pub(super) fn dropped(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        collection: &str,
    ) -> Result<Error> {
        let uuid = self.uuid;
        let name = match tx.resolve_collection_name(db, &crate::index_catalog::Target::Uuid(uuid)) {
            Ok(name) => name,
            Err(e) if e.code == 26 => None,
            Err(e) => return Err(e),
        };
        let message = if let Some(renamed) = name.filter(|name| name != collection) {
            format!("collection renamed from '{db}.{collection}' to '{db}.{renamed}'. UUID {uuid}")
        } else {
            format!("collection dropped. UUID {uuid}")
        };
        Ok(Error::new(175, "QueryPlanKilled", message))
    }

    fn lost(&self, key: &[u8]) -> Result<Error> {
        let position = record_id(key)?;
        let message = if self.exhausted {
            "failure to restore tailable cursor position"
        } else {
            "position in capped collection being deleted"
        };
        let error = Error::new(
            136,
            "CappedPositionLost",
            format!(
                "CollectionScan died due to {message}. Last seen record id: RecordId({position})"
            ),
        );
        // Restoring a partially consumed batch happens before execution.
        Ok(if self.exhausted {
            error
        } else {
            error.before_execution()
        })
    }
}

impl Cursor {
    pub(super) fn tail(&self) -> Option<&State> {
        match &self.source {
            CursorSource::Data { tail, .. } => tail.as_deref(),
            _ => None,
        }
    }

    pub(super) fn awaits_data(&self) -> bool {
        self.tail().is_some_and(|state| state.await_data)
    }

    pub(super) fn tail_page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        batch_size: usize,
        first: bool,
    ) -> Result<(Vec<Document>, bool)> {
        let CursorSource::Data {
            query,
            projection,
            after,
            pending,
            order,
            plan_eof,
            tail: Some(state),
            ..
        } = &mut self.source
        else {
            unreachable!()
        };
        if state.empty || *plan_eof {
            return Ok((Vec::new(), false));
        }
        if let Some(key) = after.as_deref() {
            if !tx.has_capped_position(key)? {
                return Err(state.lost(key)?);
            }
        }
        let size = batch_size.min(self.remaining.unwrap_or(usize::MAX));
        let mut rows = Vec::new();
        if size == 0 {
            return Ok((rows, false));
        }
        let mut budget = Budget::find(first);
        if let Some((_, row)) = pending.take() {
            budget.push(crate::codec::encode_reply(&row)?.len());
            rows.push(row);
        }
        if rows.len() < size {
            let mut last = after.clone().unwrap_or_default();
            let scan = Scan {
                order: *order,
                bounds: None,
                branches: None,
            };
            state.exhausted = tx.visit_documents_after(
                &self.database,
                &self.collection,
                after.as_deref(),
                scan,
                |key, document| {
                    last.clear();
                    last.extend_from_slice(key);
                    if !query.matches(&document)? {
                        return Ok(true);
                    }
                    advanced(Advanced::Match);
                    if self.skip > 0 {
                        self.skip -= 1;
                        return Ok(true);
                    }
                    advanced(Advanced::Select);
                    let mut row = if state.return_key {
                        Document::new()
                    } else {
                        projection.apply(document, query)?
                    };
                    if state.show_record && !state.return_key {
                        row.insert("$recordId", record_id(key)?);
                    }
                    advanced(Advanced::Project);
                    let bytes = crate::codec::encode_reply(&row)?.len();
                    if !budget.accepts(bytes) {
                        *pending = Some((key.to_vec(), row));
                        return Ok(false);
                    }
                    budget.push(bytes);
                    rows.push(row);
                    Ok(rows.len() < size)
                },
            )?;
            if !last.is_empty() {
                *after = Some(last);
            }
        }
        if let Some(remaining) = &mut self.remaining {
            *remaining -= rows.len();
        }
        let more = !state.exhausted && self.remaining != Some(0);
        Ok((rows, more))
    }

    pub(super) fn keep_at_eof(&self) -> bool {
        self.tail().is_some_and(|state| !state.empty)
    }
}

impl Context {
    pub(super) fn continue_cursor(
        &mut self,
        cursor: &mut Cursor,
        batch_size: usize,
        wait_until: Option<Instant>,
    ) -> Result<(Vec<Document>, bool)> {
        let Some(state) = cursor.tail().filter(|state| state.await_data) else {
            return self.page(cursor, batch_size);
        };
        let until = wait_until.unwrap_or_else(|| Instant::now() + Duration::from_secs(1));
        let store = self.engine.store.clone();
        let mut subscription = store.subscribe_capped(state.id);
        let mut resumed = false;
        loop {
            let (rows, more) = self.page(cursor, batch_size).map_err(|e| {
                if resumed && e.code == 175 {
                    e.with_context("Executor error during getMore")
                } else {
                    e
                }
            })?;
            if !more
                || !rows.is_empty()
                || !subscription
                    .wait(until)
                    .map_err(|e| e.with_context("Executor error during getMore"))?
            {
                cursor.touched = Instant::now();
                return Ok((rows, more));
            }
            resumed = true;
        }
    }
}
