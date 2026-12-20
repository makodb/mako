//! Index-backed chunk boundaries. The catalog, byte totals and candidate keys
//! are all read at the same storage position. No collection is materialized.
use super::*;
use crate::{
    compare::compare_documents,
    index_bounds::{Bounds, Endpoint},
    router::collection::format_key,
    split_vector::{Method, Range},
};

impl DocumentTransaction<'_> {
    fn split_source(&mut self, db: &str, coll: &str) -> Result<Option<Collection>> {
        // A legal command target need not be a creatable catalog namespace.
        if catalog_key(db, coll).is_err() {
            return Ok(None);
        }
        self.reject_view(db, coll)?;
        self.metadata(db, coll, false)
    }

    pub(crate) fn check_sharding_index(
        &mut self,
        db: &str,
        coll: &str,
        key: &Document,
    ) -> Result<Document> {
        let Some(meta) = self.split_source(db, coll)? else {
            return Ok(doc! { "ok":0.0, "errmsg":"ns not found" });
        };
        for index in &meta.indexes {
            if self.compatible_index(index, key)? {
                return Ok(doc! { "ok":1.0 });
            }
        }
        Err(reshard::index_error(&meta, coll, key)?)
    }

    pub(crate) fn split_vector(
        &mut self,
        db: &str,
        coll: &str,
        range: &Range<'_>,
        method: Method,
    ) -> Result<Document> {
        let _binary = crate::collation::Collation::default().enter();
        let automatic = matches!(method, Method::Automatic { .. });
        let Some(meta) = self.split_source(db, coll)? else {
            let message = if automatic {
                format!("namespace {db}.{coll} does not exists")
            } else {
                "ns not found".to_owned()
            };
            return Err(Error::new(26, "NamespaceNotFound", message));
        };
        let result = self.split_points(&meta, coll, range, method, true)?;
        let mut reply = doc! {"splitKeys":result.keys};
        if automatic {
            reply.insert("continuation", result.continuation);
        }
        reply.insert("ok", 1.0);
        Ok(reply)
    }

    fn average_size(&mut self, meta: &Collection, target: u64) -> Result<Option<u64>> {
        let (mut bytes, mut count) = (0_u64, 0_u64);
        super::super::data_size::record_sizes(&mut self.inner, self.table, meta, |n| {
            crate::session_cache::check_interrupt()?;
            bytes = bytes.checked_add(n as u64).ok_or_else(invalid)?;
            count += 1;
            Ok(true)
        })?;
        Ok((bytes >= target && count > 0).then(|| bytes / count))
    }

    pub(super) fn split_points(
        &mut self,
        meta: &Collection,
        coll: &str,
        range: &Range<'_>,
        method: Method,
        read_only: bool,
    ) -> Result<Points> {
        // Automatic splits short-circuit before consulting the index catalog.
        let mut points = Points::default();
        let mut step = 0;
        if let Method::Automatic { bytes, .. } = method {
            let Some(average) = self.average_size(meta, bytes)? else {
                return Ok(points);
            };
            step = bytes / average;
        }

        let primary = !meta.idless(coll)
            && meta.collation().is_none()
            && sharded::prefix(&doc! {"_id":1}, range.key, true)?;
        let mut secondary = None;
        let pattern = if primary {
            range.key
        } else {
            for index in &meta.indexes {
                if self.shard_key_index(index, range.key, read_only)? {
                    secondary = Some(index);
                    break;
                }
            }
            let Some(index) = secondary else {
                return Err(Error::new(
                    27,
                    "IndexNotFound",
                    format!(
                        "couldn't find index over splitting key {}",
                        format_key(range.key)?
                    ),
                ));
            };
            index.spec.get_document("key").map_err(|_| invalid())?
        };
        let bounds = scan_bounds(pattern, range.min, range.max)?;
        let limit = match method {
            Method::Median { limit } => {
                let (start, end) = scan_range(&meta.id, None)?;
                if self
                    .inner
                    .scan(self.table, &start, Some(&end), 1)?
                    .is_empty()
                {
                    return Err(empty_collection());
                }
                limit
            }
            Method::Sized {
                bytes,
                objects,
                limit,
            } => {
                if bytes == 0 {
                    return Err(empty_collection());
                }
                let Some(average) = self.average_size(meta, bytes)? else {
                    return Ok(points);
                };
                step = (bytes / (2 * average)).min(objects) + 1;
                limit
            }
            Method::Automatic { limit, .. } => limit + 1,
        };
        let mut tree = match secondary {
            Some(index) => Tree::secondary(
                &mut self.inner,
                self.table,
                index.id,
                &index.spec,
                read_only,
            )?,
            None => Tree::primary(&mut self.inner, self.table, meta, read_only)?,
        };
        let deduplicate = secondary.is_some()
            && tree
                .multikey_paths()?
                .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
        if matches!(method, Method::Median { .. }) && limit != 0 {
            step = tree.count_bounds(&bounds, 0, None, deduplicate)? / 2 + 1;
        }
        let sample = Sample {
            fields: range.key.len(),
            deduplicate,
            adjusting: false,
        };
        let tail = points.scan(&mut tree, &bounds, step, limit, sample)?;
        if let Method::Automatic { limit, .. } = method {
            if tail * 5 < step * 4 && !points.keys.is_empty() && !points.continuation {
                // Spread a short final interval over at most three previous
                // chunks. A very small remainder can instead be merged.
                let n = points.keys.len().min(3);
                let reduction = (step - tail) / (n as u64 + 1);
                if tail < reduction {
                    points.keys.pop();
                } else {
                    let count = points.keys.len();
                    points.truncate(count - n)?;
                    let lower = points.keys.last().unwrap_or(range.min);
                    let adjusted = scan_bounds(pattern, lower, range.max)?;
                    points.scan(
                        &mut tree,
                        &adjusted,
                        step - reduction,
                        count,
                        Sample {
                            adjusting: true,
                            ..sample
                        },
                    )?;
                }
            }
            points.keys.truncate(limit);
        } else if points.keys.is_empty() && tail == 0 {
            return Err(Error::new(
                96,
                "OperationFailed",
                "can't open a cursor to scan the range (desired range is possibly empty)",
            ));
        }
        Ok(points)
    }
}

