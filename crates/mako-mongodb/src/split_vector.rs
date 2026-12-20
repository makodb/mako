//! Commands that inspect a shard-key index without changing its chunk map.
use crate::{
    administrative::Request,
    ddl_request::{missing, wrong_type, wrong_types},
    error::{Error, Result},
    storage::{Store, Worker},
};
use bson::{doc, Document};
use std::collections::HashSet;

const MB: i64 = 1 << 20;

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        "splitVector" | "autoSplitVector" | "checkShardingIndex"
    )
}

pub(crate) struct Range<'a> {
    pub key: &'a Document,
    pub min: &'a Document,
    pub max: &'a Document,
}

#[derive(Clone, Copy)]
pub(crate) enum Method {
    Median {
        limit: usize,
    },
    Sized {
        bytes: u64,
        objects: u64,
        limit: usize,
    },
    Automatic {
        bytes: u64,
        limit: usize,
    },
}

fn options(message: &str) -> Error {
    Error::new(72, "InvalidOptions", message)
}

fn illegal(message: &str) -> Error {
    Error::new(20, "IllegalOperation", message)
}

fn legacy_failure(message: &str) -> Result<Document> {
    if crate::router::active() {
        return Err(Error::new(8, "UnknownError", message));
    }
    Ok(doc! { "ok":0.0, "errmsg":message })
}

fn help(name: &str) -> Result<Document> {
    let message = if crate::router::active() {
        crate::router::help(name)
    } else {
        crate::command_listing::descriptor(name)
            .and_then(|d| d.get_str("help").ok())
            .unwrap_or("no help defined")
    };
    Ok(doc! {"help":format!("help for: {name} {message}"),"ok":1.0})
}

pub(crate) fn execute(
    store: &Store,
    worker: &mut Worker,
    command: &Document,
    raw: Option<&[u8]>,
    name: &str,
    sequences: bool,
) -> Result<Document> {
    if name == "autoSplitVector" {
        let request = if crate::router::active() {
            Request::parse(command, raw, name, false)?
        } else {
            Request::internal(command, raw, name)?
        };
        return automatic(store, worker, &request);
    }
    let request = Request::legacy(command, raw, name, sequences)?;
    if request.help_requested()? {
        return help(name);
    }
    crate::operation::set_deadline(request.options(false)?);
    let cmd = &request.metadata.command;
    let target = request.fields.0[0].value.as_ref();
    let ns = target.as_str().ok_or_else(|| {
        Error::bad_value(format!(
            "collection name has invalid type {}",
            crate::command::bson_type_name(target)
        ))
    })?;
    let (db, coll) = crate::data_size::split_namespace(ns)?;
    if crate::data_size::invalid_database(db) || coll.is_empty() {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid namespace specified '{ns}'"),
        ));
    }
    if crate::router::active() && db.as_bytes() != request.metadata.database {
        return Err(illegal(
            "Performing splitVector across dbs isn't supported via mongos",
        ));
    }
    let check = name == "checkShardingIndex";
    let Some(key) = cmd
        .get_document("keyPattern")
        .ok()
        .filter(|k| !k.is_empty())
    else {
        return legacy_failure(if check {
            "no key pattern found in checkShardingindex"
        } else {
            "no key pattern found in splitVector"
        });
    };
    if check {
        if key.len() == 1 && key.contains_key("_id") {
            return Ok(doc! { "idskip":true, "ok":1.0 });
        }
        return store.read_transaction(worker, |tx| tx.check_sharding_index(db, coll, key));
    }
    let empty = Document::new();
    let min = cmd.get_document("min").unwrap_or(&empty);
    let max = cmd.get_document("max").unwrap_or(&empty);
    if min.is_empty() != max.is_empty() {
        return legacy_failure("either provide both min and max or leave both empty");
    }
    let range = Range { key, min, max };
    let method = legacy_method(cmd)?;
    store.read_transaction(worker, |tx| tx.split_vector(db, coll, &range, method))
}

