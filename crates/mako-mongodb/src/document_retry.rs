//! Retryable writes run the normal command implementation against an isolated
//! snapshot. Each successful mutation and its result commit together. Splitting
//! a batch after validation permits a client to retry a subset, in any order.
use super::*;
use crate::replica::{
    participant::{Attempt, Participant},
    Node,
};
use std::collections::BTreeSet;

/// A participant on a different member has already applied its own
/// acknowledgment policy and attached its operation and cluster times.
pub(super) enum NumberedReply {
    Local(Document),
    Forwarded(Document),
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}

pub(super) fn statement_ids(command: &Document, name: &str, count: usize) -> Result<Vec<i32>> {
    let supplied = |field: &str| {
        command
            .get(field)
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
    };
    let first = supplied("stmtId")
        .map(|v| {
            v.as_i32()
                .ok_or_else(|| write_statement::wrong(&format!("{name}.stmtId"), v, "int"))
        })
        .transpose()?;
    if let Some(value) = supplied("stmtIds") {
        if matches!(name, "findAndModify" | "findandmodify") {
            return Err(Error::new(
                40415,
                "IDLUnknownField",
                "BSON field 'findAndModify.stmtIds' is an unknown field.",
            ));
        }
        let values = value
            .as_array()
            .ok_or_else(|| write_statement::wrong(&format!("{name}.stmtIds"), value, "array"))?;
        let ids = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                v.as_i32()
                    .ok_or_else(|| write_statement::wrong(&format!("{name}.stmtIds.{i}"), v, "int"))
            })
            .collect::<Result<Vec<_>>>()?;
        if first.is_some() {
            return Err(invalid(
                "May not specify both stmtId and stmtIds in write command.",
            ));
        }
        if ids.len() != count {
            return Err(Error::new(16,"InvalidLength",format!("Number of statement ids must match the number of batch entries. Got {} statement ids but {count} operations.",ids.len())));
        }
        let mut seen = BTreeSet::new();
        for id in &ids {
            if *id < -1 {
                return Err(invalid(format!(
                    "Statement id must be non-negative. Got {id}"
                )));
            }
            if *id != -1 && !seen.insert(*id) {
                return Err(invalid("Duplicate statement id within a write batch"));
            }
        }
        return Ok(ids);
    }
    let first = first.unwrap_or(0);
    if first < -1 {
        return Err(invalid(format!(
            "Statement id must be non-negative. Got {first}"
        )));
    }
    (0..count)
        .map(|idx| {
            first
                .checked_add(idx as i32)
                .ok_or_else(|| invalid("Statement id overflow"))
        })
        .collect()
}

pub(super) fn local_error(name: &str) -> Error {
    Error::new(
        20,
        "IllegalOperation",
        format!("retryable writes is not supported for unreplicated ns: local.{name}"),
    )
}

