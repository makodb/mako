//! The config shard owns every range in this two-shard profile. A
//! collection-wide size difference triggers balancing. The migration
//! limit and ability to split are evaluated per interval.
use super::*;
use crate::{
    compare::compare_documents,
    index_bounds::{Bounds, Endpoint, Interval},
    router::chunk::ChunkMap,
};
use std::cell::Cell;

enum Candidates {
    Whole(usize),
    Ranges(Vec<(usize, i64)>),
}

fn threshold(size: i64) -> Result<i64> {
    size.checked_mul(3).filter(|n| *n > 0).ok_or_else(invalid)
}

impl DocumentTransaction<'_> {
    fn balancing_pair(&mut self) -> Result<bool> {
        let shards = self.registered_shards()?;
        Ok(shards.len() == 2
            && shards.iter().any(|s| s.get_str("_id") == Ok("config"))
            && shards
                .iter()
                .all(|s| s.get_i32("state") == Ok(1) && s.get_bool("draining") != Ok(true)))
    }

    pub(super) fn can_balance_to_peer(&mut self) -> Result<bool> {
        Ok(self.balancing_pair()?
            && !self
                .get("config", "settings", &Bson::String("balancer".into()))?
                .is_some_and(|row| row.get_bool("attemptToBalanceJumboChunks") == Ok(true)))
    }

    fn local_collection(&mut self, row: &Document) -> Result<Option<Collection>> {
        let ns = row.get_str("_id").map_err(|_| invalid())?;
        let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
        Ok(self
            .lookup_collection(db, name)?
            .filter(|meta| row.get("uuid") == Some(&Bson::from(meta.uuid))))
    }

    // Use only when the other shard has no ranges in this namespace.
    // A status read and a one-key collection do not need the exact total.
    fn collection_size(&mut self, meta: &Collection, stop: Option<i64>) -> Result<(i64, i64)> {
        let mut bytes = 0_i64;
        let mut count = 0_i64;
        super::super::data_size::record_sizes(&mut self.inner, self.table, meta, |n| {
            crate::session_cache::check_interrupt()?;
            bytes = bytes.checked_add(n).ok_or_else(invalid)?;
            count += 1;
            Ok(stop.is_none_or(|limit| bytes < limit))
        })?;
        Ok((bytes, count))
    }

    pub(super) fn local_imbalance(&mut self, row: &Document) -> Result<bool> {
        if !self.balancing_pair()? {
            return Ok(false);
        }
        let chunks = self.routing_chunks(row)?;
        if chunks.is_empty() || chunks.iter().any(|p| p.get_str("shard") != Ok("config")) {
            return Ok(false);
        }
        let Some(meta) = self.local_collection(row)? else {
            return Ok(false);
        };
        let limit = threshold(balancing::max_bytes(row))?;
        Ok(self.collection_size(&meta, Some(limit))?.0 >= limit)
    }

    /// The caller checks both shards, the zone policy and local ownership.
    /// Examine the endpoints before fetching any records for size accounting.
    pub(super) fn indivisible_imbalance(&mut self, map: &ChunkMap) -> Result<Option<usize>> {
        let Some(meta) = self.local_collection(&map.row)? else {
            return Ok(None);
        };
        let size = balancing::max_bytes(&map.row);
        let limit = threshold(size)?;
        match self.candidates(&meta, map, size)? {
            None => Ok(None),
            Some(Candidates::Whole(i)) => {
                // All documents have one key. Three range sizes also
                // exceed the migration count limit for this collection.
                let (bytes, _) = self.collection_size(&meta, Some(limit))?;
                Ok((bytes >= limit).then_some(i))
            }
            Some(Candidates::Ranges(ranges)) => {
                let (bytes, total) = self.collection_size(&meta, None)?;
                if bytes < limit {
                    return Ok(None);
                }
                // Compare n > 2 * range_size / avgObjSize without rounding.
                Ok(ranges
                    .into_iter()
                    .find_map(|(i, n)| exceeds_count(n, size, bytes, total).then_some(i)))
            }
        }
    }

    fn candidates(
        &mut self,
        meta: &Collection,
        map: &ChunkMap,
        size: i64,
    ) -> Result<Option<Candidates>> {
        let key = map.key()?;
        if sharded::id_key(key) && meta.collation().is_none() {
            let mut tree = Tree::primary(&mut self.inner, self.table, meta, true)?;
            return inspect(&mut tree, map, key, size);
        }
        for index in &meta.indexes {
            if self.compatible_index(index, key)? {
                let pattern = index.spec.get_document("key").map_err(|_| invalid())?;
                let mut tree =
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?;
                return inspect(&mut tree, map, pattern, size);
            }
        }
        Ok(None)
    }
}

