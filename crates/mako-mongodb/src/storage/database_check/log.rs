//! Publish typed command entries and put diagnostic rows in the member's
//! local capped collection. A local health row is never an oplog operation.
use super::*;

const HEALTH: &str = "system.healthlog";

impl Runner<'_> {
    pub(super) fn health(
        &mut self,
        target: Option<(&str, Uuid)>,
        operation: &str,
        severity: &str,
        message: &str,
        data: Option<Document>,
    ) -> Result<()> {
        let mut row = Document::new();
        if let Some((ns, uuid)) = target {
            row.insert("namespace", ns);
            row.insert("collectionUUID", uuid);
        }
        let scope = if operation == "dbCheckBatch" && target.is_none() {
            "database"
        } else if message == "dbCheck failed waiting for writeConcern" {
            "collection"
        } else {
            "cluster"
        };
        row.extend(doc!{"timestamp":DateTime::now(),"severity":severity,"msg":message,"scope":scope,"operation":operation});
        if let Some(data) = data {
            row.insert("data", data);
        }
        let (local, worker) = match (self.store.member_local(), &mut self.private) {
            (Some(local), Some(worker)) => (local.as_ref(), worker),
            _ => (self.store, &mut self.worker),
        };
        let mut write = || append(local, worker, &row, &self.progress);
        if crate::session_cache::check_cancellation().is_err_and(|err| err.code == 11601) {
            return crate::session_cache::maintenance_cleanup(write);
        }
        write()
    }
}

