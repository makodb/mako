//! Multi-namespace writes execute eagerly; their cursor owns only result BSON.
use super::*;
use crate::catalog::SnapshotWriter;
use crate::replica::{
    participant::{Attempt, Participant},
    Node,
};

#[path = "bulk_write_parse.rs"]
mod parse;
use parse::{Operation, Request};

#[derive(Default)]
struct Summary {
    errors: usize,
    inserted: i64,
    matched: i64,
    modified: i64,
    upserted: i64,
    deleted: i64,
}

struct Outcome {
    count: i64,
    modified: i64,
    inserted: Option<Bson>,
}

impl Outcome {
    fn saved(self) -> Document {
        let mut row = doc! {"count":self.count,"modified":self.modified};
        if let Some(id) = self.inserted {
            row.insert("inserted", id);
        }
        row
    }
    fn recover(mut row: Document) -> Result<Self> {
        let invalid = || Error::new(1, "InternalError", "invalid bulk write statement history");
        Ok(Self {
            count: row.get_i64("count").map_err(|_| invalid())?,
            modified: row.get_i64("modified").map_err(|_| invalid())?,
            inserted: row.remove("inserted"),
        })
    }
}

struct Replies {
    summary: Summary,
    writer: SnapshotWriter,
    errors_only: bool,
}

impl Replies {
    fn append(&mut self, index: usize, kind: &str, outcome: Result<Outcome>) -> Result<bool> {
        let failed = outcome.is_err();
        let row = match outcome {
            Ok(outcome) => {
                match kind {
                    "insert" => self.summary.inserted += outcome.count,
                    "delete" => self.summary.deleted += outcome.count,
                    _ => {
                        self.summary.modified += outcome.modified;
                        if outcome.inserted.is_some() {
                            self.summary.upserted += 1;
                        } else {
                            self.summary.matched += outcome.count;
                        }
                    }
                }
                let mut row = doc! {"ok": 1.0, "idx": index as i32, "n": count(outcome.count)};
                if kind == "update" {
                    row.insert("nModified", count(outcome.modified));
                }
                if let Some(id) = outcome.inserted {
                    row.insert("upserted", doc! {"_id": id});
                }
                row
            }
            Err(error) => {
                if matches!(error.code, 50 | 11600 | 11601) {
                    return Err(error);
                }
                let row = error.bulk_write_result(index, kind == "update", self.summary.errors);
                self.summary.errors += 1;
                row
            }
        };
        if failed || !self.errors_only {
            self.writer.push(&row)?;
        }
        Ok(failed)
    }

    fn stop_at_limit(&mut self, index: usize) -> Result<bool> {
        if self.writer.bytes() < 30 * 1024 * 1024 {
            return Ok(false);
        }
        // This pre-operation failure has no update-specific nModified field.
        self.append(
            index,
            "limit",
            Err(Error::new(
                146,
                "ExceededMemoryLimit",
                "BulkWrite response size exceeded limit (31457280 bytes)",
            )),
        )?;
        Ok(true)
    }
}

fn count(value: i64) -> Bson {
    i32::try_from(value)
        .map(Bson::Int32)
        .unwrap_or(Bson::Int64(value))
}

impl Context {
    pub(super) fn bulk_write(&mut self, command: &Document) -> Result<Document> {
        self.bulk_write_with_retry(command, None)
    }

