//! A single $collStats source document. Downstream operators consume it
//! through the same paged executor as a literal document source.
use super::{parse_flag, parse_scale, Detail, Request};
use crate::{
    ddl_request::{unknown, wrong_type},
    error::{Error, Result},
    expression_value::Value,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document};

#[derive(Default)]
pub(crate) struct Stage {
    latency: Option<bool>,
    query_exec: bool,
    count: bool,
    storage_scale: Option<i32>,
    wait_for_lock: bool,
}

impl Stage {
    pub(crate) fn parse(values: &[Bson]) -> Result<(Self, &[Bson])> {
        let Some(operand) = values
            .first()
            .and_then(Bson::as_document)
            .and_then(|stage| stage.get("$collStats"))
        else {
            return Err(placement());
        };
        let Some(fields) = operand.as_document() else {
            let mut message =
                b"$collStats must take a nested object but found: $collStats: ".to_vec();
            crate::bson_diagnostic::value(&mut message, operand)?;
            return Err(Error::from_bytes(5447000, "Location5447000", message));
        };
        let mut stage = Self {
            wait_for_lock: true,
            ..Self::default()
        };
        for (name, value) in fields {
            let kind = name.as_str();
            if !matches!(
                kind,
                Some("count" | "storageStats" | "latencyStats" | "queryExecStats")
            ) {
                return Err(unknown("$collStats", name));
            }
            if matches!(value, Bson::Null | Bson::Undefined) {
                continue;
            }
            let options = value
                .as_document()
                .ok_or_else(|| wrong_type(&format!("$collStats.{name}"), value, "object"))?;
            match kind {
                Some("count" | "queryExecStats") if !options.is_empty() => {
                    let mut message = b"expected an empty object, but got ".to_vec();
                    crate::bson_diagnostic::value(&mut message, value)?;
                    return Err(Error::from_bytes(31170, "Location31170", message));
                }
                Some("count") => stage.count = true,
                Some("queryExecStats") => stage.query_exec = true,
                Some("storageStats") => {
                    let mut scale = 1;
                    for (key, value) in options {
                        match key.as_str() {
                            Some("scale") if !matches!(value, Bson::Null | Bson::Undefined) => {
                                scale = parse_scale(
                                    value,
                                    "$collStats.storageStats.scale",
                                    "double, int, long, decimal",
                                )?;
                            }
                            Some("verbose" | "numericOnly" | "waitForLock") => {
                                let flag = parse_flag(key, value)?;
                                if key == "waitForLock" {
                                    stage.wait_for_lock = flag;
                                }
                            }
                            // The reference ignores unrecognized storage options.
                            _ => (),
                        }
                    }
                    stage.storage_scale = Some(scale);
                }
                Some("latencyStats") => {
                    let mut histograms = false;
                    for (key, value) in options {
                        if key != "histograms" {
                            return Err(unknown("$collStats.latencyStats", key));
                        }
                        histograms = parse_flag(key, value)?;
                    }
                    stage.latency = Some(histograms);
                }
                _ => unreachable!(),
            }
        }
        if values[1..]
            .iter()
            .any(|stage| stage.as_document().unwrap().contains_key("$collStats"))
        {
            return Err(placement());
        }
        Ok((stage, &values[1..]))
    }

    pub(crate) fn describe(&self, spec: &Document) -> Document {
        let mut options = Document::new();
        if self.latency.is_some() {
            options.insert(
                "latencyStats",
                spec.get_document("latencyStats").unwrap().clone(),
            );
        }
        if let Some(scale) = self.storage_scale {
            let original = spec.get_document("storageStats").unwrap();
            let mut storage = Document::new();
            if !matches!(
                original.get("scale"),
                None | Some(Bson::Null | Bson::Undefined)
            ) {
                storage.insert("scale", scale);
            }
            storage.extend(doc! {
                "verbose":original.get_bool("verbose").unwrap_or(false),
                "waitForLock":self.wait_for_lock,
                "numericOnly":original.get_bool("numericOnly").unwrap_or(false)
            });
            options.insert("storageStats", storage);
        }
        if self.count {
            options.insert("count", doc! {});
        }
        if self.query_exec {
            options.insert("queryExecStats", doc! {});
        }
        doc! {"$collStats":options}
    }

    pub(crate) fn read(
        self,
        store: &Store,
        worker: &mut Worker,
        database: &str,
        collection: &str,
    ) -> Result<Value> {
        let registry = crate::operation::registry()?;
        let ns = format!("{database}.{collection}");
        let mut row = doc! {
            "ns": &ns,
            "host": registry.host(),
            "localTime": bson::DateTime::now(),
        };
        if crate::router::active() {
            row.insert("shard", "config");
        } else if let Some(node) = store.replica.get() {
            if let Some(peer) = node.shard_peer.as_ref().filter(|p| p.config) {
                let membership = peer.membership(node)?;
                if let Ok(owner) = membership.get_str("shardName") {
                    row.insert("shard", owner);
                }
            }
        }
        if let Some(histograms) = self.latency {
            row.insert(
                "latencyStats",
                registry.metrics.collection_latency(&ns, histograms),
            );
        }
        let request = Request {
            database: database.into(),
            collection: collection.into(),
            scale: self.storage_scale.unwrap_or(1),
            wait_for_lock: self.wait_for_lock,
            help: false,
            query_exec: self.query_exec,
            deadline: None,
            detail: if self.storage_scale.is_some() {
                Detail::Storage
            } else if self.count {
                Detail::Count
            } else if self.query_exec {
                Detail::Query
            } else {
                Detail::Namespace
            },
        };
        // The latency snapshot precedes all collection lookups. Each
        // requested statistic adds one read on the physical namespace.
        let reads = i64::from(self.count)
            + i64::from(self.query_exec)
            + i64::from(self.storage_scale.is_some());
        let start = std::time::Instant::now();
        let mut stats = match store.collection_stats(worker, &request) {
            Ok(stats) => stats,
            Err(err) => {
                // The first failed lookup stops execution.
                registry.metrics.stats_reads(&ns, start.elapsed(), 1);
                return Err(err);
            }
        };
        if let Some(Bson::String(physical)) = stats.remove("ns") {
            registry.metrics.stats_reads(
                &physical,
                start.elapsed(),
                reads + i64::from(physical != ns),
            );
            row.insert("ns", physical);
        }
        // MongoDB writes a second namespace immediately before latencyStats.
        // A field path reads the physical one, whereas clients decoding to
        // a map see the logical one.
        let finish = |row: Document| {
            if self.latency.is_none() {
                return Value::from_document(row);
            }
            let mut fields: Vec<_> = row.into_iter().collect();
            fields.insert(3, ("ns".into(), Bson::String(ns)));
            Value::from_reply_fields(fields)
        };
        if matches!(request.detail, Detail::Namespace) {
            return finish(row);
        }
        let count = stats
            .get("count")
            .or_else(|| stats.get_document("timeseries").ok()?.get("bucketCount"))
            .cloned();
        if !self.wait_for_lock && count.is_none() {
            return finish(row);
        }
        let scans = stats.remove("queryExecStats");
        if self.storage_scale.is_some() {
            stats.remove("ok");
            row.insert("storageStats", stats);
        }
        if self.count {
            row.insert(
                "count",
                count.ok_or_else(|| {
                    Error::new(1, "InternalError", "collection statistics missing count")
                })?,
            );
        }
        if let Some(scans) = scans {
            row.insert("queryExecStats", scans);
        }
        finish(row)
    }
}

fn placement() -> Error {
    Error::new(
        40602,
        "Location40602",
        "$collStats is only valid as the first stage in a pipeline",
    )
}
