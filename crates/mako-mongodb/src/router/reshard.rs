//! The public reshardCollection request. Keep the normalized arguments
//! with the durable operation so retries can be matched after a restart.
use super::*;
use crate::ddl_request::{unknown, wrong_types};
use bson::Uuid;

const NAME: &str = "reshardCollection";
const FIELDS: &[&str] = &[
    NAME,
    "key",
    "unique",
    "collation",
    "numInitialChunks",
    "numSamplesPerChunk",
    "collectionUUID",
    "reshardingUUID",
    "forceRedistribution",
    "zones",
    "shardDistribution",
    "_presetReshardedChunks",
    "help",
    "readConcern",
    "writeConcern",
    "maxTimeMS",
];

pub(crate) struct Reshard<'a> {
    pub ns: &'a str,
    pub key: &'a Document,
    pub uuid: Option<Uuid>,
    pub args: Document,
}

fn present(v: &Bson) -> bool {
    !matches!(v, Bson::Null | Bson::Undefined)
}

fn ranges(name: &str, value: &Bson) -> Result<Vec<Document>> {
    let path = format!("{NAME}.{name}");
    let values = value
        .as_array()
        .ok_or_else(|| wrong_type(&path, value, "array"))?;
    let (label, bounded) = match name {
        "zones" => ("zone", true),
        "shardDistribution" => ("shard", false),
        _ => ("recipientShardId", true),
    };
    let mut ranges = Vec::new();
    for (i, entry) in values.iter().enumerate() {
        if !present(entry) {
            continue;
        }
        let entry = entry
            .as_document()
            .ok_or_else(|| wrong_type(&format!("{path}.{i}"), entry, "object"))?;
        let mut row = Document::new();
        for (key, value) in entry {
            match key.as_str() {
                Some("min" | "max") => {
                    if present(value) {
                        if !matches!(value, Bson::Document(_)) {
                            return Err(wrong_type(&format!("{path}.{key}"), value, "object"));
                        }
                        row.insert(key, value);
                    }
                }
                Some(k) if k == label => {
                    if present(value) {
                        if value.as_str().is_none() {
                            return Err(wrong_type(&format!("{path}.{k}"), value, "string"));
                        }
                        row.insert(k, value);
                    }
                }
                _ if name == "zones" => continue,
                _ => return Err(unknown(&path, key)),
            }
        }
        if bounded {
            for key in ["max", "min"] {
                if !row.contains_key(key) {
                    return Err(missing(&format!("{path}.{key}")));
                }
            }
        }
        if !row.contains_key(label) {
            return Err(missing(&format!("{path}.{label}")));
        }
        ranges.push(row);
    }
    Ok(ranges)
}

impl<'a> Reshard<'a> {
    pub fn parse(cmd: &'a Document) -> Result<Self> {
        let mut args = Document::new();
        let mut uuid = None;
        let mut key = None;
        for (field, value) in cmd {
            crate::ddl_request::field(NAME, field, FIELDS)?;
            if !present(value) {
                continue;
            }
            let Some(name) = field.as_str() else { continue };
            let path = format!("{NAME}.{name}");
            match name {
                "key" | "collation" => {
                    let doc = value
                        .as_document()
                        .ok_or_else(|| wrong_type(&path, value, "object"))?;
                    if name == "key" {
                        key = Some(doc);
                    }
                    args.insert(name, value);
                }
                "unique" | "forceRedistribution" => {
                    let enabled = value
                        .as_bool()
                        .ok_or_else(|| wrong_type(&path, value, "bool"))?;
                    args.insert(name, enabled);
                }
                "numInitialChunks" | "numSamplesPerChunk" => {
                    let count = crate::key::numeric_i64(value)?
                        .ok_or_else(|| wrong_types(&path, value, "int, long, double, decimal"))?;
                    args.insert(name, count);
                }
                "collectionUUID" | "reshardingUUID" => {
                    let parsed = Uuid::from_bytes(crate::session::uuid(&path, value)?);
                    if name == "collectionUUID" {
                        uuid = Some(parsed);
                    }
                    args.insert(name, parsed);
                }
                "zones" | "shardDistribution" | "_presetReshardedChunks" => {
                    args.insert(name, ranges(name, value)?);
                }
                _ => (),
            }
        }
        let key = key.ok_or_else(|| missing("reshardCollection.key"))?;
        let ns = placement::namespace(cmd, NAME, NAME)?;
        Ok(Self {
            ns,
            key,
            uuid,
            args,
        })
    }

    pub fn execute(&self, node: &Node, store: &Store, worker: &mut Worker) -> Result<Document> {
        node.replacements.submit(store, worker, |tx| {
            let (db, coll) = placement::ddl_target(tx, self.ns)?;
            tx.begin_reshard(db, coll, self, node.limits.reshard_millis())
        })
    }
}
