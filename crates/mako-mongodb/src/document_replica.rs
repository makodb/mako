//! Admission before initialization and replies for replica set members.
//! Authentication and authorization have already run on the original command.
use super::*;
use crate::replica::Node;

impl Context {
    // Checking a catalog is a router operation even if its subject has
    // no usable placement. Only decide where to execute here. Normal cursor
    // processing still enforces the namespace, session and owner.
    fn local_metadata_check(&self, name: &str, command: &Document) -> Result<bool> {
        if !self.endpoint.routed() {
            return Ok(false);
        }
        if name == crate::router::consistency::NAME {
            return Ok(true);
        }
        if !matches!(name, "getMore" | "killCursors") {
            return Ok(false);
        }
        let cursors = self
            .engine
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        let local = |id: i64| {
            cursors
                .active
                .get(&id)
                .is_some_and(|c| c.diagnostic.metadata_check())
                || cursors.pinned.get(&id).is_some_and(|p| p.metadata_check)
        };
        Ok(if name == "getMore" {
            command.get_i64(name).is_ok_and(local)
        } else {
            command.get_array("cursors").is_ok_and(|ids| {
                !ids.is_empty() && ids.iter().all(|value| value.as_i64().is_some_and(local))
            })
        })
    }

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
        if let Some(reply) =
            crate::router::peer::internal(node, store, &mut self.worker, name, command)
        {
            return reply.unwrap_or_else(|err| err.response());
        }
        let _admission = match crate::router::peer::admit(node, name) {
            Ok(guard) => guard,
            Err(error) => return error.response(),
        };
        if let Err(error) = crate::router::peer::recover(node, store, &mut self.worker, name) {
            return error.response();
        }
        let forwarded = crate::router::metadata::forward(name, command, raw);
        let (command, raw) = match &forwarded {
            Ok(Some(body)) => (&body.command, body.raw.as_deref()),
            _ => (command, raw),
        };
        let write = matches!(
            name,
            "insert" | "update" | "delete" | "bulkWrite" | "findAndModify" | "findandmodify"
        );
        let local = command.get_str("$db") == Ok("local");
        let private = store.member_local().is_some() && super::local::selects_local(name, command);
        let mutation = write
            || matches!(
                name,
                "drop"
                    | "create"
                    | "collMod"
                    | "createIndexes"
                    | "dropIndexes"
                    | "convertToCapped"
                    | "cloneCollectionAsCapped"
            );
        if mutation {
            if let (Ok(db), Some(coll)) = (
                command.get_str("$db"),
                command.values().next().and_then(Bson::as_str),
            ) {
                if let Err(error) = crate::replica::writable(db, coll) {
                    return error.response();
                }
            }
        }
        let mut target = None;
        let mut remote = None;
        let mut reply = if let Err(error) = forwarded
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|_| node.observe_time(command, engine.authentication().enabled))
            .and_then(|_| crate::router::admit(store, &mut self.worker, name, command))
            .and_then(|_| node.check_secondary(name, command))
            .and_then(|_| {
                // Check topology before dispatch can switch to the private
                // local database, whose store has no replica metadata.
                if command.get_bool("help") != Ok(true) {
                    match name {
                        "reIndex" => {
                            return Err(Error::new(
                                20,
                                "IllegalOperation",
                                "reIndex requires a standalone server",
                            ))
                        }
                        "compact"
                            if !self.endpoint.routed()
                                && node.writable_primary()
                                && command.get_bool("force") != Ok(true) =>
                        {
                            return Err(Error::new(
                                20,
                                "IllegalOperation",
                                "compact on a replica primary requires force: true",
                            ));
                        }
                        _ => (),
                    }
                }
                node.read_limit.apply(name, command);
                if !local
                    && command.get_bool("help") != Ok(true)
                    && (mutation || matches!(name, "dropDatabase" | "renameCollection"))
                {
                    node.check_user_write()?;
                }
                Ok(())
            })
            .and_then(|_| super::local::rename_boundary(name, command))
            .and_then(|_| node.admit_write_time(store, &mut self.worker, name, command))
            .and_then(|_| {
                if self.local_metadata_check(name, command)? {
                    return Ok(());
                }
                remote = crate::router::peer::route(
                    node,
                    store,
                    &mut self.worker,
                    name,
                    command,
                    raw,
                    sequences,
                )?;
                if remote.is_none() {
                    target =
                        crate::router::reply::target(node, store, &mut self.worker, command, name)?;
                }
                Ok(())
            }) {
            error.response()
        } else if let Some(reply) = remote {
            return reply;
        } else if crate::router::handles(store, name) {
            let _session_scope = crate::session_cache::Scope::new(Arc::clone(&engine.sessions));
            if name == crate::router::consistency::NAME {
                self.metadata_consistency(node, command, raw, sequences)
            } else {
                crate::router::execute(node, store, &mut self.worker, command, raw, sequences)
            }
            .unwrap_or_else(|err| err.response())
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
            match self.run_numbered(node, command, name, raw, sequences, connection) {
                Ok(super::retry::NumberedReply::Forwarded(reply)) => return reply,
                Ok(super::retry::NumberedReply::Local(reply)) => reply,
                Err(error) => error.response(),
            }
        } else if private {
            self.local_command(command, name, raw, sequences, connection)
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
                if let Err(e) = node.hello(command, name, &mut reply, self.endpoint.routed()) {
                    reply = e.response();
                }
            }
            reply
        };
        if let Some(target) = target {
            reply = target.reply(reply);
        }
        if store.config_server() && reply.get_f64("ok") == Ok(1.0) && !reply.contains_key("help") {
            node.observed.record(command, name, self.endpoint.routed());
        }
        if let Some(error) = self
            .output_ack
            .take()
            .filter(|_| reply.get_f64("ok") == Ok(1.0))
        {
            reply.remove("ok");
            reply.insert("writeConcernError", error);
            reply.insert("ok", 1.0);
        }
        if node.initialized() {
            if !local && !private {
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
                write
                    && !self.endpoint.routed()
                    && !local
                    && !private
                    && !command.contains_key("autocommit"),
                self.forwarded_time.take(),
            );
        }
        reply
    }
}

