//! Per-namespace latency accounting. The operation supplies the resolved
//! source, so a view keeps working across restarts and catalog changes.
use super::{number, Usage, MAX_NAMESPACES};
use bson::Document;
use std::collections::BTreeMap;
use std::time::Instant;

type Map = BTreeMap<String, Usage>;
const COMMAND: usize = 0;
const READ: usize = 1;
const WRITE: usize = 2;

pub(super) fn entry<'a>(usage: &'a mut Map, namespace: &str) -> Option<&'a mut Usage> {
    if !usage.contains_key(namespace) {
        if usage.len() >= MAX_NAMESPACES {
            return None;
        }
        usage.insert(namespace.to_owned(), Usage::default());
    }
    usage.get_mut(namespace)
}

/// Time each attempted update or deletion, and one run of consecutive
/// bulk inserts to the same collection. An ordered failure stops future
/// timers while still accounting for the statement that failed.
pub(crate) struct WriteTimer<'a> {
    database: &'a str,
    collection: &'a str,
    started: Instant,
}

impl<'a> WriteTimer<'a> {
    pub(crate) fn start(database: &'a str, collection: &'a str) -> Self {
        Self {
            database,
            collection,
            started: Instant::now(),
        }
    }
}

impl Drop for WriteTimer<'_> {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed().as_micros().min(i64::MAX as u128) as i64;
        if let Ok(registry) = crate::operation::registry() {
            let mut usage = registry
                .metrics
                .usage
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let ns = format!("{}.{}", self.database, self.collection);
            if let Some(row) = entry(&mut usage, &ns) {
                row.latencies[WRITE].record(elapsed);
            }
        }
    }
}

pub(super) struct Event<'a> {
    pub database: &'a str,
    pub name: &'a str,
    pub command: &'a Document,
    pub reply: &'a Document,
    pub source: Option<&'a str>,
    pub elapsed: i64,
}

impl Event<'_> {
    pub(super) fn namespace(&self) -> Option<String> {
        let collection = match self.name {
            "getMore" => self.command.get_str("collection").ok()?,
            "explain" => self
                .command
                .get_document("explain")
                .ok()?
                .values()
                .next()?
                .as_str()?,
            "dataSize" => {
                let ns = self.command.get_str(self.name).ok()?;
                let (db, collection) = ns.split_once('.')?;
                if db != self.database {
                    return None;
                }
                collection
            }
            name => self.command.get_str(name).ok()?,
        };
        if collection.is_empty()
            || collection.len() > 255
            || collection.starts_with("$cmd.")
            || collection.contains('\0')
        {
            return None;
        }
        Some(format!("{}.{collection}", self.database))
    }

    pub(super) fn record(&self, usage: &mut Map, ns: &str) {
        let success = number(self.reply, "ok") == 1;
        // Commands rejected while parsing fields never accessed a collection.
        if !success
            && !matches!(
                (self.name, number(self.reply, "code")),
                (
                    "aggregate" | "find" | "count" | "distinct",
                    2 | 26 | 166 | 291 | 292
                ) | ("dropIndexes", 27)
                    | ("collStats" | "collstats" | "listIndexes", 26 | 166)
            )
        {
            return;
        }
        let mut add = |namespace: &str, class: usize, n: i64| {
            if let Some(row) = entry(usage, namespace) {
                row.latencies[class].record_batch(self.elapsed, n);
            }
        };
        match self.name {
            "find" | "count" | "distinct" | "aggregate" => {
                // View reads run an aggregation on the source. Commands
                // converted to aggregation also access the view itself.
                let mut reads = 1;
                if let Some(source) = self.source {
                    add(source, READ, 1);
                    reads += i64::from(self.name != "aggregate");
                }
                add(ns, READ, reads);
            }
            "getMore" => add(ns, READ, 1),
            "insert" | "findAndModify" | "findandmodify" => add(ns, WRITE, 1),
            "create" => {
                if self.command.contains_key("timeseries") {
                    if let Ok(name) = self.command.get_str("create") {
                        if !crate::timeseries::is_bucket(name) {
                            let bucket =
                                format!("{}.{}{name}", self.database, crate::timeseries::PREFIX);
                            add(&bucket, COMMAND, 1);
                        }
                    }
                }
                add(ns, COMMAND, 1);
            }
            "createIndexes"
                if self.reply.contains_key("numIndexesBefore")
                    && self.reply.get("numIndexesBefore") == self.reply.get("numIndexesAfter") => {}
            "listIndexes" | "collStats" | "collstats" | "createIndexes" => {
                add(self.source.unwrap_or(ns), COMMAND, 1);
            }
            "dataSize" | "dropIndexes" | "collMod" => add(ns, COMMAND, 1),
            "explain" => {
                let explained = self
                    .command
                    .get_document("explain")
                    .ok()
                    .and_then(|doc| doc.keys().next())
                    .and_then(bson::FieldName::as_str);
                if matches!(explained, Some("find" | "count" | "distinct" | "aggregate")) {
                    if let Some(source) = self.source {
                        add(source, COMMAND, 1);
                    }
                    add(
                        ns,
                        COMMAND,
                        1 + i64::from(self.source.is_some() && explained != Some("aggregate")),
                    );
                }
            }
            _ => {}
        }
    }
}
