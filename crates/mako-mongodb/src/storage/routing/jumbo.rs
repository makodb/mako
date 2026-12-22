//! An unzoned collection with all ranges local and a single shard key
//! value has no movable subrange when it exceeds the migration limit.
use super::*;
use crate::{compare::compare_documents, index_bounds::Bounds, router::chunk::ChunkMap};

impl DocumentTransaction<'_> {
    pub(super) fn can_balance_to_peer(&mut self) -> Result<bool> {
        let shards = self.registered_shards()?;
        if shards.len() != 2
            || !shards.iter().any(|s| s.get_str("_id") == Ok("config"))
            || shards
                .iter()
                .any(|s| s.get_i32("state") != Ok(1) || s.get_bool("draining") == Ok(true))
        {
            return Ok(false);
        }
        Ok(!self
            .get("config", "settings", &Bson::String("balancer".into()))?
            .is_some_and(|row| row.get_bool("attemptToBalanceJumboChunks") == Ok(true)))
    }

    /// The caller checks both shards, the zone policy and local ownership.
    /// A ready index ordered by the shard key proves indivisibility with
    /// two endpoint reads. Collections with mixed keys need no byte scan.
    pub(super) fn indivisible_imbalance(&mut self, map: &ChunkMap) -> Result<Option<usize>> {
        let (db, name) = map.ns()?.split_once('.').ok_or_else(invalid)?;
        let Some(meta) = self.lookup_collection(db, name)? else {
            return Ok(None);
        };
        if map.row.get("uuid") != Some(&Bson::from(meta.uuid)) {
            return Ok(None);
        }
        let key = map.key()?;
        let Some(point) = self.single_shard_key(&meta, key)? else {
            return Ok(None);
        };
        let i = map.locate(&point)?;
        if map.chunks[i].get_bool("jumbo") == Ok(true) {
            return Ok(None);
        }
        // With no data on the peer, three range sizes is the imbalance
        // threshold. At that size a single indivisible range also exceeds
        // twice the configured size divided by the average document size.
        let size = balancing::max_bytes(&map.row);
        let threshold = size.checked_mul(3).filter(|n| *n > 0).ok_or_else(invalid)?;
        let mut bytes = 0_i64;
        super::super::data_size::record_sizes(&mut self.inner, self.table, &meta, |n| {
            crate::session_cache::check_interrupt()?;
            bytes = bytes.checked_add(n).ok_or_else(invalid)?;
            Ok(bytes < threshold)
        })?;
        Ok((bytes >= threshold).then_some(i))
    }

    fn single_shard_key(&mut self, meta: &Collection, key: &Document) -> Result<Option<Document>> {
        if sharded::id_key(key) && meta.collation().is_none() {
            let mut tree = Tree::primary(&mut self.inner, self.table, meta, false)?;
            return same_endpoints(&mut tree, key);
        }
        for index in &meta.indexes {
            if self.compatible_index(index, key)? {
                let mut tree =
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?;
                return same_endpoints(&mut tree, key);
            }
        }
        Ok(None)
    }
}

fn same_endpoints(tree: &mut Tree<'_, '_>, key: &Document) -> Result<Option<Document>> {
    let mut endpoint = |reverse| {
        let mut point = None;
        tree.visit_bounds_skipping(&Bounds::all(), None, reverse, &mut 0, |_, row, _| {
            point = Some(chunks::shard_key(key, &row)?);
            Ok(false)
        })?;
        Ok::<_, Error>(point)
    };
    let Some(first) = endpoint(false)? else {
        return Ok(None);
    };
    let last = endpoint(true)?.ok_or_else(invalid)?;
    Ok(compare_documents(&first, &last)?.is_eq().then_some(first))
}
