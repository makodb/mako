//! Delayed physical reclamation after all ranges of a collection have
//! moved. The local catalog is detached when ownership changes. Keep the
//! old trees and a durable deadline until it is safe to reclaim them.
//! Never trust namespace strings or a user-visible document for tree ids.
use super::*;

const PREFIX: &[u8] = b"\x10range-delete-v1\0";
const WAITING: u8 = 0;
const RECLAIMING: u8 = 1;

fn decode(key: &[u8]) -> Result<(i64, [u8; 16])> {
    let suffix = key
        .strip_prefix(PREFIX)
        .filter(|v| v.len() == 24)
        .ok_or_else(invalid)?;
    let due = i64::from_be_bytes(suffix[..8].try_into().map_err(|_| invalid())?);
    let uuid = suffix[8..].try_into().map_err(|_| invalid())?;
    Ok((due, uuid))
}

impl DocumentTransaction<'_> {
    pub(super) fn defer_retirement(&mut self, meta: &Collection, due: i64) -> Result<()> {
        if due < 0 || !matches!(self.placement, Placement::ConfigServer) {
            return Err(invalid());
        }
        let mut key = PREFIX.to_vec();
        key.extend(due.to_be_bytes());
        key.extend(meta.uuid.bytes());
        let mut marker = vec![WAITING];
        for tree in cleanup::trees(meta) {
            marker.extend(tree);
        }
        self.inner.insert(self.table, &key, &marker)?;
        Ok(())
    }

    pub(super) fn pending_retirements(&mut self, uuid: Option<[u8; 16]>) -> Result<i64> {
        let mut count = 0;
        self.visit_retirements(|id, _| {
            if uuid.is_none_or(|requested| requested == id) {
                count += 1;
            }
        })?;
        Ok(count)
    }

    /// The first id in cleanup::trees identifies the BSON records. The
    /// other ids are indexes, which never contribute to document sizes.
    pub(super) fn visit_retirements(
        &mut self,
        mut visit: impl FnMut([u8; 16], [u8; 12]),
    ) -> Result<()> {
        let mut start = PREFIX.to_vec();
        let upper = prefix_successor(PREFIX);
        loop {
            crate::session_cache::check_interrupt()?;
            let entries = self.inner.scan(self.table, &start, Some(&upper), 64)?;
            for (key, marker) in &entries {
                let (_, id) = decode(key)?;
                let (phase, ids) = marker.split_first().ok_or_else(invalid)?;
                if !matches!(*phase, WAITING | RECLAIMING) || ids.is_empty() || ids.len() % 12 != 0
                {
                    return Err(invalid());
                }
                visit(id, ids[..12].try_into().map_err(|_| invalid())?);
            }
            if entries.len() < 64 {
                return Ok(());
            }
            start = exclusive_after(&entries.last().ok_or_else(invalid)?.0);
        }
    }

    /// Ordered deadlines let ordinary cleanup continue while the earliest
    /// range is retained. Queue its trees and advance the phase atomically.
    /// Keep reporting it until the bounded cleanup worker finishes every tree.
    pub(in crate::storage) fn reclaim_range(&mut self, now: i64) -> Result<bool> {
        let upper = prefix_successor(PREFIX);
        let Some((key, mut marker)) = self.inner.scan(self.table, PREFIX, Some(&upper), 1)?.pop()
        else {
            return Ok(false);
        };
        if now < decode(&key)?.0 {
            return Ok(false);
        }
        let (phase, ids) = marker.split_first().ok_or_else(invalid)?;
        let trees = ids.chunks_exact(12);
        if ids.is_empty() || !trees.remainder().is_empty() {
            return Err(invalid());
        }
        match *phase {
            WAITING => {
                for id in trees {
                    self.queue_cleanup(id.try_into().map_err(|_| invalid())?)?;
                }
                marker[0] = RECLAIMING;
                self.inner.put(self.table, &key, &marker)?;
            }
            RECLAIMING => {
                for id in trees {
                    let marker = identifier_index::prefix(2, id.try_into().map_err(|_| invalid())?);
                    if self.inner.get(self.table, &marker)?.is_some() {
                        return Ok(false);
                    }
                }
                self.inner.delete(self.table, &key)?;
            }
            _ => return Err(invalid()),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_range_retains_its_data_and_deadline_across_reopens() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let address = "cfg/localhost:1111";
        let uuid;
        let mut trees = Vec::new();
        {
            let store = Store::open_config_server(dir.path(), "cfg")?;
            let mut worker = store.attach_worker()?;
            uuid = store.transaction(&mut worker, |tx| {
                tx.init_router(address)?;
                tx.activate_shard(address)?;
                tx.insert("shop", "items", &doc! {"_id":1,"rank":3})?;
                let index = crate::index_spec::normalize(&doc! {"name":"ranks","key":{"rank":1}})?;
                tx.build_placement_index("shop", "items", &index)?;
                let meta = tx.lookup_collection("shop", "items")?.unwrap();
                trees.extend(cleanup::trees(&meta).copied());
                tx.defer_retirement(&meta, 30_000)?;
                tx.detach_physical("shop", "items", &meta)?;
                Ok(meta.uuid.bytes())
            })?;
        }
        {
            let store = Store::open_config_server(dir.path(), "cfg")?;
            let mut worker = store.attach_worker()?;
            store.transaction(&mut worker, |tx| {
                assert_eq!(tx.pending_retirements(Some(uuid))?, 1);
                assert_eq!(tx.pending_retirements(Some(Uuid::new().bytes()))?, 0);
                assert!(!tx.reclaim_range(29_999)?);
                assert!(tx.lookup_collection("shop", "items")?.is_none());
                let (low, high) = scan_range(&trees[0], None)?;
                assert_eq!(tx.inner.scan(tx.table, &low, Some(&high), 2)?.len(), 1);
                tx.insert("shop", "items", &doc! {"_id":1, "rank":17})?;
                assert!(tx.reclaim_range(30_000)?);
                assert!(!tx.reclaim_range(30_001)?);
                for id in &trees {
                    assert!(tx
                        .inner
                        .get(tx.table, &identifier_index::prefix(2, id))?
                        .is_some());
                }
                Ok(())
            })?;
        }
        let store = Store::open_config_server(dir.path(), "cfg")?;
        let mut worker = store.attach_worker()?;
        for _ in 0..100 {
            if !store.reclaim_batch(&mut worker)? {
                break;
            }
        }
        store.read_transaction(&mut worker, |tx| {
            assert_eq!(tx.pending_retirements(None)?, 0);
            let (low, high) = scan_range(&trees[0], None)?;
            assert!(tx.inner.scan(tx.table, &low, Some(&high), 1)?.is_empty());
            for id in &trees {
                assert!(tx
                    .inner
                    .get(tx.table, &identifier_index::prefix(2, id))?
                    .is_none());
            }
            assert_eq!(
                tx.get("shop", "items", &1.into())?.unwrap().get_i32("rank"),
                Ok(17)
            );
            Ok(())
        })
    }
}
