//! Atomic placement edits. All operations run with the config shard's
//! catalog transaction and compare keys using simple binary collation.
use super::*;
use crate::{
    compare::compare_documents as compare,
    parameters::Limits,
    router::chunk::{key_value, ChunkMap},
};
use std::time::Instant;

fn indivisible() -> Error {
    Error::new(
        87,
        "CannotSplit",
        "Unable to find median in chunk because chunk is indivisible.",
    )
}

pub(super) fn shard_key(key: &Document, record: &Document) -> Result<Document> {
    key.iter()
        .map(|(field, kind)| {
            let name = field.as_str().ok_or_else(invalid)?;
            let value = sharded::component(record, name).ok_or_else(|| {
                Error::new(
                    61,
                    "ShardKeyNotFound",
                    "Shard key cannot contain array values or array descendants.",
                )
            })?;
            Ok((field.clone(), key_value(kind, value)?))
        })
        .collect()
}

impl DocumentTransaction<'_> {
    pub(crate) fn split_point(&mut self, map: &ChunkMap, i: usize) -> Result<Document> {
        let (db, coll) = map.ns()?.split_once('.').ok_or_else(invalid)?;
        let meta = self.metadata(db, coll, false)?.ok_or_else(invalid)?;
        let range = crate::split_vector::Range {
            key: map.key()?,
            min: map.point(i, "min")?,
            max: map.point(i, "max")?,
        };
        self.split_points(
            &meta,
            coll,
            &range,
            crate::split_vector::Method::Median { limit: 1 },
            false,
        )?
        .keys
        .pop()
        .ok_or_else(indivisible)
    }

    pub(crate) fn split_chunk(
        &mut self,
        map: &mut ChunkMap,
        i: usize,
        point: Document,
    ) -> Result<()> {
        self.split_at(map, i, &[point])
    }

    /// All cuts of one original range form a single split. Allocate a
    /// version for each resulting chunk and retain the leftmost identity.
    pub(super) fn split_at(
        &mut self,
        map: &mut ChunkMap,
        i: usize,
        points: &[Document],
    ) -> Result<()> {
        let mut chunk = map.chunks.get(i).ok_or_else(invalid)?.clone();
        let end = map.point(i, "max")?.clone();
        let mut lower = map.point(i, "min")?;
        for upper in points.iter().chain([&end]) {
            if !compare(lower, upper)?.is_lt() {
                return Err(indivisible());
            }
            lower = upper;
        }
        if points.is_empty() {
            return Ok(());
        }
        chunk.remove("historyIsAt40");
        chunk.insert("jumbo", false);
        for (j, upper) in points.iter().chain([&end]).enumerate() {
            chunk.insert("max", upper);
            chunk.insert("lastmod", map.bump()?);
            if j == 0 {
                self.update_routing_row("chunks", &chunk)?;
            } else {
                chunk.insert("_id", ObjectId::new());
                chunk.insert("min", &points[j - 1]);
                self.internal_write(|tx| {
                    tx.insert("config", "chunks", &chunk)?;
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn clear_jumbo(&mut self, map: &mut ChunkMap, i: usize) -> Result<()> {
        self.set_jumbo(map, i, false)
    }

    pub(super) fn set_jumbo(&mut self, map: &mut ChunkMap, i: usize, marked: bool) -> Result<()> {
        let mut chunk = map.chunks.get(i).ok_or_else(invalid)?.clone();
        if (chunk.get_bool("jumbo") == Ok(true)) != marked {
            if marked {
                chunk.insert("jumbo", true);
            } else {
                chunk.remove("jumbo");
            }
            chunk.insert("lastmod", map.bump()?);
            self.update_routing_row("chunks", &chunk)?;
        }
        Ok(())
    }

    pub(crate) fn merge_chunks(
        &mut self,
        map: &mut ChunkMap,
        first: usize,
        last: usize,
        automatic: bool,
    ) -> Result<()> {
        if first == last {
            return Ok(());
        }
        let version = map.bump()?;
        let range = map.chunks.get(first..=last).ok_or_else(invalid)?;
        let mut merged = range.first().ok_or_else(invalid)?.clone();
        for pair in range.windows(2) {
            let a = pair[0].get_document("max").map_err(|_| invalid())?;
            let b = pair[1].get_document("min").map_err(|_| invalid())?;
            if pair[0].get("shard") != pair[1].get("shard") || !compare(a, b)?.is_eq() {
                return Err(invalid());
            }
        }
        merged.insert("max", map.point(last, "max")?);
        merged.remove("historyIsAt40");
        merged.insert("lastmod", version);
        if automatic {
            merged.insert("_id", ObjectId::new());
            merged.remove("jumbo");
        } else {
            merged.insert("jumbo", false);
        }
        self.internal_write(|tx| {
            for chunk in range {
                tx.delete("config", "chunks", chunk.get("_id").ok_or_else(invalid)?)?;
            }
            tx.insert("config", "chunks", &merged)?;
            Ok(())
        })
    }

    pub(crate) fn merge_eligible(
        &mut self,
        map: &mut ChunkMap,
        limits: &Limits,
        limit: i32,
        millis: Option<i32>,
    ) -> Result<()> {
        let zones = self.zones(map.ns()?)?;
        let edges = ZoneEdges::new(map, &zones)?;
        for (first, last) in self.auto_merges(map, &edges, limits, limit, millis)? {
            self.merge_chunks(map, first, last, true)?;
        }
        Ok(())
    }

    pub(super) fn auto_merges(
        &mut self,
        map: &ChunkMap,
        edges: &ZoneEdges,
        limits: &Limits,
        limit: i32,
        millis: Option<i32>,
    ) -> Result<Vec<(usize, usize)>> {
        let start = Instant::now();
        let age = limits.lifetime().max(limits.window()).as_secs();
        let seconds = u64::from(self.clock.timestamp()?.time);
        let mut merges = Vec::new();
        let mut remaining = usize::try_from(limit).unwrap_or(0);
        let mut begin = None;
        for i in 0..=map.chunks.len() {
            crate::session_cache::check_interrupt()?;
            if remaining < 2 {
                break;
            }
            let eligible = if let Some(chunk) = map.chunks.get(i) {
                let since = chunk
                    .get_timestamp("onCurrentShardSince")
                    .map_err(|_| invalid())?;
                !edges.cuts.contains_key(&i)
                    && chunk.get_str("shard") == Ok("config")
                    && chunk.get_bool("jumbo") != Ok(true)
                    && u64::from(since.time).saturating_add(age) < seconds
            } else {
                false
            };
            if let Some(first) = begin {
                if !eligible || edges.barriers.contains(&i) || i - first == remaining {
                    if i - first >= 2 {
                        merges.push((first, i - 1));
                        remaining -= i - first;
                    }
                    begin = None;
                    if millis.is_some_and(|ms| ms <= 0 || start.elapsed().as_millis() >= ms as u128)
                    {
                        break;
                    }
                }
            }
            if eligible && begin.is_none() {
                begin = Some(i);
            }
        }
        Ok(merges)
    }
}

/// A range boundary either already separates two chunks or requires a
/// split. Adjacent zones can share an endpoint. Count that cut only once.
#[derive(Default)]
pub(super) struct ZoneEdges {
    pub cuts: BTreeMap<usize, Vec<Document>>,
    pub barriers: BTreeSet<usize>,
}
impl ZoneEdges {
    pub fn new(map: &ChunkMap, zones: &[Document]) -> Result<Self> {
        let mut result = Self::default();
        for zone in zones {
            for field in ["min", "max"] {
                let edge = zone.get_document(field).map_err(|_| invalid())?;
                let i = map.locate(edge)?;
                if compare(map.point(i, "min")?, edge)?.is_eq() {
                    result.barriers.insert(i);
                } else if compare(edge, map.point(i, "max")?)?.is_lt() {
                    let points = result.cuts.entry(i).or_default();
                    if let Some(last) = points.last() {
                        match compare(last, edge)? {
                            std::cmp::Ordering::Equal => continue,
                            std::cmp::Ordering::Greater => return Err(invalid()),
                            _ => (),
                        }
                    }
                    points.push(edge.clone());
                }
            }
        }
        Ok(result)
    }
}