fn legacy_method(cmd: &Document) -> Result<Method> {
    let number = |name: &str| {
        cmd.get(name)
            .map(crate::key::numeric_i64)
            .transpose()
            .map(Option::flatten)
    };
    let objects = number("maxChunkObjects")?.unwrap_or(250_000);
    if objects <= 0 {
        return Err(options("maxChunkObjects must be greater than 0"));
    }
    let bytes = if let Some(mb) = number("maxChunkSize")? {
        if !(1..=1024).contains(&mb) {
            return Err(options(
                "maxChunkSize must lie within the range [1MB, 1024MB]",
            ));
        }
        mb * MB
    } else if let Some(bytes) = number("maxChunkSizeBytes")? {
        if !(MB..=1024 * MB).contains(&bytes) {
            return Err(options(
                "The specified max chunk size must lie within the range [1MB, 1024MB]",
            ));
        }
        bytes
    } else {
        0
    };
    // The legacy scan treats zero as unlimited. A negative count reaches
    // the stopping condition before it can collect a split key.
    let limit = match number("maxSplitPoints")? {
        None | Some(0) => usize::MAX,
        Some(n) => n.max(0) as usize,
    };
    if cmd
        .get("force")
        .map(crate::operation_command::truthy)
        .transpose()?
        .unwrap_or(false)
    {
        return Ok(Method::Median {
            limit: limit.min(1),
        });
    }
    Ok(Method::Sized {
        bytes: bytes as u64,
        objects: objects as u64,
        limit,
    })
}

fn automatic(store: &Store, worker: &mut Worker, request: &Request<'_>) -> Result<Document> {
    let mut seen = HashSet::new();
    let (mut key, mut min, mut max, mut target, mut limit) = (None, None, None, None, None);
    for field in request.fields.0.iter().skip(1) {
        if field.is_null()
            && matches!(
                field.name.as_str(),
                Some("min" | "max" | "keyPattern" | "maxChunkSizeBytes" | "limit")
            )
        {
            continue;
        }
        let value = field.value.as_ref();
        let path = format!("autoSplitVector.{}", field.name);
        match field.name.as_str() {
            Some(k @ ("keyPattern" | "min" | "max")) => {
                let object = value
                    .as_document()
                    .ok_or_else(|| wrong_type(&path, value, "object"))?;
                match k {
                    "min" => min = Some(object),
                    "max" => max = Some(object),
                    _ => key = Some(object),
                }
            }
            Some("maxChunkSizeBytes") => {
                target = Some(
                    crate::key::numeric_i64(value)?
                        .ok_or_else(|| wrong_types(&path, value, "long, decimal, double, int"))?,
                );
            }
            Some("limit") => {
                limit = Some(
                    value
                        .as_i32()
                        .ok_or_else(|| wrong_type(&path, value, "int"))?,
                )
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, "autoSplitVector")?;
    }
    let key = key.ok_or_else(|| missing("autoSplitVector.keyPattern"))?;
    let max = max.ok_or_else(|| missing("autoSplitVector.max"))?;
    let bytes = target.ok_or_else(|| missing("autoSplitVector.maxChunkSizeBytes"))?;
    let min = min.ok_or_else(|| missing("autoSplitVector.min"))?;
    let (db, coll) = request.collection()?;
    if request.help_requested()? {
        return help("autoSplitVector");
    }
    crate::operation::set_deadline(request.options(false)?);
    if !store.config_server() {
        return Err(illegal(
            "The autoSplitVector command can only be invoked on shards (no CSRS).",
        ));
    }
    if !(MB..=1024 * MB).contains(&bytes) {
        return Err(options(
            "maxChunksSizeBytes must lie within the range [1MB, 1024MB]",
        ));
    }
    let limit = limit.unwrap_or(i32::MAX);
    if limit <= 0 {
        return Err(options("autoSplitVector expects a positive limit"));
    }
    let range = Range { key, min, max };
    let method = Method::Automatic {
        bytes: bytes as u64,
        limit: limit as usize,
    };
    store.read_transaction(worker, |tx| tx.split_vector(db, coll, &range, method))
}
