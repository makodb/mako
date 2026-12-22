//! Transaction admission precedes checkout. A checked-out statement is
//! executed through the ordinary command path with one retained storage view.
//! Only commit publishes the writes and the durable transaction decision.
use super::retry::NumberedReply;
use super::*;
use crate::replica::participant::{Attempt, Open, Participant};
use crate::request_fields::Fields;
use crate::router::peer::TransactionRoute;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}
fn unsupported(message: impl Into<String>) -> Error {
    Error::new(263, "OperationNotSupportedInTransaction", message)
}

pub(super) fn label(reply: &mut Document) {
    if matches!(
        reply.get_i32("code"),
        Ok(112 | 244 | 246 | 251 | 239 | 10107 | 11602 | 91)
    ) {
        reply.insert("errorLabels", vec!["TransientTransactionError"]);
    }
}

pub(super) fn check_cursor(id: i64, original: Option<i64>, current: Option<i64>) -> Result<()> {
    match (original,current){
        (None,Some(n))=>Err(Error::new(50739,"Location50739",format!("Cannot run getMore on cursor {id}, which was not created in a transaction, in transaction {n}"))),
        (Some(n),None)=>Err(Error::new(50740,"Location50740",format!("Cannot run getMore on cursor {id}, which was created in transaction {n}, without a txnNumber"))),
        (Some(n),Some(m)) if n!=m=>Err(Error::new(50741,"Location50741",format!("Cannot run getMore on cursor {id}, which was created in transaction {n}, in transaction {m}"))),
        _=>Ok(())
    }
}

fn namespace(db: &str, collection: Option<&str>) -> Result<()> {
    if db == "local" {
        return Err(unsupported(
            "Cannot run command against the 'local' database in a transaction.",
        ));
    }
    if db == "config" {
        return Err(unsupported(
            "Cannot run command against the config database in a transaction.",
        ));
    }
    if let Some(
        name @ ("system.views" | "system.profile" | "system.users" | "system.roles"
        | "system.version"),
    ) = collection
    {
        return Err(unsupported(format!(
            "Cannot run command against the '{db}.{name}' collection in a transaction."
        )));
    }
    Ok(())
}

fn admission(command: &Document, name: &str, control: bool) -> Result<bool> {
    let start = command.get_bool("startTransaction").ok();
    let resume = command.get_bool("startOrContinueTransaction").ok();
    if start == Some(false) {
        return Err(invalid("Specifying startTransaction=false is not allowed."));
    }
    if resume == Some(false) {
        return Err(invalid(
            "Specifying startOrContinueTransaction=false is not allowed.",
        ));
    }
    if start.is_some() && resume.is_some() {
        return Err(invalid(
            "Cannot specify both startTransaction and startOrContinueTransaction",
        ));
    }
    let start = start.is_some() || resume.is_some();
    if let Ok(counter) = command.get_i32("txnRetryCounter") {
        return Err(invalid(if counter < 0 {
            "txnRetryCounter cannot be negative"
        } else {
            "txnRetryCounter is only supported in sharded clusters"
        }));
    }
    if start && control {
        return Err(unsupported(if name == "commitTransaction" {
            "Cannot start a transaction with a commit"
        } else {
            "Cannot start a transaction with an abort"
        }));
    }
    if start && name == "killCursors" {
        return Err(unsupported(
            "Cannot run killCursors as the first operation in a multi-document transaction.",
        ));
    }
    if !control
        && !matches!(
            name,
            "find"
                | "aggregate"
                | "distinct"
                | "getMore"
                | "killCursors"
                | "insert"
                | "update"
                | "delete"
                | "findAndModify"
                | "findandmodify"
                | "bulkWrite"
                | "create"
                | "createIndexes"
        )
    {
        if !crate::command_catalog::contains(name.as_bytes()) {
            return Err(Error::new(
                59,
                "CommandNotFound",
                format!("no such command: '{name}'"),
            ));
        }
        let extra = if name == "count" {
            " Please see http://dochub.mongodb.org/core/transaction-count for a recommended alternative."
        } else {
            ""
        };
        return Err(unsupported(format!(
            "Cannot run '{name}' in a multi-document transaction.{extra}"
        )));
    }
    let db = string(command, "$db")?;
    if name == "aggregate" {
        if let Ok(values) = command.get_array("pipeline") {
            crate::pipeline_stage::validate_envelope(values)?;
        }
    }
    namespace(db, command.values().next().and_then(Bson::as_str))?;
    if name == "bulkWrite" {
        if let Ok(namespaces) = command.get_array("nsInfo") {
            for info in namespaces {
                if let Some((db, coll)) = info
                    .as_document()
                    .and_then(|v| v.get_str("ns").ok())
                    .and_then(|v| v.split_once('.'))
                {
                    namespace(db, Some(coll))?;
                }
            }
        }
    }
    if command.contains_key("writeConcern") && !control {
        if matches!(name, "find" | "getMore" | "distinct" | "killCursors") {
            return Err(invalid("Command does not support writeConcern"));
        }
        return Err(invalid(
            "writeConcern is not allowed within a multi-statement transaction",
        ));
    }
    if let Ok(concern) = command.get_document("readConcern") {
        crate::read_metadata::default_concern(&Fields::borrowed(concern))?;
        if !start && !concern.is_empty() {
            return Err(invalid(
                "Only the first command in a transaction may specify a readConcern",
            ));
        }
        if matches!(concern.get_str("level"), Ok("linearizable" | "available")) {
            return Err(invalid("The readConcern level must be either 'local' (default), 'majority' or 'snapshot' in order to run in a transaction"));
        }
    }
    Ok(start)
}