impl Context {
    fn metadata_consistency(
        &mut self,
        node: &Node,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        use crate::router::consistency::{Check, NAME};
        let request = crate::administrative::Request::parse(command, raw, NAME, sequences)?;
        let check = Check::parse(&request)?;
        if request.help_requested()? {
            return Ok(doc! {"help":format!("help for: {NAME} no help defined"),"ok":1.0});
        }
        crate::operation::set_deadline(request.check_options(false, false)?);
        let scope = check.scope()?;
        let audit = self.engine.store.read_transaction(&mut self.worker, |tx| {
            tx.check_routing_catalog(check.database, scope, check.indexes)
        })?;
        let snapshot = audit
            .finish(|host, db, name| crate::router::peer::read_indexes(node, host, db, name))?;
        let mut cursor = Cursor {
            diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
            database: check.database.to_owned(),
            collection: check.collection.to_owned(),
            api: command::ApiParameters::from_validated(command),
            collation: crate::collation::current(),
            session: request.metadata.session.id.clone(),
            generation: None,
            identifier: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            remaining_time: None,
            touched: Instant::now(),
        };
        if check.batch_size == 0 {
            return self.first_batch(cursor, vec![], true);
        }
        let (batch, more) = self.page(&mut cursor, check.batch_size)?;
        self.first_batch(cursor, batch, more)
    }

    pub(super) fn member_read(
        &mut self,
        command: &Document,
        name: &str,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Result<Document> {
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        let member = self
            .replicated
            .as_deref()
            .map_or(store, |(engine, _)| &engine.store);
        let node = member.replica.get().expect("replica set member");
        let local =
            command.get_str("$db") == Ok("local") && super::local::selects_local(name, command);
        let read_point = |worker: &mut Worker, requested: Option<bson::Timestamp>| {
            if local {
                // Private writes are untimestamped. Use the member's clock for
                // the reply and pin the current private view for this cursor.
                if let Some(at) = requested {
                    node.check_time("atClusterTime", at)?;
                }
                worker.capture_point(requested.unwrap_or_else(|| node.last()))
            } else {
                store.read_point(worker, requested)
            }
        };
        let mut report_time = true;
        let point = if name == "getMore" {
            let key = command.get_i64("getMore").ok();
            let registry = engine
                .cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
            let pinned = key.and_then(|id| {
                registry
                    .active
                    .get(&id)
                    .filter(|c| c.diagnostic.routed == self.endpoint.routed())?
                    .diagnostic
                    .point
                    .clone()
            });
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
                Some(read_point(&mut self.worker, requested)?)
            } else {
                pinned
            }
        } else if let Ok(concern) = command.get_document("readConcern") {
            crate::read_metadata::default_concern(&crate::request_fields::Fields::borrowed(
                concern,
            ))?;
            // The local database has a different, untimestamped worker.
            node.admit_read(
                member,
                (!local).then_some(&mut self.worker),
                command,
                concern,
            )?;
            if name != "count" && concern.get_str("level") == Ok("snapshot") {
                Some(read_point(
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
