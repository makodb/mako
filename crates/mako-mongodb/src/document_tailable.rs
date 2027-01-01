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
    return_key: bool,
    clustered: bool,
    last_id: Option<bson::Bson>,
    past_bound: bool,
}

fn record_id(key: &[u8]) -> Result<i64> {
    let bytes = key
        .get(17..)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| Error::new(1, "InternalError", "invalid capped record address"))?;
    Ok(i64::from_be_bytes(bytes))
}

impl State {
    pub(super) fn new(info: crate::storage::TailInfo, command: &Document) -> Result<Self> {
        if info.clustered
            && !command
                .get_document("readConcern")
                .is_ok_and(|concern| concern.get_str("level") == Ok("majority"))
        {
            return Err(Error::new(
                6049203,
                "Location6049203",
                "A tailable cursor on a capped clustered collection requires majority read concern",
            ));
        }
        Ok(Self {
            id: info.id,
            uuid: info.uuid,
            empty: info.empty,
            exhausted: false,
            await_data: command.get_bool("awaitData") == Ok(true),
            return_key: command.get_bool("returnKey") == Ok(true),
            clustered: info.clustered,
            last_id: None,
            past_bound: false,
        })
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
        let position = if let Some(id) = self.last_id.as_ref() {
            use std::fmt::Write;
            let identifier = crate::collation::identifier_key(id)?;
            let bson::Bson::Binary(binary) =
                crate::clustered::record_id::encode(identifier.get("_id").unwrap())?
            else {
                unreachable!()
            };
            let mut text = String::with_capacity(2 * binary.bytes.len());
            for byte in binary.bytes {
                write!(text, "{byte:02x}").unwrap();
            }
            text
        } else {
            record_id(key)?.to_string()
        };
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
        self.wait_target().is_some()
    }

    fn wait_target(&self) -> Option<[u8; 12]> {
        if let CursorSource::Changes(stream) = &self.source {
            return Some(stream.id);
        }
        self.tail()
            .filter(|state| state.await_data)
            .map(|state| state.id)
    }

    pub(super) fn resume_token(&self) -> Option<Document> {
        match &self.source {
            CursorSource::Changes(stream) => Some(stream.token.clone()),
            _ => None,
        }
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
            let present = if let Some(id) = state.last_id.as_ref() {
                tx.get(&self.database, &self.collection, id)?.is_some()
            } else {
                tx.has_capped_position(key)?
            };
            if !present {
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
        if rows.len() < size && !state.past_bound {
            let mut last = after.clone().unwrap_or_default();
            let range = if state.clustered && query.has_clustered_range() {
                query.identifier_bounds()?
            } else {
                None
            };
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
                    if let Some(lower) = range
                        .as_ref()
                        .and_then(|r| r.intervals.first())
                        .map(|i| &i.lower)
                    {
                        let value = &key[13..];
                        if value < lower.key.as_ref()
                            || !lower.inclusive && value == lower.key.as_ref()
                        {
                            return Ok(true);
                        }
                    }
                    last.clear();
                    last.extend_from_slice(key);
                    if state.clustered {
                        state.last_id = document.get("_id").cloned();
                    }
                    // A clustered scan stops on the first record beyond its
                    // upper bound. Restoring that position is still required
                    // even when the record itself was never returned.
                    if let Some(upper) = range
                        .as_ref()
                        .and_then(|r| r.intervals.last())
                        .map(|i| &i.upper)
                    {
                        let value = &key[13..];
                        if value > upper.key.as_ref()
                            || !upper.inclusive && value == upper.key.as_ref()
                        {
                            state.past_bound = true;
                            return Ok(false);
                        }
                    }
                    if !query.matches(&document)? {
                        return Ok(true);
                    }
                    advanced(Advanced::Match);
                    if self.skip > 0 {
                        self.skip -= 1;
                        return Ok(true);
                    }
                    advanced(Advanced::Select);
                    let row = if state.return_key {
                        Document::new()
                    } else {
                        let id = if state.clustered {
                            None
                        } else {
                            Some(record_id(key)?)
                        };
                        projection.apply_record(document, query, id)?
                    };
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
        let Some(target) = cursor.wait_target() else {
            return self.page(cursor, batch_size);
        };
        let until = wait_until.unwrap_or_else(|| Instant::now() + Duration::from_secs(1));
        let store = self.engine.store.clone();
        let mut subscription = store.subscribe_capped(target);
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

#[cfg(test)]
mod tests {
    use crate::{
        document::{Context, Engine},
        storage::Store,
    };
    use bson::{doc, Document};

    #[test]
    fn tailable_scans_ignore_index_bounds_but_still_validate_their_types() {
        let mut context = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut run = |mut command: Document| {
            command.insert("$db", "metrics");
            context.execute(&command, 9)
        };
        let create = doc! {"create":"log", "capped":true, "size":8192};
        assert_eq!(run(create).get_f64("ok"), Ok(1.0));
        let insert = doc! {"insert":"log", "documents":[{"_id":12},{"_id":3},{"_id":88}]};
        assert_eq!(run(insert).get_f64("ok"), Ok(1.0));
        for bound in ["min", "max"] {
            let mut find = doc! {"find":"log", "tailable":true, "filter":{"_id":{"$ne":3}}};
            find.insert(bound, 16);
            assert_eq!(run(find.clone()).get_i32("code"), Ok(14));
            find.insert(bound, doc! {"_id":31});
            let reply = run(find);
            let cursor = reply.get_document("cursor").unwrap();
            assert_ne!(cursor.get_i64("id").unwrap(), 0);
            assert_eq!(
                cursor.get_array("firstBatch").unwrap(),
                &[
                    bson::Bson::Document(doc! {"_id":12}),
                    bson::Bson::Document(doc! {"_id":88}),
                ]
            );
        }
    }
}