fn stages(command: &Document) -> Result<()> {
    if let Ok(pipeline) = command.get_array("pipeline") {
        for stage in pipeline {
            let Some(name) = stage
                .as_document()
                .and_then(|s| s.keys().next())
                .and_then(|s| s.as_str())
            else {
                continue;
            };
            match name {
                "$out" | "$merge" => {
                    return Err(unsupported(format!(
                        "{name} cannot be used in a transaction"
                    )))
                }
                "$changeStream" | "$collStats" | "$indexStats" | "$planCacheStats"
                | "$currentOp" | "$listSessions" | "$listLocalSessions" | "$listCatalog"
                | "$queryStats" | "$search" | "$searchMeta" | "$vectorSearch" => {
                    return Err(unsupported(format!(
                        "Stage not supported inside of a multi-document transaction: {name}"
                    )))
                }
                _ => (),
            }
        }
    }
    Ok(())
}

fn clean_statement(command: &Document, name: &str) -> Document {
    let mut clean = command.clone();
    for key in [
        "txnNumber",
        "autocommit",
        "startTransaction",
        "startOrContinueTransaction",
        "coordinator",
        "readConcern",
        "stmtId",
        "stmtIds",
        "$clusterTime",
    ] {
        clean.remove(key);
    }
    // A transaction ends on the first write error even in an unordered batch.
    if matches!(name, "insert" | "update" | "delete" | "bulkWrite")
        && clean.get_bool("ordered") == Ok(false)
    {
        clean.insert("ordered", true);
    }
    clean
}

fn succeeded(reply: &Document) -> bool {
    (reply.get_f64("ok") == Ok(1.0) || reply.get_i32("ok") == Ok(1))
        && !reply.contains_key("writeErrors")
        && reply.get_i32("nErrors").unwrap_or(0) == 0
}

fn committed_reply(owner: &Participant, routed: bool) -> NumberedReply {
    let mut reply = doc! {"ok":1.0};
    if routed {
        reply.insert("recoveryToken", owner.commit_token());
    }
    NumberedReply::Local(reply)
}

