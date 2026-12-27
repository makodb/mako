//! Command parsing and target selection for chunk operations. Legacy
//! split and merge have some uncoded error replies. Keep these separate
//! from failures while committing the catalog update.
use super::collection::format_key;
use super::*;
use crate::{
    compare::compare_documents as compare,
    query::Query,
    storage::{routing::invalid, DocumentTransaction},
};
use bson::{oid::ObjectId, Timestamp};

fn integer(cmd: &Document, key: &str) -> Result<Option<i32>> {
    let Some(value) = cmd
        .get(key)
        .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
    else {
        return Ok(None);
    };
    crate::key::numeric_i32(value)?
        .map(Some)
        .ok_or_else(|| wrong_type(&format!("mergeAllChunksOnShard.{key}"), value, "int"))
}

pub(super) fn validate(name: &str, cmd: &Document) -> Result<()> {
    if name == "mergeAllChunksOnShard" {
        string(cmd, name, "shard")?;
        let ns = string(cmd, name, name)?;
        if ns
            .split_once('.')
            .is_none_or(|(db, c)| db.is_empty() || c.is_empty())
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "invalid namespace specified for request",
            ));
        }
        integer(cmd, "maxNumberOfChunksToMerge")?;
        integer(cmd, "maxTimeProcessingChunksMS")?;
    } else {
        string(cmd, name, name)?;
        if let Some(v) = cmd
            .get("find")
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined | Bson::Document(_)))
        {
            return Err(wrong_type("clearJumboFlag.find", v, "object"));
        }
        if let Some(v) = cmd
            .get("bounds")
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
        {
            for (i, value) in v
                .as_array()
                .ok_or_else(|| wrong_type("clearJumboFlag.bounds", v, "array"))?
                .iter()
                .enumerate()
            {
                if value.as_document().is_none() {
                    return Err(wrong_type(
                        &format!("clearJumboFlag.bounds.{i}"),
                        value,
                        "object",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn legacy_error(message: impl Into<String>) -> Document {
    doc! {"ok":0.0,"errmsg":message.into()}
}

pub(crate) fn field_value(name: &str, value: &Bson) -> Result<String> {
    let mut bytes = Vec::new();
    crate::bson_diagnostic::value(&mut bytes, value)?;
    Ok(format!("{name}: {}", String::from_utf8_lossy(&bytes)))
}

fn legacy_type(name: &str, expected: &str, value: &Bson) -> Result<String> {
    Ok(format!(
        "wrong type for '{name}' field, expected {expected}, found {}",
        field_value(name, value)?
    ))
}

pub(super) fn options(msg: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", msg)
}

fn target_error(clear: bool, message: &str) -> Result<Document> {
    if clear {
        Err(options(message))
    } else {
        Ok(legacy_error(message))
    }
}

pub(super) fn execute(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    name: &str,
    cmd: &Document,
) -> Result<Document> {
    let ns = string(cmd, name, name)?;
    let _binary = crate::collation::Collation::default().enter();
    if name == "mergeChunks" {
        let Some(value) = cmd.get("bounds") else {
            return Ok(legacy_error("no bounds were specified"));
        };
        let Some(pair) = value.as_array() else {
            return Ok(legacy_error(legacy_type("bounds", "vector array", value)?));
        };
        if pair.is_empty() {
            return Ok(legacy_error("no bounds were specified"));
        }
        if pair.len() != 2 {
            return Ok(legacy_error("only a min and max bound may be specified"));
        }
        for (i, value) in pair.iter().enumerate() {
            let Some(point) = value.as_document() else {
                let reason = legacy_type(&i.to_string(), "object", value)?;
                return Ok(legacy_error(format!(
                    "error parsing element {i} of field bounds :: caused by :: {reason}"
                )));
            };
            if point.is_empty() {
                return Ok(legacy_error(if i == 0 {
                    "no min key specified"
                } else {
                    "no max key specified"
                }));
            }
        }
    }
    store.transaction(worker, |tx| {
        if name == "mergeAllChunksOnShard" {
            let shard = string(cmd, name, "shard")?;
            if shard != "config" || tx.config_shard()?.is_none() {
                return Err(Error::new(
                    70,
                    "ShardNotFound",
                    format!("Shard {shard} not found"),
                ));
            }
            let mut map = ChunkMap::load(tx, ns, true)?;
            let limit = integer(cmd, "maxNumberOfChunksToMerge")?.unwrap_or(1000);
            let millis = integer(cmd, "maxTimeProcessingChunksMS")?;
            tx.merge_eligible(&mut map, &node.limits, limit, millis)?;
            return Ok(doc! {"ok":1.0});
        }
        let mut map = ChunkMap::load(tx, ns, false)?;
        match name {
            "mergeChunks" => map.merge(tx, cmd),
            "split" | "clearJumboFlag" => map.target(tx, cmd, name == "clearJumboFlag"),
            _ => Err(invalid()),
        }
    })
}

pub(crate) struct ChunkMap {
    pub row: Document,
    pub chunks: Vec<Document>,
    pub version: Timestamp,
}

impl ChunkMap {
    pub(crate) fn load(
        tx: &mut DocumentTransaction<'_>,
        ns: &str,
        merge_all: bool,
    ) -> Result<Self> {
        let (db, coll) = ns.split_once('.').unwrap_or((ns, ""));
        if !merge_all {
            if db.is_empty() {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    " is not a valid db name",
                ));
            }
            tx.database_version(db)?;
        }
        let row = tx.routing_entry(db, coll)?.ok_or_else(|| {
            if merge_all {
                Error::new(
                    117,
                    "ConflictingOperationInProgress",
                    format!("Sharded collection '{ns}' no longer exists"),
                )
            } else {
                Error::new(
                    118,
                    "NamespaceNotSharded",
                    format!(
                        "Expected collection {} to be sharded",
                        ns.strip_suffix('.').unwrap_or(ns)
                    ),
                )
            }
        })?;
        if row.get_bool("unsplittable") == Ok(true) {
            let reason = if merge_all {
                format!("Can't execute mergeChunks on unsharded collection {ns}")
            } else {
                format!("Expected collection {ns} to be sharded")
            };
            return Err(Error::new(118, "NamespaceNotSharded", reason));
        }
        let chunks = tx.routing_chunks(&row)?;
        Self::from_sorted(row, chunks)
    }

    pub(crate) fn from_sorted(row: Document, chunks: Vec<Document>) -> Result<Self> {
        let version = chunks
            .iter()
            .filter_map(|c| c.get_timestamp("lastmod").ok())
            .max_by_key(|t| (t.time, t.increment))
            .ok_or_else(invalid)?;
        Ok(Self {
            row,
            chunks,
            version,
        })
    }

    pub fn key(&self) -> Result<&Document> {
        self.row.get_document("key").map_err(|_| invalid())
    }
    pub fn ns(&self) -> Result<&str> {
        self.row.get_str("_id").map_err(|_| invalid())
    }

    pub fn bump(&mut self) -> Result<Timestamp> {
        self.version.increment = self
            .version
            .increment
            .checked_add(1)
            .ok_or_else(|| Error::new(15, "Overflow", "chunk version overflow"))?;
        Ok(self.version)
    }

    pub fn point(&self, i: usize, field: &str) -> Result<&Document> {
        self.chunks
            .get(i)
            .and_then(|c| c.get_document(field).ok())
            .ok_or_else(invalid)
    }

    /// Ranges are closed on the left. A global MaxKey targets the final
    /// chunk so a split there gets the same boundary diagnostic as MinKey.
    pub fn locate(&self, point: &Document) -> Result<usize> {
        let (mut a, mut b) = (0, self.chunks.len());
        while a < b {
            let mid = a + (b - a) / 2;
            if compare(self.point(mid, "max")?, point)?.is_gt() {
                b = mid;
            } else {
                a = mid + 1;
            }
        }
        Ok(a.min(self.chunks.len().checked_sub(1).ok_or_else(invalid)?))
    }

    fn stale(&self, message: String) -> Result<Error> {
        let received = doc! {"e":ObjectId::from_bytes([0,0,0,0,255,255,255,255,255,255,255,255]),
        "t":Timestamp{time:u32::MAX,increment:u32::MAX},"v":Timestamp{time:0,increment:0}};
        let wanted = doc! {"e":self.row.get_object_id("lastmodEpoch").map_err(|_|invalid())?,
        "t":self.row.get_timestamp("timestamp").map_err(|_|invalid())?,"v":self.version};
        Ok(Error::new(13388, "StaleConfig", message).with_details(
            doc! {"ns":self.ns()?,"vReceived":received,"vWanted":wanted,"shardId":"config"},
        ))
    }

    fn merge(&mut self, tx: &mut DocumentTransaction<'_>, cmd: &Document) -> Result<Document> {
        let (a, b) = bounds(cmd)?;
        let Some((lo, hi)) = normalize_bounds(self.key()?, a, b) else {
            return bad_bounds(self.key()?, a, b);
        };
        if !compare(&lo, &hi)?.is_lt() {
            return Err(Error::new(
                8,
                "UnknownError",
                "the specified max bound must be greater than the specified min bound",
            ));
        }
        let first = self.locate(&lo)?;
        if !compare(self.point(first, "min")?, &lo)?.is_eq() {
            return Err(self.stale(format!(
                "Range with bounds [{}, {}) is not owned by this shard.",
                format_key(&lo)?,
                format_key(&hi)?
            ))?);
        }
        let mut last = first;
        while last + 1 < self.chunks.len() && compare(self.point(last, "max")?, &hi)?.is_lt() {
            last += 1;
        }
        if !compare(self.point(last, "max")?, &hi)?.is_eq() {
            return Err(self.stale(format!(
                "Shard does not contain a sequence of chunks that exactly fills the range [{}, {})",
                format_key(&lo)?,
                format_key(&hi)?
            ))?);
        }
        tx.merge_chunks(self, first, last, false)?;
        Ok(doc! {"ok":1.0})
    }

    fn target(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        cmd: &Document,
        clear: bool,
    ) -> Result<Document> {
        if !clear {
            for field in ["find", "middle", "bounds"] {
                if let Some(value) = cmd.get(field) {
                    let array = field == "bounds";
                    if (array && value.as_array().is_none())
                        || (!array && value.as_document().is_none())
                    {
                        return Ok(legacy_error(legacy_type(
                            field,
                            if array { "array" } else { "object" },
                            value,
                        )?));
                    }
                }
            }
        }
        let find = cmd
            .get_document("find")
            .ok()
            .filter(|q| clear || !q.is_empty());
        let middle = cmd
            .get_document("middle")
            .ok()
            .filter(|q| !clear && !q.is_empty());
        let range = cmd
            .get_array("bounds")
            .ok()
            .filter(|r| clear || !r.is_empty());
        if find.is_some() && range.is_some() {
            return target_error(clear, "cannot specify bounds and find at the same time");
        }
        if middle.is_some() && find.is_some() {
            return Ok(legacy_error("cannot specify find and middle together"));
        }
        if middle.is_some() && range.is_some() {
            return Ok(legacy_error("cannot specify bounds and middle together"));
        }
        let key = self.key()?;
        let index = if let Some(raw) = middle {
            let Some(point) = normalize(key, raw) else {
                return Ok(legacy_error(format!(
                    "new split key {} is not valid for shard key pattern {}",
                    format_key(raw)?,
                    format_key(key)?
                )));
            };
            let index = self.locate(&point)?;
            let lo = self.point(index, "min")?;
            let hi = self.point(index, "max")?;
            if compare(lo, &point)?.is_eq() || compare(hi, &point)?.is_eq() {
                return Ok(legacy_error(format!(
                    "new split key {} is a boundary key of existing chunk [{},{})",
                    format_key(&point)?,
                    format_key(lo)?,
                    format_key(hi)?
                )));
            }
            for ((field, kind), (_, value)) in key.iter().zip(&point) {
                let name = field.as_str().ok_or_else(invalid)?;
                if kind.as_str() == Some("hashed")
                    && !matches!(value, Bson::Int64(_) | Bson::MinKey | Bson::MaxKey)
                {
                    return Err(Error::new(87,"CannotSplit",format!(
                        "split failed :: caused by :: splitChunk cannot split chunk [{}, {}), split point {}Value of type '{}' is not allowed for hashed fields",
                        format_key(lo)?,format_key(hi)?,field_value(name,value)?,crate::command::bson_type_name(value))));
                }
                if value.as_document().is_some_and(|d| {
                    d.keys()
                        .any(|field| field.as_str().is_some_and(|k| k.starts_with('$')))
                }) {
                    return Err(Error::bad_value(format!("split failed :: caused by :: Command error committing internal transaction :: caused by :: Shard key element {} is not valid for storage", field_value(name,value)?)));
                }
            }
            tx.split_chunk(self, index, point)?;
            return Ok(doc! {"ok":1.0});
        } else if let Some(query) = find {
            if clear && collection::hashed(key) {
                return Err(options(
                    "clearJumboFlag requires bounds for a hashed shard key",
                ));
            }
            let Some(point) = find_key(key, query)? else {
                let msg = format!("no shard key found in chunk query {}", format_key(query)?);
                return if clear {
                    Err(Error::new(51260, "Location51260", msg))
                } else {
                    Ok(legacy_error(msg))
                };
            };
            self.locate(&point)?
        } else if let Some(range) = range {
            if clear && range.len() != 2 {
                return Err(options("bounds can only have exactly 2 elements"));
            }
            if range.len() < 2 {
                return Ok(legacy_error("upper bound not specified"));
            }
            let (a, b) = bounds(cmd)?;
            let (lo, hi) = if clear {
                (
                    normalize(key, a).unwrap_or_default(),
                    normalize(key, b).unwrap_or_default(),
                )
            } else if let Some(pair) = normalize_bounds(key, a, b) {
                pair
            } else {
                return bad_bounds(key, a, b);
            };
            let i = self.locate(&lo)?;
            if !compare(&lo, self.point(i, "min")?)?.is_eq()
                || !compare(&hi, self.point(i, "max")?)?.is_eq()
            {
                let msg = format!(
                    "no chunk found with the shard key bounds [{}, {})",
                    format_key(&lo)?,
                    format_key(&hi)?
                );
                return if clear {
                    Err(Error::new(51261, "Location51261", msg))
                } else {
                    Ok(legacy_error(msg))
                };
            }
            i
        } else {
            return target_error(
                clear,
                if clear {
                    "need to specify find or bounds"
                } else {
                    "need to specify find/bounds or middle"
                },
            );
        };
        if clear {
            tx.clear_jumbo(self, index)?;
        } else {
            let point = tx.split_point(self, index)?;
            tx.split_chunk(self, index, point)?;
        }
        Ok(doc! {"ok":1.0})
    }
}

pub(super) fn bounds(cmd: &Document) -> Result<(&Document, &Document)> {
    let range = cmd.get_array("bounds").map_err(|_| invalid())?;
    let at = |i: usize| {
        range.get(i).and_then(Bson::as_document).ok_or_else(|| {
            Error::new(
                10065,
                "Location10065",
                format!("invalid parameter: expected an object ({i})"),
            )
        })
    };
    Ok((at(0)?, at(1)?))
}

pub(super) fn normalize(key: &Document, point: &Document) -> Option<Document> {
    if point.len() != key.len() {
        return None;
    }
    key.keys()
        .map(|k| {
            let v = point.get(k)?;
            if matches!(v, Bson::Array(_)) {
                return None;
            }
            Some((k.clone(), v.clone()))
        })
        .collect()
}

fn normalize_bounds(key: &Document, a: &Document, b: &Document) -> Option<(Document, Document)> {
    Some((normalize(key, a)?, normalize(key, b)?))
}

fn bad_bounds(key: &Document, a: &Document, b: &Document) -> Result<Document> {
    Ok(legacy_error(format!(
        "shard key bounds [{},{}) are not valid for shard key pattern {}",
        format_key(a)?,
        format_key(b)?,
        format_key(key)?
    )))
}

pub(crate) fn key_value(kind: &Bson, value: &Bson) -> Result<Bson> {
    if kind.as_str() == Some("hashed") {
        crate::expression::hashed_index_key(value)
    } else {
        Ok(value.clone())
    }
}

/// Extract exact equality predicates, including a parent object equality
/// for a dotted field. Only hash query values, never pre-hashed bounds.
pub(super) fn find_key(key: &Document, raw: &Document) -> Result<Option<Document>> {
    let mut query = Query::parse(raw)?;
    query.normalize();
    let equalities = query.equalities();
    let mut result = Document::new();
    for (field, kind) in key {
        let path = field.split('.').collect::<Vec<_>>();
        let mut found = None;
        for (parts, root) in &equalities {
            let Some(tail) = path.strip_prefix(*parts) else {
                continue;
            };
            let Some(v) = tail
                .iter()
                .try_fold(*root, |v, name| v.as_document()?.get(name))
            else {
                continue;
            };
            if matches!(v, Bson::Array(_) | Bson::RegularExpression(_)) {
                return Ok(None);
            }
            if let Some(previous) = found {
                if !crate::compare::compare(previous, v)?.is_eq() {
                    return Ok(None);
                }
            }
            found = Some(v);
        }
        let Some(value) = found else { return Ok(None) };
        result.insert(field.clone(), key_value(kind, value)?);
    }
    Ok(Some(result))
}
