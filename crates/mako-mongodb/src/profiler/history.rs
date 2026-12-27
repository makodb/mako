//! Capture data operations only. The allowlist excludes authentication, user
//! administration and connection metadata. Counters come from the completed
//! request or statement. Diagnostic failures cannot change the client reply.
use super::*;
use crate::capped::number as count;
use std::time::Instant;

pub(crate) struct Event<'a> {
    started: Instant,
    database: &'a str,
    namespace: String,
    op: &'static str,
    collection: [u8; 12],
    filter: Option<Arc<Filter>>,
    slow: i32,
}

impl Profiler {
    pub(crate) fn command<'a>(&self, cmd: &'a Document) -> Option<Event<'a>> {
        if !self.enabled.load(Ordering::Acquire) {
            return None;
        }
        let name = crate::command::command_name(cmd).ok()?;
        let db = cmd.get_str("$db").ok()?;
        let (op, collection) = match name {
            "find" => ("query", cmd.get_str(name).ok()?),
            "getMore" => ("getmore", cmd.get_str("collection").ok()?),
            "insert" => ("insert", cmd.get_str(name).ok()?),
            "aggregate" => ("command", cmd.get_str(name).unwrap_or("$cmd.aggregate")),
            "dbStats" => ("command", ""),
            "count" | "distinct" | "findAndModify" | "findandmodify" | "create" | "drop"
            | "collMod" | "collStats" | "listIndexes" | "createIndexes" | "dropIndexes"
            | "validate" | "reIndex" | "compact" => ("command", cmd.get_str(name).ok()?),
            // Batched updates and deletes are profiled per statement.
            _ => return None,
        };
        self.begin(db, collection, op)
    }

    pub(crate) fn begin<'a>(
        &self,
        database: &'a str,
        collection: &str,
        op: &'static str,
    ) -> Option<Event<'a>> {
        if !self.enabled.load(Ordering::Acquire)
            || matches!(
                collection,
                "system.users" | "system.roles" | "system.keys" | "system.new_users"
            )
        {
            return None;
        }
        let settings = self.settings.lock().ok()?;
        let config = settings.databases.get(database)?;
        if config.level == 0 {
            return None;
        }
        let filter = if config.level == 1 {
            config.filter.clone()
        } else {
            None
        };
        let slow = if config.level == 1 && filter.is_none() {
            if settings.rate < 1.0 && rand::random::<f64>() >= settings.rate {
                return None;
            }
            settings.slow
        } else {
            -1
        };
        Some(Event {
            started: Instant::now(),
            database,
            namespace: if collection.is_empty() {
                database.to_owned()
            } else {
                format!("{database}.{collection}")
            },
            op,
            collection: config.collection,
            filter,
            slow,
        })
    }
}

impl Event<'_> {
    fn row(&self, command: Document) -> Document {
        doc! {"op":self.op,"ns":&self.namespace,"command":command}
    }

    fn elapsed(&self) -> Option<i64> {
        // Compare before converting to the whole milliseconds shown in a
        // profile entry. A sub-millisecond read exceeds slowms: 0.
        let duration = self.started.elapsed();
        if self.slow >= 0 && duration <= std::time::Duration::from_millis(self.slow as u64) {
            return None;
        }
        Some(duration.as_millis().min(i64::MAX as u128) as i64)
    }

    pub(crate) fn statement(
        self,
        store: &Store,
        worker: &mut Worker,
        statement: Document,
        stats: Result<Document>,
    ) {
        let Some(millis) = self.elapsed() else { return };
        let mut row = self.row(statement);
        match stats {
            Ok(fields) => row.extend(fields),
            Err(error) => failure(&mut row, &error.response()),
        }
        row.insert("numYield", 0);
        self.finish(store, worker, row, millis);
    }

    pub(crate) fn complete(
        self,
        store: &Store,
        worker: &mut Worker,
        command: &Document,
        reply: &Document,
    ) {
        let Some(millis) = self.elapsed() else { return };
        let mut shown = Document::new();
        for (k, v) in command {
            if matches!(
                k.as_str(),
                Some(
                    "documents"
                        | "pwd"
                        | "password"
                        | "speculativeAuthenticate"
                        | "securityToken"
                        | "payload"
                )
            ) {
                continue;
            }
            shown.insert(k.clone(), v.clone());
        }
        let mut row = self.row(shown);
        if reply.get_f64("ok") != Ok(1.0) {
            failure(&mut row, reply);
        } else if let Ok(cursor) = reply.get_document("cursor") {
            let id = cursor.get_i64("id").unwrap_or(0);
            if self.op == "getmore" {
                if let Some(value) = command.get("getMore") {
                    row.insert("cursorid", value.clone());
                }
            } else if id != 0 {
                row.insert("cursorid", id);
            }
            if matches!(self.op, "query" | "getmore") {
                row.insert("nBatches", 1);
            }
            if id == 0 {
                row.insert("cursorExhausted", true);
            }
            if let Ok(batch) = cursor
                .get_array("firstBatch")
                .or_else(|_| cursor.get_array("nextBatch"))
            {
                row.insert("nreturned", count(batch.len() as i64));
            }
        } else if self.op == "insert" {
            if let Some(n) = reply.get("n") {
                row.insert("ninserted", n.clone());
            }
        } else if let Ok(result) = reply.get_document("lastErrorObject") {
            let n = result.get_i32("n").unwrap_or(0);
            if command.get_bool("remove") == Ok(true) {
                row.insert("ndeleted", n);
            } else {
                let upserted = i32::from(result.contains_key("upserted"));
                row.insert("nMatched", n - upserted);
                row.insert("nUpserted", upserted);
            }
        }
        row.insert("numYield", 0);
        if let Ok(bytes) = crate::codec::encode_reply(reply) {
            row.insert("responseLength", count((21 + bytes.len()) as i64));
        }
        row.insert("protocol", "op_msg");
        self.finish(store, worker, row, millis);
    }

    fn finish(self, store: &Store, worker: &mut Worker, mut row: Document, millis: i64) {
        row.insert("millis", count(millis));
        row.insert("ts", bson::DateTime::now());
        operation::profile_client(&mut row);
        if let Some(owner) = crate::authorization::access::owner() {
            row.insert("user", owner.name.to_string());
            row.insert(
                "allUsers",
                vec![bson::doc! {"user":owner.name.name,"db":owner.name.db}],
            );
        } else {
            row.insert("allUsers", Bson::Array(Vec::new()));
            row.insert("user", "");
        }
        if let Some(filter) = self.filter {
            if !filter.query.matches(&row).unwrap_or(false) {
                return;
            }
        }
        if operation::truncate(&mut row).is_ok() {
            let _ = store.append_profile(worker, self.database, self.collection, &row);
        }
    }
}

fn failure(row: &mut Document, reply: &Document) {
    row.insert("ok", 0.0);
    for (from, to) in [
        ("errmsg", "errMsg"),
        ("codeName", "errName"),
        ("code", "errCode"),
    ] {
        if let Some(value) = reply.get(from) {
            row.insert(to, value.clone());
        }
    }
}
