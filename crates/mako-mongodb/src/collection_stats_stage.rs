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
                _ => {
                    if let Some(value) = options.get("histograms") {
                        parse_flag(&"histograms".into(), value)?;
                    }
                    return Err(Error::unsupported(format!(
                        "$collStats {name} counters are not implemented"
                    )));
                }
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
        doc! {"$collStats":options}
    }

    pub(crate) fn read(
        self,
        store: &Store,
        worker: &mut Worker,
        database: &str,
        collection: &str,
    ) -> Result<Value> {
        let mut row = doc! {
            "ns": format!("{database}.{collection}"),
            "host": crate::operation::registry()?.host(),
            "localTime": bson::DateTime::now(),
        };
        let request = Request {
            database: database.into(),
            collection: collection.into(),
            scale: self.storage_scale.unwrap_or(1),
            wait_for_lock: self.wait_for_lock,
            help: false,
            deadline: None,
            detail: if self.storage_scale.is_some() {
                Detail::Storage
            } else if self.count {
                Detail::Count
            } else {
                Detail::Namespace
            },
        };
        let mut stats = store.collection_stats(worker, &request)?;
        if let Some(ns) = stats.remove("ns") {
            row.insert("ns", ns);
        }
        if matches!(request.detail, Detail::Namespace) {
            return Value::from_document(row);
        }
        let count = stats
            .get("count")
            .or_else(|| stats.get_document("timeseries").ok()?.get("bucketCount"))
            .cloned();
        if !self.wait_for_lock && count.is_none() {
            return Value::from_document(row);
        }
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
        Value::from_document(row)
    }
}

fn placement() -> Error {
    Error::new(
        40602,
        "Location40602",
        "$collStats is only valid as the first stage in a pipeline",
    )
}