    pub(super) fn bulk_write_with_retry(
        &mut self,
        command: &Document,
        retry: Option<(&Node, Attempt<'_>, &Document)>,
    ) -> Result<Document> {
        let request = Request::parse(command)?;
        if request.help {
            return Ok(
                doc! {"help": "help for: bulkWrite command to apply inserts, updates and deletes in bulk", "ok": 1.0},
            );
        }
        // Authorize all operations before the first mutation, including
        // insert permission for upserts in another database.
        for op in &request.operations {
            let (db, coll) = request.namespaces[op.namespace];
            if crate::replica::active() {
                crate::replica::writable(db, coll)?;
            }
            crate::authorization::access::check_write(
                "bulkWrite",
                db,
                coll,
                op.kind,
                op.upsert,
                request.bypass_validation,
            )?;
        }
        crate::operation::set_deadline(request.deadline);
        if crate::router::active() {
            let mut seen = std::collections::HashSet::new();
            // An unused nsInfo entry has no authorized operation. It must
            // never grant a client the ability to create an unrelated DB.
            let used: std::collections::HashSet<_> =
                request.operations.iter().map(|op| op.namespace).collect();
            for (index, &(db, coll)) in request.namespaces.iter().enumerate() {
                if (used.contains(&index)
                    || crate::authorization::access::check_write(
                        "bulkWrite",
                        db,
                        coll,
                        "insert",
                        false,
                        false,
                    )
                    .is_ok())
                    && seen.insert(db)
                {
                    crate::router::register(&self.engine.store, &mut self.worker, db)?;
                }
            }
        }
        let entry;
        let mut owner;
        let mut statements = if let Some((node, attempt, original)) = retry {
            let statements =
                super::retry::statement_ids(original, "bulkWrite", request.operations.len())?;
            entry = node.participants.get(attempt.id)?;
            owner = Participant::checkout(&entry)?;
            owner.start_write(&self.engine.store, &mut self.worker, attempt)?;
            Some((attempt, statements, node.metrics.write()))
        } else {
            None
        };
        self.engine.store.await_write_access()?;
        let context = self.engine.store.expression_context();
        let mut replies = Replies {
            summary: Summary::default(),
            writer: SnapshotWriter::bulk_write()?,
            errors_only: request.errors_only,
        };
        let mut inserts: Option<std::ops::Range<usize>> = None;
        let mut retried = Vec::new();
        for (index, operation) in request.operations.iter().enumerate() {
            if let Some((attempt, ids, stats)) = &mut statements {
                if replies.stop_at_limit(index)? {
                    break;
                }
                let (database, collection) = request.namespaces[operation.namespace];
                let _timer = crate::server_admin::WriteTimer::start(database, collection);
                let outcome = if operation.multi {
                    stats.begin();
                    Err(Error::new(
                        72,
                        "InvalidOptions",
                        "Cannot use retryable writes with multi=true",
                    ))
                } else if database == "local" {
                    stats.begin();
                    Err(super::retry::local_error(collection))
                } else {
                    let kind = match operation.kind {
                        "insert" => "bulkWrite.insert",
                        "delete" => "bulkWrite.delete",
                        _ => "bulkWrite.update",
                    };
                    self.retry_statement(
                        *attempt,
                        ids[index],
                        kind,
                        stats,
                        (operation.kind == "insert").then_some(operation.namespace),
                        |ctx| {
                            ctx.bulk_operation(&request, operation, &context)
                                .map(Outcome::saved)
                        },
                    )
                    .and_then(|(row, replay)| {
                        if replay {
                            retried.push(ids[index]);
                        }
                        Outcome::recover(row)
                    })
                };
                if self.close_without_reply
                    || (replies.append(index, operation.kind, outcome)? && request.ordered)
                {
                    break;
                }
                continue;
            }
            if operation.kind == "insert" {
                if replies.stop_at_limit(index)? {
                    break;
                }
                if let Some(group) = inserts.as_mut() {
                    let previous = &request.operations[group.start];
                    if request.namespaces[previous.namespace]
                        == request.namespaces[operation.namespace]
                    {
                        group.end = index + 1;
                        continue;
                    }
                }
                if !self.flush_bulk_inserts(&request, &context, &mut inserts, &mut replies)? {
                    break;
                }
                inserts = Some(index..index + 1);
            } else {
                let _scripts = crate::javascript::Scope::enter(self.engine.parameters.scripting);
                if !self.flush_bulk_inserts(&request, &context, &mut inserts, &mut replies)? {
                    break;
                }
                if replies.stop_at_limit(index)? {
                    break;
                }
                let (database, collection) = request.namespaces[operation.namespace];
                let _timer = crate::server_admin::WriteTimer::start(database, collection);
                let outcome = self.bulk_operation(&request, operation, &context);
                if replies.append(index, operation.kind, outcome)? && request.ordered {
                    break;
                }
            }
        }
        self.flush_bulk_inserts(&request, &context, &mut inserts, &mut replies)?;
        let Replies {
            summary, writer, ..
        } = replies;
        let snapshot = if request.acknowledged {
            writer.finish()?
        } else {
            drop(writer);
            SnapshotWriter::bulk_write()?.finish()?
        };
        let mut cursor = Cursor {
            collation: crate::collation::current(),
            diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
            database: "admin".into(),
            collection: "$cmd.bulkWrite".into(),
            api: command::ApiParameters::from_validated(command),
            session: crate::session::Metadata::parse(command)?.id,
            generation: None,
            identifier: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            touched: Instant::now(),
            remaining_time: None,
        };
        let (batch, more) = self.page(&mut cursor, request.batch_size)?;
        let id = self.register_cursor(cursor, batch.len(), more)?;
        let mut reply = doc! {
            "cursor": {"id":id, "firstBatch":batch, "ns":"admin.$cmd.bulkWrite"},
            "nErrors": count(summary.errors as i64),
            "nInserted": count(summary.inserted),
            "nMatched": count(summary.matched),
            "nModified": count(summary.modified),
            "nUpserted": count(summary.upserted),
            "nDeleted": count(summary.deleted),
            "ok": 1.0,
        };
        if !retried.is_empty() {
            reply.insert("retriedStmtIds", retried);
        }
        Ok(reply)
    }

    fn flush_bulk_inserts(
        &mut self,
        request: &Request<'_>,
        context: &crate::expression::Context,
        pending: &mut Option<std::ops::Range<usize>>,
        replies: &mut Replies,
    ) -> Result<bool> {
        let Some(group) = pending.take() else {
            return Ok(true);
        };
        let (database, collection) = request.namespaces[request.operations[group.start].namespace];
        let _timer = crate::server_admin::WriteTimer::start(database, collection);
        let mut serialization_error = None;
        // Retryable statements, transactions and special collection paths
        // keep their per-statement execution and bookkeeping. Only combine
        // ordinary inserts sharing the same namespace.
        if group.len() > 1
            && request.deadline.is_none()
            && self.worker.transaction_number().is_none()
            && !crate::replica::active()
            && !crate::router::active()
            && database != "local"
            && !collection.starts_with("system.")
            && self
                .engine
                .store
                .write_series(&mut self.worker, database, collection)
                .is_ok_and(|series| series.is_none())
        {
            // This phase spans multiple storage batches. Avoid attributing
            // the entire phase to any single document in currentOp.
            let _phase = crate::operation::PhaseScope::enter(
                "bulkWrite",
                database,
                collection,
                doc! {"insert": request.operations[group.start].namespace as i32},
            )?;
            let documents = group.map(|i| {
                let doc = request.operations[i]
                    .document
                    .get_document("document")
                    .unwrap();
                (i, doc)
            });
            let completed = self.insert_documents(
                (database, collection),
                request.ordered,
                documents,
                request.bypass_timestamps,
                request.bypass_validation,
                |index, result| {
                    if serialization_error.is_none() {
                        let outcome = result.map(|()| Outcome {
                            count: 1,
                            modified: 0,
                            inserted: None,
                        });
                        serialization_error = replies.append(index, "insert", outcome).err();
                    }
                },
            )?;
            return serialization_error.map_or(Ok(completed), Err);
        }
        let mut can_continue = true;
        for index in group {
            let outcome = self.bulk_operation(request, &request.operations[index], context);
            if outcome
                .as_ref()
                .is_err_and(|error| matches!(error.code, 50 | 11600 | 11601))
            {
                return outcome.map(|_| false);
            }
            let failed = outcome.is_err();
            if serialization_error.is_none() {
                serialization_error = replies.append(index, "insert", outcome).err();
            }
            if failed && request.ordered {
                can_continue = false;
                break;
            }
        }
        // Insert results are serialized after the whole group has executed.
        if let Some(error) = serialization_error {
            return Err(error);
        }
        Ok(can_continue)
    }

    fn bulk_operation(
        &mut self,
        request: &Request<'_>,
        operation: &Operation<'_>,
        context: &crate::expression::Context,
    ) -> Result<Outcome> {
        if request
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(Error::new(
                50,
                "MaxTimeMSExpired",
                "operation exceeded time limit",
            ));
        }
        let (database, collection) = request.namespaces[operation.namespace];
        if database == "local" && self.engine.store.member_local().is_some() {
            return self.with_local(|ctx| ctx.bulk_operation(request, operation, context));
        }
        crate::profiler::writable(database, collection)?;
        if self.worker.transaction_number().is_some()
            && self.engine.store.read_transaction(&mut self.worker, |tx| {
                tx.check_transaction_write(database, collection, operation.kind)
            })?
        {
            return Err(Error::new(263,"OperationNotSupportedInTransaction",format!("Collection '{database}.{collection}' is a capped collection. Writes in transactions are not allowed on capped collections.")));
        }
        let document = operation.document;
        let _phase = crate::operation::PhaseScope::enter(
            "bulkWrite",
            database,
            collection,
            crate::operation_statement::bulk(
                document,
                operation.kind,
                operation.namespace,
                operation.multi,
                operation.upsert,
            ),
        )?;
        if operation.multi && document.get_document("sort").is_ok() {
            return Err(Error::new(
                9,
                "FailedToParse",
                "Cannot specify sort with multi=true",
            ));
        }
        if operation.kind == "insert" {
            let source = document.get_document("document").unwrap();
            if let Some(mut result) = self.engine.store.insert_measurements(
                &mut self.worker,
                database,
                collection,
                &[source],
                true,
            )? {
                if let Some((_, error)) = result.errors.pop() {
                    return Err(error);
                }
            } else {
                let prepared = self
                    .engine
                    .store
                    .prepare_insert(source, request.bypass_timestamps)?;
                self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.bypass_document_validation(request.bypass_validation);
                    tx.insert_prepared(database, collection, &prepared)
                })?;
            }
            return Ok(Outcome {
                count: 1,
                modified: 0,
                inserted: None,
            });
        }
        let _default = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, database, Some(collection))?
            .enter();
        let write = crate::find_modify::Write {
            database,
            collection,
            query: document.get_document("filter").unwrap(),
            update: document.get("updateMods"),
            array_filters: document.get_array("arrayFilters").ok().map(Vec::as_slice),
            sort: document.get_document("sort").ok(),
            hint: document.get("hint"),
            variables: request.variables,
            constants: document.get_document("constants").ok(),
            collation: document.get_document("collation").ok(),
            multi: operation.multi,
            upsert: operation.upsert,
            strict: request.strict,
            bypass_timestamps: request.bypass_timestamps,
            bypass_validation: request.bypass_validation,
            deadline: request.deadline,
        };
        if let Some((count, modified)) =
            write.measurements(&self.engine.store, &mut self.worker, context, true)?
        {
            return Ok(Outcome {
                count,
                modified,
                inserted: None,
            });
        }
        if operation.upsert {
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_collection(database, collection)
            })?;
        }
        let mut prepared = write.prepare(&self.engine.store, context)?;
        let executor = if operation.kind == "update" {
            "Plan executor error during update"
        } else {
            "Plan executor error during delete"
        };
        if !operation.multi {
            let applied =
                prepared.execute_with_context(&self.engine.store, &mut self.worker, executor)?;
            return Ok(Outcome {
                count: i64::from(applied.matched || applied.inserted.is_some()),
                modified: i64::from(applied.modified),
                inserted: applied.inserted,
            });
        }
        let mut cursor = self
            .engine
            .store
            .read_transaction(&mut self.worker, |tx| prepared.write_cursor(tx))
            .map_err(|error| error.with_executor_context(executor))?;
        if operation.kind == "update" {
            let mut outcome = Outcome {
                count: 0,
                modified: 0,
                inserted: None,
            };
            loop {
                let step = prepared
                    .update_multi(
                        &self.engine.store,
                        &mut self.worker,
                        &mut cursor,
                        operation.upsert && outcome.count == 0,
                    )
                    .map_err(|error| error.with_executor_context(executor))?;
                let Some(step) = step else {
                    break;
                };
                outcome.count += 1;
                outcome.modified += i64::from(step.modified);
                if let Some(id) = step.inserted {
                    outcome.inserted = Some(id);
                    break;
                }
            }
            Ok(outcome)
        } else {
            let mut cursor = prepared.delete_cursor(cursor, false)?;
            let mut deleted = 0;
            loop {
                let progress = cursor
                    .advance(&self.engine.store, &mut self.worker, database, collection)
                    .map_err(|error| error.with_executor_context(executor))?;
                deleted += progress.deleted as i64;
                if progress.done {
                    break;
                }
                std::thread::yield_now();
            }
            Ok(Outcome {
                count: deleted,
                modified: 0,
                inserted: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_batch(id: Bson, code: i32) {
        for ordered in [true, false] {
            let mut cx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
            let reply = cx.execute(
                &doc! {
                    "bulkWrite": 1, "$db": "admin", "ordered": ordered, "errorsOnly": false,
                    "nsInfo": [{"ns": "db.a"}, {"ns": "db.b"}],
                    "ops": [
                        {"insert": 0, "document": {"_id": 1}},
                        {"insert": 0, "document": {"_id": 2}},
                        {"insert": 0, "document": {"_id": id.clone()}},
                        {"insert": 0, "document": {"_id": 4}},
                        {"insert": 1, "document": {"_id": 5}},
                    ]
                },
                1,
            );
            assert_eq!(reply.get_i32("nInserted"), Ok(if ordered { 2 } else { 4 }));
            assert_eq!(reply.get_i32("nErrors"), Ok(1));
            let rows = reply
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            assert_eq!(rows.len(), if ordered { 3 } else { 5 });
            for (i, row) in rows.iter().enumerate() {
                let item = row.as_document().unwrap();
                assert_eq!(item.get_i32("idx"), Ok(i as i32));
                if i == 2 {
                    assert_eq!(item.get_i32("code"), Ok(code));
                } else {
                    assert_eq!(item.get_i32("n"), Ok(1));
                }
            }
            for (name, expected) in [
                ("a", if ordered { vec![1, 2] } else { vec![1, 2, 4] }),
                ("b", if ordered { vec![] } else { vec![5] }),
            ] {
                let found = cx.execute(&doc! {"find": name, "sort": {"_id": 1}, "$db": "db"}, 1);
                let batch = found
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap();
                let ids: Vec<_> = batch
                    .iter()
                    .map(|d| d.as_document().unwrap().get_i32("_id").unwrap())
                    .collect();
                assert_eq!(ids, expected);
            }
        }
    }

    #[test]
    fn grouped_duplicate_preserves_indices_and_ordered_prefix_across_namespaces() {
        check_batch(Bson::Int32(1), 11000);
    }

    #[test]
    fn invalid_identifier_reports_its_position_after_the_valid_prefix() {
        check_batch(Bson::Array(vec![]), 53);
    }
}