impl Context {
    pub(super) fn run_numbered(
        &mut self,
        node: &Node,
        command: &Document,
        name: &str,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Result<NumberedReply> {
        let _session = crate::session_cache::Scope::new(Arc::clone(&self.engine.sessions));
        let _scripts = crate::javascript::Scope::enter(self.engine.parameters.scripting);
        let metadata = crate::session::Metadata::parse(command)?;
        validate_api(command)?;
        crate::session::routing(command)?;
        let (id, number) = metadata.member(name)?;
        if command.get_bool("autocommit") == Ok(false) {
            return self.transaction_command(
                Attempt {
                    id,
                    number,
                    term: node.term()?,
                },
                command,
                name,
                raw,
                sequences,
                connection,
            );
        }
        if command.contains_key("txnRetryCounter") {
            return Err(invalid(
                "Cannot specify txnRetryCounter for a retryable write",
            ));
        }
        if !matches!(
            name,
            "insert" | "update" | "delete" | "findAndModify" | "findandmodify" | "bulkWrite"
        ) {
            return Err(Error::new(50768,"NotARetryableWriteCommand",format!("txnNumber may only be provided for multi-document transactions and retryable write commands. autocommit:false was not provided, and {name} is not a retryable write command.")));
        }
        if !node.writable_primary() {
            return Err(Error::new(
                10107,
                "NotWritablePrimary",
                "Not primary so we cannot begin or continue a transaction",
            ));
        }
        let attempt = Attempt {
            id,
            number,
            term: node.term()?,
        };
        let mut clean = command.clone();
        for field in ["txnNumber", "stmtId", "stmtIds"] {
            clean.remove(field);
        }
        let reply = match name {
            "findAndModify" | "findandmodify" => {
                let request = crate::find_modify::Request::parse(&clean)?;
                crate::operation::set_deadline(request.deadline);
                let statement = statement_ids(command, name, 1)?[0];
                let participant = node.participants.get(id)?;
                let mut owner = Participant::checkout(&participant)?;
                owner.start_write(&self.engine.store, &mut self.worker, attempt)?;
                if request.database == "local" {
                    return Err(local_error(request.collection));
                }
                let (mut reply, retried) = self.retry_statement(
                    attempt,
                    statement,
                    "findAndModify",
                    &mut node.metrics.write(),
                    None,
                    |ctx| ctx.find_modify(&clean),
                )?;
                if retried {
                    reply.insert("retriedStmtId", statement);
                }
                Ok(reply)
            }
            "bulkWrite" => self.bulk_write_with_retry(&clean, Some((node, attempt, command))),
            _ => {
                let request = write_request::Request::parse(&clean, name)?;
                let statements = statement_ids(
                    command,
                    name,
                    request.documents.len() + request.statements.len(),
                )?;
                let participant = node.participants.get(id)?;
                let mut owner = Participant::checkout(&participant)?;
                owner.start_write(&self.engine.store, &mut self.worker, attempt)?;
                let field = match name {
                    "insert" => "documents",
                    "update" => "updates",
                    _ => "deletes",
                };
                let mut one = Document::new();
                for (key, value) in &clean {
                    if key != field {
                        one.insert(key.clone(), value.clone());
                    }
                }
                let mut count = 0;
                let mut modified = 0;
                let mut upserted = Vec::new();
                let mut errors = Vec::new();
                let mut retried = Vec::new();
                let mut stats = node.metrics.write();
                for (index, statement) in statements.into_iter().enumerate() {
                    crate::session_cache::check_interrupt()?;
                    let multi = request.statements.get(index).is_some_and(|s| s.multi);
                    let failure = if multi {
                        let flag = if name == "update" {
                            "multi=true"
                        } else {
                            "limit=0"
                        };
                        Some(invalid(format!(
                            "Cannot use (or request) retryable writes with {flag}"
                        )))
                    } else if request.database == "local" {
                        Some(local_error(request.collection))
                    } else {
                        None
                    };
                    if let Some(error) = failure {
                        errors.push(write_error(index, error, errors.len()));
                    } else {
                        let doc = if name == "insert" {
                            request.documents[index]
                        } else {
                            request.statements[index].document
                        };
                        one.insert(field, vec![doc.clone()]);
                        let (response, replay) = self.retry_statement(
                            attempt,
                            statement,
                            name,
                            &mut stats,
                            (name == "insert").then_some(0),
                            |ctx| match name {
                                "insert" => ctx.insert(&one),
                                "update" => ctx.update(&one),
                                _ => ctx.delete(&one),
                            },
                        )?;
                        if replay {
                            retried.push(statement);
                        }
                        count += i64::from(response.get_i32("n").unwrap_or_default());
                        modified += i64::from(response.get_i32("nModified").unwrap_or_default());
                        for (field, output) in
                            [("writeErrors", &mut errors), ("upserted", &mut upserted)]
                        {
                            if let Ok(rows) = response.get_array(field) {
                                for value in rows {
                                    let mut row =
                                        value.as_document().expect("single write result").clone();
                                    row.insert("index", index as i32);
                                    output.push(row);
                                }
                            }
                        }
                    }
                    if self.close_without_reply || (request.ordered && !errors.is_empty()) {
                        break;
                    }
                }
                let mut response = write_response(
                    count,
                    errors,
                    (name == "update").then_some((modified, upserted)),
                )?;
                if !retried.is_empty() {
                    response.insert("retriedStmtIds", retried);
                }
                Ok(response)
            }
        }?;
        Ok(NumberedReply::Local(reply))
    }

    // A concurrent write can invalidate the selection before publication.
    // Repeat the entire statement on a fresh snapshot in that case only.
    pub(super) fn retry_statement(
        &mut self,
        attempt: Attempt<'_>,
        id: i32,
        name: &str,
        stats: &mut crate::replica::metrics::WriteStats<'_>,
        insert: Option<usize>,
        mut run: impl FnMut(&mut Self) -> Result<Document>,
    ) -> Result<(Document, bool)> {
        let previous = stats.begin();
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        if id >= 0 {
            if let Some(reply) =
                store.read_transaction(&mut self.worker, |tx| tx.retry_reply(attempt, id, name))?
            {
                stats.replay();
                return Ok((reply, true));
            }
        }
        let mut retries = 0;
        let mut interruption = None;
        loop {
            crate::session_cache::check_interrupt()?;
            let pending = store.begin_batch(&mut self.worker)?;
            self.worker.attach_batch(pending);
            let reply = run(self);
            let pending = self.worker.take_batch();
            let reply = reply?;
            if reply.contains_key("writeErrors") || !pending.changed() {
                return Ok((reply, false));
            }
            // Check only a fresh mutation, never a stored reply or an internal
            // retry of this same statement after a write conflict.
            if retries == 0 && id >= 0 && !self.endpoint.routed() && !store.config_server() {
                if let Some(points) = engine.test_commands.as_ref() {
                    interruption = points.at(self.endpoint).commit_fault()?;
                    if let Some(test_commands::CommitFault {
                        before: Some(code),
                        close,
                    }) = interruption
                    {
                        self.close_without_reply = close;
                        return Err(Error::new(
                            code,
                            "InternalError",
                            "interrupted before write commit",
                        ));
                    }
                }
            }
            let result = store.commit_batch(&mut self.worker, pending, |tx| {
                if id >= 0 {
                    tx.save_statement(attempt, id, name, &reply)?;
                }
                Ok(())
            });
            match result {
                Err(error) if error.code == 112 && retries < 128 => {
                    retries += 1;
                    std::thread::sleep(Duration::from_micros(50 * retries));
                }
                result => {
                    result?;
                    if id >= 0 {
                        stats.saved(insert, previous);
                    }
                    if interruption.is_some_and(|fault| fault.close) {
                        self.close_without_reply = true;
                    }
                    return Ok((reply, false));
                }
            }
        }
    }
}