fn append(
    local: &Store,
    worker: &mut Worker,
    row: &Document,
    progress: &replica::Progress,
) -> Result<()> {
    local.transaction(worker, |tx| {
        tx.internal_write(|tx| {
            if tx.catalog_entry("local", HEALTH)?.is_none() {
                let options = crate::collection_validation_options::Options {
                    capped: crate::capped::Options {
                        enabled: Some(true),
                        size: Some(100_000_000),
                        auto_index: Some(false),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                tx.create_validated_collection(
                    "local",
                    HEALTH,
                    &options,
                    &crate::expression::Context::default(),
                )?;
            }
            tx.insert("local", HEALTH, row)?;
            // Advancing a local diagnostic cursor is independent of
            // replicated user writes, even on a single-member store.
            tx.inner.logical_write = false;
            progress.checkpoint(tx)?;
            Ok(())
        })
    })
}

impl Store {
    // Keep queue diagnostics independent of the worker that may be blocked
    // on a write concern. They never advance the verification cursor.
    pub(crate) fn flush_check_overflow(
        &self,
        worker: &mut Worker,
        private: Option<&mut Worker>,
    ) -> Result<()> {
        let Some(data) = self.checks.state.lock().map_err(poisoned)?.overflow.take() else {
            return Ok(());
        };
        let (local, worker) = match (self.member_local(), private) {
            (Some(local), Some(worker)) => (local.as_ref(), worker),
            _ => (self, worker),
        };
        let row = doc! {"timestamp":DateTime::now(),"severity":"error","msg":"too many dbcheck runs in queue",
        "scope":"database","operation":"dbCheckBatch","data":data};
        append(local, worker, &row, &replica::Progress::default())
    }
}

impl Runner<'_> {
    fn oplog(&mut self, ns: &str, uuid: Option<Uuid>, body: Document) -> Result<Document> {
        let Some(node) = self.store.replica.get() else {
            return Ok(doc! {"ts":Timestamp{time:0,increment:0},"t":-1_i64});
        };
        let at = self.store.transaction(&mut self.worker, |tx| {
            let mut entry = doc! {"op":"c","ns":ns};
            if let Some(uuid) = uuid {
                entry.insert("ui", uuid);
            }
            entry.insert("o", body);
            tx.journal.entries.push(entry);
            let at = tx.advance_replica_time()?;
            if self.private.is_some() {
                replica::announce(tx, at)?;
            }
            Ok(at)
        })?;
        self.progress.published(at, self.private.is_some());
        Ok(doc! {"ts":at,"t":node.log_term()})
    }

    pub(super) fn marker(&mut self, check: &Check, start: bool) -> Result<()> {
        let kind = if start { "start" } else { "stop" };
        let operation = if start { "dbCheckStart" } else { "dbCheckStop" };
        let collection = check.single.then(|| &check.targets[0]);
        let ns = collection.map_or_else(|| "admin.$cmd".to_owned(), |t| check.ns(t));
        let mut body = doc! {"dbCheck":&ns,"type":kind};
        let mut data = None;
        if let Some(target) = collection {
            let parameters = check.options.parameters();
            body.insert("secondaryIndexCheckParameters", parameters.clone());
            body.insert("uuid", target.uuid);
            data = Some(doc! {"dbCheckParameters":parameters});
        }
        if start || crate::session_cache::check_cancellation().is_ok() {
            self.oplog("admin.$cmd", None, body)?;
        }
        self.health(
            collection.map(|t| (ns.as_str(), t.uuid)),
            operation,
            "info",
            "",
            data,
        )
    }

    pub(super) fn log_failure(
        &mut self,
        check: &Check,
        target: &CollectionId,
        error: &Error,
    ) -> Result<()> {
        let (level, message) = match error.code {
            428 => (
                "warning",
                "skipping dbCheck extra index keys check on the _id index because the target collection is a clustered collection that doesn't have an _id index",
            ),
            85 => (
                "warning",
                "abandoning dbCheck extra index keys check because index type is not supported",
            ),
            27 => (
                "warning",
                "abandoning dbCheck extra index keys check because index no longer exists",
            ),
            26 => (
                "warning",
                "abandoning dbCheck because collection no longer exists",
            ),
            _ => ("error", "dbCheck failed"),
        };
        let mut data = doc! {"success":false,"error":format!("{}: {}",error.name,String::from_utf8_lossy(&error.message)),"context":{}};
        if check.single {
            data.insert("dbCheckParameters", check.options.parameters());
        }
        self.health(
            Some((&check.ns(target), target.uuid)),
            "dbCheckBatch",
            level,
            message,
            Some(data),
        )
    }

    pub(super) fn log_warnings(
        &mut self,
        check: &Check,
        target: &CollectionId,
        batch: &Batch,
    ) -> Result<()> {
        for warning in &batch.warnings {
            self.health(
                Some((&check.ns(target), target.uuid)),
                "dbCheckBatch",
                "warning",
                "Document is not well-formed BSON",
                Some(warning.clone()),
            )?;
        }
        Ok(())
    }

    pub(super) fn publish_batch(
        &mut self,
        check: &Check,
        target: &CollectionId,
        batch: &Batch,
        first: bool,
        log: bool,
    ) -> Result<bool> {
        let ns = check.ns(target);
        self.log_warnings(check, target, batch)?;
        let batch_id = Uuid::new();
        let mut body = doc! {"dbCheck":&ns, "type":"batch", "md5":&batch.hash};
        if check.single {
            // Keep the caller's bound names on the wire. The index supplies
            // the names for computed boundaries and for the health log.
            let start = check
                .options
                .start
                .as_ref()
                .filter(|_| first)
                .unwrap_or(&batch.start);
            let end = check
                .options
                .end
                .as_ref()
                .filter(|_| batch.next.is_none())
                .unwrap_or(&batch.end);
            body.extend(doc!{"minKey":Bson::MinKey,"maxKey":Bson::MaxKey,
                "batchStart":start,"batchEnd":end,"readTimestamp":batch.read_at,
                "secondaryIndexCheckParameters":check.options.parameters(),"logBatchToHealthLog":log,"batchId":batch_id});
            if let Some(last) = &batch.last_key {
                body.insert("lastKeyChecked", last.clone());
            }
        } else {
            body.extend(doc!{"minKey":batch.start.get("_id").cloned().unwrap_or(Bson::MinKey),
                "maxKey":batch.end.get("_id").cloned().unwrap_or(Bson::MaxKey),"readTimestamp":batch.read_at});
        }
        let optime = self.oplog(&ns, Some(target.uuid), body)?;
        if log {
            self.batch_result(check, target, batch, batch_id, optime, &batch.hash)?;
        }
        if let Some(node) = self.store.replica.get() {
            let mut cmd = Document::new();
            if let Some(wc) = &check.options.concern {
                cmd.insert("writeConcern", wc.clone());
            }
            if let Some(error) = node.output_ack(self.store, &cmd)? {
                let name = error.get_str("codeName").unwrap_or("WriteConcernFailed");
                let reason = error.get_str("errmsg").unwrap_or("write concern failed");
                let mut context = Document::new();
                if check.single {
                    context.insert("batchId", doc! {"uuid":batch_id});
                }
                context.insert("lastKey", batch.end.clone());
                let mut data =
                    doc! {"success":false,"error":format!("{name}: {reason}"),"context":context};
                if check.single {
                    data.insert("dbCheckParameters", check.options.parameters());
                }
                self.health(
                    Some((&ns, target.uuid)),
                    "dbCheckBatch",
                    "error",
                    "dbCheck failed waiting for writeConcern",
                    Some(data),
                )?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn batch_result(
        &mut self,
        check: &Check,
        target: &CollectionId,
        batch: &Batch,
        batch_id: Uuid,
        optime: Document,
        expected: &str,
    ) -> Result<()> {
        let mut data = Document::new();
        if check.single {
            data.insert("batchId", batch_id);
        }
        data.extend(doc! {
            "success":true,"count":batch.count as i64,"bytes":batch.bytes as i64,
            "md5":{"expected":expected,"found":&batch.hash},
            "batchStart":&batch.start,"batchEnd":&batch.end,
            "nConsecutiveIdenticalIndexKeysSeenAtEnd":batch.same as i64,
            "readTimestamp":batch.read_at,
        });
        if let Some(spec) = &batch.spec {
            data.insert("indexSpec", spec.clone());
        }
        data.insert("optime", optime);
        if check.single {
            data.insert("dbCheckParameters", check.options.parameters());
        }
        let (severity, msg) = if expected == batch.hash {
            ("info", "dbCheck batch consistent")
        } else {
            ("error", "dbCheck batch inconsistent")
        };
        self.health(
            Some((&check.ns(target), target.uuid)),
            "dbCheckBatch",
            severity,
            msg,
            Some(data),
        )
    }
}