impl Context {
    pub(super) fn transaction_command(
        &mut self,
        attempt: Attempt<'_>,
        command: &Document,
        name: &str,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Result<NumberedReply> {
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        let node = store.replica.get().expect("replica set member");
        let control = matches!(name, "abortTransaction" | "commitTransaction");
        let start = admission(command, name, control)?;
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        if control {
            let parsed = crate::transaction_command::member(command, raw, name)?;
            if parsed.contains_key("help") {
                return Ok(NumberedReply::Local(parsed));
            }
        }
        let routed = self.endpoint.routed();
        let first = (routed && start)
            .then(|| TransactionRoute::resolve(store, &mut self.worker, name, command))
            .transpose()?;
        let snapshot = command.get_document("readConcern").ok().filter(|rc| {
            rc.get_str("level") == Ok("snapshot")
                && (rc.len() == 1 || rc.len() == 2 && rc.get_timestamp("afterClusterTime").is_ok())
        });
        // A routed snapshot can enlist either voter later. Establish the
        // local causal bound before opening the private batch even if the
        // first statement will be forwarded.
        if start && (snapshot.is_some() || !first.as_ref().is_some_and(TransactionRoute::remote)) {
            if let Ok(concern) = command.get_document("readConcern") {
                node.admit_read(store, Some(&mut self.worker), command, concern)?;
                node.check_writable_term()?;
            }
        }
        let entry = node.participants.get(attempt.id)?;
        let mut owner = Participant::checkout(&entry)?;
        let before = node.last();
        let Some(mut active) =
            owner.transaction(store, &mut self.worker, attempt, name, command, start)?
        else {
            return Ok(committed_reply(&owner, routed));
        };
        if command.get_bool("coordinator") == Ok(true) {
            owner.coordinator_failed();
            return Err(Error::new(
                10107,
                "NotWritablePrimary",
                "Transaction coordinator is not a primary",
            ));
        }
        if let Some(mut first) = first {
            if let Some(rc) = snapshot {
                first.pin(node, before, rc.get_timestamp("afterClusterTime").ok());
            }
            active.route = Some(Box::new(first));
        }
        if active.route.is_some() != routed {
            owner.retain(active);
            return Err(unsupported(
                "Cannot switch between member and router during a transaction",
            ));
        }
        if let Some(route) = &mut active.route {
            let placement = if name == "commitTransaction" {
                route.verify(store, &mut self.worker)
            } else if !start && !control {
                TransactionRoute::resolve(store, &mut self.worker, name, command)
                    .and_then(|next| route.extend(next))
            } else {
                Ok(())
            };
            let changed = active.pending.changed();
            let forward = placement
                .and_then(|()| route.forward(name, changed))
                .inspect_err(|_| {
                    route.abort(node, command);
                })?;
            if control {
                active.activity.terminal(
                    name == "commitTransaction",
                    changed,
                    route.remote_writer(),
                );
            } else {
                active.activity.contact(forward);
            }
            if forward {
                if name == "commitTransaction" && route.distributed_commit(changed) {
                    if command.contains_key("commitTimestamp") {
                        route.abort(node, command);
                        return Err(invalid(
                            "A router chooses the commit time for distributed writes",
                        ));
                    }
                    let report = active
                        .pending
                        .commit_report(node.effective_write(command)?)?;
                    let outcome = crate::router::peer::coordinate(
                        node,
                        store,
                        &mut self.worker,
                        attempt,
                        active.pending,
                        &mut active.activity,
                    )?;
                    owner.committed(route.recovery_shard(changed));
                    active.activity.commit(true, report);
                    if outcome == crate::router::peer::Outcome::AwaitingConfirmation {
                        return Err(Error::new(
                            6,
                            "HostUnreachable",
                            "Waiting for the transaction participant to confirm completion",
                        )
                        .with_details(doc! {"errorLabels":["UnknownTransactionCommitResult"]}));
                    }
                    return Ok(committed_reply(&owner, routed));
                }
                let report = (name == "commitTransaction")
                    .then(|| active.pending.commit_report(node.effective_write(command)?))
                    .transpose()?;
                let mut reply = match route.send(node, name, command, raw, sequences) {
                    Ok(reply) => reply,
                    Err(error) => {
                        // A lost commit reply leaves the decision unknown.
                        // A retry must still reach the same participant.
                        if name == "commitTransaction" {
                            owner.retain(active);
                        } else if !control {
                            route.abort(node, command);
                        }
                        return Err(error);
                    }
                };
                if !succeeded(&reply) {
                    return Ok(NumberedReply::Forwarded(reply));
                }
                if !control {
                    reply.insert("recoveryToken", route.token(name, changed));
                    owner.retain(active);
                    return Ok(NumberedReply::Forwarded(reply));
                }
                if !changed || name == "abortTransaction" {
                    if let Some(report) = report {
                        active.activity.commit(false, report);
                        owner.committed(route.recovery_shard(changed));
                        reply.insert("recoveryToken", owner.commit_token());
                    }
                    return Ok(NumberedReply::Forwarded(reply));
                }
                // The remote participant was read-only. Publish and
                // acknowledge the sole writer on the config shard below.
                if reply.contains_key("writeConcernError") {
                    return Err(Error::new(
                        251,
                        "NoSuchTransaction",
                        "Read participant did not confirm completion",
                    ));
                }
            }
        }
        if name == "abortTransaction" {
            return Ok(NumberedReply::Local(doc! {"ok":1.0}));
        }
        if name == "commitTransaction" {
            if command.get_timestamp("commitTimestamp").is_ok() {
                return Err(invalid(
                    "commitTransaction cannot provide commitTimestamp to unprepared transaction.",
                ));
            }
            let changed = active.pending.changed();
            let report = active
                .pending
                .commit_report(node.effective_write(command)?)?;
            if changed {
                store.commit_batch(&mut self.worker, active.pending, |tx| {
                    tx.save_transaction(attempt, None)
                })?;
            }
            active.activity.commit(changed, report);
            owner.committed(
                active
                    .route
                    .as_ref()
                    .and_then(|r| r.recovery_shard(changed)),
            );
            return Ok(committed_reply(&owner, routed));
        }
        // An error on the local member also ends any open remote view.
        // Keep its route outside the statement so even early exits release it.
        let mut route = active.route.take();
        let result = self.transaction_statement(active, command, name, sequences, connection);
        if !matches!(&result, Ok((_, reply)) if succeeded(reply)) {
            if let Some(route) = &mut route {
                route.abort(node, command);
            }
            return result.map(|(_, reply)| NumberedReply::Local(reply));
        }
        let (mut active, mut reply) = result?;
        if let Some(route) = &mut route {
            reply.insert("recoveryToken", route.token(name, active.pending.changed()));
        }
        active.route = route;
        owner.retain(active);
        Ok(NumberedReply::Local(reply))
    }

    fn transaction_statement(
        &mut self,
        mut active: Open,
        command: &Document,
        name: &str,
        sequences: bool,
        connection: i64,
    ) -> Result<(Open, Document)> {
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        if let Ok(concern) = command.get_document("readConcern") {
            if let Ok(at) = concern.get_timestamp("atClusterTime") {
                let point = store.read_point(&mut self.worker, Some(at))?;
                let number = active.pending.number;
                active.pending = store.batch_at(point);
                active.pending.number = number;
            }
        }
        if matches!(name, "create" | "createIndexes") {
            if active.level != "local" {
                return Err(invalid(format!("Command {name} does not support this transaction's {{ readConcern: {{ level: \"{}\", provenance: \"{}\" }} }} :: caused by :: read concern not supported",active.level,active.provenance)));
            }
            if name == "create" && command.contains_key("viewOn") {
                return Err(unsupported(
                    "Cannot create a view in a multi-document transaction.",
                ));
            }
            if name == "create" && command.contains_key("timeseries") {
                return Err(unsupported(
                    "Cannot create a time-series collection in a multi-document transaction.",
                ));
            }
            // Let the catalog distinguish identical declarations from
            // actual creation after resolving the transaction's own writes.
        }
        if name == "find" && command.get_bool("tailable") == Ok(true) {
            return Err(invalid(
                "It is illegal to open a tailable cursor in a transaction",
            ));
        }
        if name == "aggregate" {
            stages(command)?;
        }
        let clean = clean_statement(command, name);
        self.worker.attach_batch(active.pending);
        let result = self.run_statement(&clean, name, sequences, connection);
        active.pending = self.worker.take_batch();
        let reply = result?;
        if succeeded(&reply)
            && active.pending.changed()
            && matches!(
                name,
                "insert"
                    | "update"
                    | "delete"
                    | "findAndModify"
                    | "findandmodify"
                    | "bulkWrite"
                    | "create"
                    | "createIndexes"
            )
        {
            store.validate_batch(&mut self.worker, &mut active.pending).map_err(|err|{
                    if err.code==112 {
                        Error::new(112,"WriteConflict","Caused by :: Write conflict during plan execution and yielding is disabled. :: Please retry your operation or multi-document transaction.")
                    }else{err}
                })?;
        }
        Ok((active, reply))
    }

    fn run_statement(
        &mut self,
        command: &Document,
        name: &str,
        sequences: bool,
        connection: i64,
    ) -> Result<Document> {
        if matches!(
            name,
            "insert" | "update" | "delete" | "findAndModify" | "findandmodify"
        ) {
            let db = string(command, "$db")?;
            let coll = string(command, name)?;
            if self.engine.store.read_transaction(&mut self.worker, |tx| {
                tx.check_transaction_write(db, coll, name)
            })? {
                let error=unsupported(format!("Collection '{db}.{coll}' is a capped collection. Writes in transactions are not allowed on capped collections."));
                if matches!(name, "insert" | "update" | "delete") {
                    return write_response(
                        0,
                        vec![write_error(0, error, 0)],
                        (name == "update").then_some((0, Vec::new())),
                    );
                }
                return Err(error);
            }
        }
        Ok(self.run_attached(command, None, sequences, connection))
    }
}