fn empty_collection() -> Error {
    Error::new(
        72,
        "InvalidOptions",
        "cannot use split with find or bounds option on an empty collection",
    )
}

fn scan_bounds(pattern: &Document, min: &Document, max: &Document) -> Result<Bounds> {
    Ok(Bounds::range(
        Endpoint::new(crate::data_size::bound(pattern, min)?, true),
        Endpoint::new(
            crate::data_size::extend(pattern, max, max.is_empty())?,
            false,
        ),
    ))
}

#[derive(Clone, Copy)]
struct Sample {
    fields: usize,
    deduplicate: bool,
    adjusting: bool,
}

#[derive(Default)]
pub(super) struct Points {
    pub keys: Vec<Document>,
    bytes: usize,
    continuation: bool,
}

fn cost(key: &Document) -> Result<usize> {
    // Reserve space for the decimal array offset of each document.
    Ok(crate::codec::encode_reply(key)?.len() + 7)
}

impl Points {
    fn truncate(&mut self, count: usize) -> Result<()> {
        for key in self.keys.drain(count..) {
            self.bytes -= cost(&key)?;
        }
        Ok(())
    }

    fn scan(
        &mut self,
        tree: &mut Tree<'_, '_>,
        bounds: &Bounds,
        step: u64,
        limit: usize,
        sample: Sample,
    ) -> Result<u64> {
        let mut first = None;
        let mut last = 0;
        let scanned = tree.sample_keys(bounds, sample.deduplicate, |ordinal, key| {
            if limit == 0 {
                return Ok(None);
            }
            let point: Document = key.into_iter().take(sample.fields).collect();
            if ordinal == 0 {
                first = Some(point);
                return Ok(Some(step.saturating_sub(1).max(1)));
            }
            let previous = self.keys.last().or(first.as_ref()).ok_or_else(invalid)?;
            let order = compare_documents(previous, &point)?;
            if order.is_eq() || (sample.adjusting && order.is_gt()) {
                return Ok(Some(ordinal + 1));
            }
            let size = cost(&point)?;
            if self.bytes + size > crate::MAX_BSON_BYTES {
                if self.keys.is_empty() {
                    return Ok(Some(ordinal + 1));
                }
                self.continuation = true;
                return Ok(None);
            }
            self.bytes += size;
            self.keys.push(point);
            last = ordinal + 1;
            Ok((self.keys.len() < limit).then_some(ordinal + step.max(1)))
        })?;
        Ok(scanned - last)
    }
}