fn exceeds_count(n: i64, size: i64, bytes: i64, total: i64) -> bool {
    i128::from(n) * i128::from(bytes) > 2 * i128::from(size) * i128::from(total)
}

fn endpoints(
    tree: &mut Tree<'_, '_>,
    key: &Document,
    bounds: &Bounds,
) -> Result<Option<(Document, Document)>> {
    let mut endpoint = |reverse| {
        let mut point = None;
        tree.visit_bounds_skipping(bounds, None, reverse, &mut 0, |_, row, _| {
            point = Some(chunks::shard_key(key, &row)?);
            Ok(false)
        })?;
        Ok::<_, Error>(point)
    };
    let Some(first) = endpoint(false)? else {
        return Ok(None);
    };
    let last = endpoint(true)?.ok_or_else(invalid)?;
    Ok(Some((first, last)))
}

fn inspect(
    tree: &mut Tree<'_, '_>,
    map: &ChunkMap,
    pattern: &Document,
    size: i64,
) -> Result<Option<Candidates>> {
    let key = map.key()?;
    let Some((first, last)) = endpoints(tree, key, &Bounds::all())? else {
        return Ok(None);
    };
    let start = map.locate(&first)?;
    let end = map.locate(&last)?;
    if start == end {
        return Ok((map.chunks[start].get_bool("jumbo") != Ok(true)
            && compare_documents(&first, &last)?.is_eq())
        .then_some(Candidates::Whole(start)));
    }
    let mut ranges = Vec::new();
    for i in start..=end {
        crate::session_cache::check_interrupt()?;
        if map.chunks[i].get_bool("jumbo") == Ok(true) {
            continue;
        }
        let mut interval = Interval::all();
        if i > 0 {
            interval.lower = Endpoint::new(
                crate::data_size::bound(pattern, map.point(i, "min")?)?,
                true,
            );
        }
        if i + 1 < map.chunks.len() {
            interval.upper = Endpoint::new(
                crate::data_size::bound(pattern, map.point(i, "max")?)?,
                false,
            );
        }
        let bounds = Bounds::range(interval.lower, interval.upper);
        let Some((lo, hi)) = endpoints(tree, key, &bounds)? else {
            continue;
        };
        if map.locate(&lo)? != i || !compare_documents(&lo, &hi)?.is_eq() {
            continue;
        }
        // The selected index is non-multikey, so one entry counts one
        // document. Once oversized, count the rest without fetching BSON.
        let bytes = Cell::new(0_i64);
        let mut count = 0;
        tree.visit_selected_records(
            &bounds,
            |_| bytes.get() <= size,
            |record| {
                crate::session_cache::check_interrupt()?;
                if let Some(row) = record {
                    bytes.set(
                        bytes
                            .get()
                            .checked_add(row.len() as i64)
                            .ok_or_else(invalid)?,
                    );
                }
                count += 1;
                Ok(true)
            },
        )?;
        if bytes.get() > size {
            ranges.push((i, count));
        }
    }
    Ok((!ranges.is_empty()).then_some(Candidates::Ranges(ranges)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumbo_limit_is_strict_and_uses_the_unrounded_average() {
        assert!(!exceeds_count(2, 1000, 3000, 3));
        assert!(exceeds_count(2, 1000, 3001, 3));
        assert!(!exceeds_count(2, 1000, 2999, 3));
        assert!(exceeds_count(
            i64::MAX - 1,
            i64::MAX / 3,
            i64::MAX,
            i64::MAX
        ));
        assert!(threshold(i64::MAX).is_err());
    }
}
