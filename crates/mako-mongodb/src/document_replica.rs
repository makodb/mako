//! Admission before initialization and replies for single-member deployments.
//! Authentication and authorization have already run on the original command.
use super::*;
use crate::replica::Node;

impl Context {
    pub(super) fn run_member_command(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Document {
        let name = match command::command_name(command) {
            Ok(name) => name,
            Err(err) => return err.response(),
        };
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        let node = store.replica.get().unwrap();
        // A timer election can itself be waiting for a backup lock.
        if name != "fsyncUnlock" {
            if let Err(error) = node.elect_if_due(store, &mut self.worker) {
                return error.response();
            }
        }
        let _member = crate::replica::Scope::enter(node);
        let write = matches!(
            name,
            "insert" | "update" | "delete" | "bulkWrite" | "findAndModify" | "findandmodify"
        );
        let local = command.get_str("$db") == Ok("local");
        if write
            || matches!(
                name,
                "drop"
                    | "create"
                    | "collMod"
                    | "createIndexes"
                    | "dropIndexes"
                    | "reIndex"
                    | "convertToCapped"
            )
        {
            if let (Ok(db), Some(coll)) = (
                command.get_str("$db"),
                command.values().next().and_then(Bson::as_str),
            ) {
                if let Err(error) = crate::replica::writable(db, coll) {
                    return error.response();
                }
            }
        }
        let mut reply = if let Err(error) = node.check_secondary(name, command) {
            error.response()
        } else if let Some(entry) =
            crate::deployment_command::lookup(name).filter(|_| Node::handles(name))
        {
            let _session_scope = crate::session_cache::Scope::new(Arc::clone(&engine.sessions));
            entry
                .execute_member(
                    command,
                    raw,
                    sequences,
                    Some((node, store, &mut self.worker)),
                )
                .unwrap_or_else(|err| err.response())
        } else if !node.initialized()
            && !local
            && (write
                || matches!(
                    name,
                    "find"
                        | "count"
                        | "aggregate"
                        | "distinct"
                        | "getMore"
                        | "listCollections"
                        | "listIndexes"
                        | "create"
                        | "createIndexes"
                        | "drop"
                        | "dropDatabase"
                        | "dropIndexes"
                        | "collMod"
                        | "renameCollection"
                        | "applyOps"
                        | "mapReduce"
                ))
        {
            return node.unavailable(
                write
                    || matches!(
                        name,
                        "create"
                            | "createIndexes"
                            | "drop"
                            | "dropDatabase"
                            | "dropIndexes"
                            | "collMod"
                            | "renameCollection"
                            | "applyOps"
                            | "mapReduce"
                    ),
            );
        } else if node.initialized() && command.contains_key("txnNumber") {
            self.run_numbered(node, command, name, raw, sequences, connection)
                .unwrap_or_else(|err| err.response())
        } else if node.initialized()
            && matches!(
                name,
                "find" | "distinct" | "aggregate" | "getMore" | "count"
            )
            && (name == "getMore" || command.contains_key("readConcern"))
        {
            self.member_read(command, name, raw, sequences, connection)
                .unwrap_or_else(|err| err.response())
        } else {
            let mut reply = self.run_command(command, raw, sequences, connection);
            if matches!(name, "hello" | "isMaster" | "ismaster") && reply.get_f64("ok") == Ok(1.0) {
                if let Err(e) = node.hello(command, name, &mut reply) {
                    reply = e.response();
                }
            }
            reply
        };
        if node.initialized() {
            if !local {
                node.acknowledge(store, name, command, &mut reply);
            } else if matches!(name, "insert" | "delete" | "update")
                && reply.get_f64("ok") == Ok(1.0)
            {
                reply.insert(
                    "opTime",
                    bson::Timestamp {
                        time: 0,
                        increment: 0,
                    },
                );
            }
            if command.get_bool("autocommit") == Ok(false)
                && !reply.contains_key("writeConcernError")
            {
                super::transaction::label(&mut reply);
            }
            node.state_labels(name, command, &mut reply);
            node.append_times(
                &mut reply,
                write && !local && !command.contains_key("autocommit"),
            );
        }
        reply
    }
}

impl Context {
    fn member_read(
        &mut self,
        command: &Document,
        name: &str,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Result<Document> {
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        let node = store.replica.get().expect("replica set member");
        let mut report_time = true;
        let point = if name == "getMore" {
            let key = command.get_i64("getMore").ok();
            let registry = engine
                .cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
            let pinned = key.and_then(|id| registry.active.get(&id)?.diagnostic.point.clone());
            drop(registry);
            if pinned.is_none()
                && command
                    .get_document("readConcern")
                    .is_ok_and(|r| r.get_str("level") == Ok("snapshot"))
            {
                // No timestamp is reported for a continuation of an
                // ordinary cursor, even if this call requests a snapshot.
                report_time = false;
                let requested = command
                    .get_document("readConcern")
                    .unwrap()
                    .get_timestamp("atClusterTime")
                    .ok();
                Some(store.read_point(&mut self.worker, requested)?)
            } else {
                pinned
            }
        } else if let Ok(concern) = command.get_document("readConcern") {
            crate::read_metadata::default_concern(&crate::request_fields::Fields::borrowed(
                concern,
            ))?;
            if let Ok(after) = concern.get_timestamp("afterClusterTime") {
                node.check_time("afterClusterTime", after)?;
            }
            if let Some(after) = concern
                .get_document("afterOpTime")
                .ok()
                .and_then(|doc| doc.get_timestamp("ts").ok())
            {
                node.check_time("afterOpTime", after)?;
            }
            if name != "count" && concern.get_str("level") == Ok("snapshot") {
                Some(store.read_point(
                    &mut self.worker,
                    concern.get_timestamp("atClusterTime").ok(),
                )?)
            } else {
                None
            }
        } else {
            None
        };
        let Some(point) = point else {
            return Ok(self.run_command(command, raw, sequences, connection));
        };
        let at = point.at;
        let _session = crate::session_cache::Scope::new(Arc::clone(&engine.sessions));
        self.worker.attach_batch(store.batch_at(point));
        let mut reply = self.run_attached(command, raw, sequences, connection);
        let batch = self.worker.take_batch();
        if reply.get_f64("ok") == Ok(1.0) {
            // An aggregation may write to a different collection via $out or
            // $merge. Publish those writes after validating the destination.
            if batch.changed() {
                store.commit_batch(&mut self.worker, batch, |_| Ok(()))?;
            }
            if let Ok(cursor) = reply.get_document_mut("cursor") {
                if report_time {
                    cursor.insert("atClusterTime", at);
                }
            } else if name == "distinct" {
                reply.insert("atClusterTime", at);
            }
        }
        Ok(reply)
    }
}

#[cfg(test)]
#[path = "document_change_tests.rs"]
mod change_tests;
