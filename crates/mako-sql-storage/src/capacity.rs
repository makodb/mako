//! Transactional allocation units for live logical tree payloads.
//!
//! Each tree owns at least one unit. Larger trees use enough page-size units
//! for their encoded nodes, external keys and record values. Retired generations
//! belong to recovery/GC, like old versions outside the current database image.
use crate::database::Root;
use crate::{atomic, AutoVacuum, Database, Error, Id, Read, Result, Write};

pub const MAX_PAGE_COUNT: u32 = u32::MAX - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageUsage {
    pub allocated: u32,
    pub free: u32,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Allocation {
    pub allocated: u32,
    pub used: u32,
}
impl Allocation {
    fn decode<E>(bytes: &[u8]) -> Result<Self, E> {
        let [a, b, c, d, e, f, g, h] = bytes else {
            return Err(Error::Corrupt("allocation ledger length"));
        };
        let value = Self {
            allocated: u32::from_be_bytes([*a, *b, *c, *d]),
            used: u32::from_be_bytes([*e, *f, *g, *h]),
        };
        if value.used > value.allocated || value.allocated > MAX_PAGE_COUNT {
            return Err(Error::Corrupt("allocation ledger counts"));
        }
        Ok(value)
    }
}

pub(crate) fn pages<E>(bytes: u64, page_size: u32) -> Result<u32, E> {
    let count = bytes.div_ceil(u64::from(page_size)).max(1);
    if count > u64::from(MAX_PAGE_COUNT) {
        return Err(Error::Full);
    }
    Ok(count as u32)
}

impl Database {
    fn allocation_key(&self) -> Vec<u8> {
        let mut key = self.prefix(0);
        key.push(3);
        key
    }
    pub(crate) fn allocation<S: Read>(&self, s: &mut S) -> Result<Allocation, S::Error> {
        let bytes = s
            .get(&self.allocation_key())
            .map_err(Error::Backend)?
            .ok_or(Error::Corrupt("missing allocation ledger"))?;
        Allocation::decode(&bytes)
    }
    pub(crate) fn store_allocation<S: Write>(
        &self,
        s: &mut S,
        value: Allocation,
    ) -> Result<(), S::Error> {
        let mut bytes = value.allocated.to_be_bytes().to_vec();
        bytes.extend(value.used.to_be_bytes());
        s.put(&self.allocation_key(), &bytes)
            .map_err(Error::Backend)
    }
    /// Live allocation in this certified view. Internal initialization is not
    /// SQL header materialization and exposes zero pages until that happens.
    pub fn page_usage<S: Read>(&self, s: &mut S) -> Result<PageUsage, S::Error> {
        let usage = self.allocation(s)?;
        if self.page_size(s)?.is_none() {
            return Ok(PageUsage {
                allocated: 0,
                free: 0,
            });
        }
        Ok(PageUsage {
            allocated: usage.allocated,
            free: usage.allocated - usage.used,
        })
    }
    /// Run immediately before publishing a SQL writer's commit. Reclaim only
    /// this transaction's free logical units; retained versions and their GC
    /// records remain owned by the storage provider. Repeated calls are safe.
    /// SQLite's prepare-time cache can differ from the persistent incremental
    /// flag; the caller supplies its effective mode without rewriting that flag.
    pub fn finish_auto_vacuum<S: Write>(
        &self,
        s: &mut S,
        effective: AutoVacuum,
    ) -> Result<u32, S::Error> {
        atomic(s, |s| {
            if self.auto_vacuum(s)? == AutoVacuum::None || effective != AutoVacuum::Full {
                return Ok(0);
            }
            self.reclaim_free_units(s, u32::MAX)
        })
    }
    /// Stage bounded reclamation in either enabled auto-vacuum mode. Zero
    /// means all free units. SQL owns result rows and statement rollback.
    pub fn incremental_vacuum<S: Write>(&self, s: &mut S, limit: u32) -> Result<u32, S::Error> {
        atomic(s, |s| {
            if self.auto_vacuum(s)? == AutoVacuum::None {
                return Ok(0);
            }
            self.reclaim_free_units(s, if limit == 0 { u32::MAX } else { limit })
        })
    }
    fn reclaim_free_units<S: Write>(&self, s: &mut S, limit: u32) -> Result<u32, S::Error> {
        let mut usage = self.allocation(s)?;
        let reclaimed = (usage.allocated - usage.used).min(limit);
        if reclaimed != 0 {
            usage.allocated -= reclaimed;
            self.store_allocation(s, usage)?;
        }
        Ok(reclaimed)
    }
    pub(crate) fn resize_allocation<S: Write>(
        &self,
        s: &mut S,
        before: u32,
        after: u32,
    ) -> Result<(), S::Error> {
        if before == after {
            return Ok(());
        }
        let mut allocation = self.allocation(s)?;
        let used = allocation
            .used
            .checked_sub(before)
            .ok_or(Error::Corrupt("allocation ledger underflow"))?
            .checked_add(after)
            .ok_or(Error::Full)?;
        let allocated = allocation.allocated.max(used);
        // Other connections may already have grown this image. That does not
        // authorize further growth through this connection's smaller limit.
        let limit = s
            .maximum_pages()
            .min(MAX_PAGE_COUNT)
            .max(allocation.allocated);
        if allocated > limit {
            return Err(Error::Full);
        }
        allocation.used = used;
        allocation.allocated = allocated;
        self.store_allocation(s, allocation)
    }
    /// Before SQL materializes its header, direct storage clients may have
    /// populated trees using the default geometry. Rebase those live charges
    /// atomically when the caller chooses the first persistent page size.
    pub(crate) fn materialize_allocation<S: Write>(
        &self,
        s: &mut S,
        page_size: u32,
    ) -> Result<(), S::Error> {
        self.rebase_allocation(s, page_size, s.maximum_pages().min(MAX_PAGE_COUNT))
    }

    pub(crate) fn rebase_allocation<S: Write>(
        &self,
        s: &mut S,
        page_size: u32,
        limit: u32,
    ) -> Result<(), S::Error> {
        let prefix = self.prefix(1);
        let mut after: Option<Vec<u8>> = None;
        let mut used = 0u32;
        loop {
            let rows = s
                .scan_prefix_after(&prefix, after.as_deref(), 16)
                .map_err(Error::Backend)?;
            if rows.len() > 16 {
                return Err(Error::Corrupt("allocation scan limit"));
            }
            for (key, _) in &rows {
                if key.len() != prefix.len() + 8
                    || !key.starts_with(&prefix)
                    || after.as_ref().is_some_and(|old| key <= old)
                {
                    return Err(Error::Corrupt("allocation tree scan"));
                }
                let id =
                    i64::from_be_bytes(key[prefix.len()..].try_into().expect("checked length"));
                let root = self.tree(id).load(s)?;
                used = used
                    .checked_add(pages(root.bytes, page_size)?)
                    .ok_or(Error::Full)?;
                after = Some(key.clone());
            }
            if rows.len() < 16 {
                break;
            }
        }
        if used > limit {
            return Err(Error::Full);
        }
        let current = self.allocation(s)?;
        if current.allocated != used || current.used != used {
            self.store_allocation(
                s,
                Allocation {
                    allocated: used,
                    used,
                },
            )?;
        }
        Ok(())
    }
}

impl Root {
    pub(crate) fn store_metadata<S: Write>(&self, s: &mut S) -> Result<(), S::Error> {
        let mut metadata = vec![self.format, u8::from(self.kind == crate::Kind::Index)];
        metadata.extend(self.generation);
        metadata.extend(self.bytes.to_be_bytes());
        s.put(&self.tree.metadata(), &metadata)
            .map_err(Error::Backend)
    }
    pub(crate) fn resize_bytes<S: Write>(
        &self,
        s: &mut S,
        old: usize,
        new: usize,
    ) -> Result<(), S::Error> {
        if old == new {
            return Ok(());
        }
        let mut current = self.tree.load(s)?;
        if current.generation != self.generation {
            return Err(Error::Corrupt("allocation generation changed"));
        }
        let bytes = current
            .bytes
            .checked_sub(old as u64)
            .ok_or(Error::Corrupt("tree byte count underflow"))?
            .checked_add(new as u64)
            .ok_or(Error::Full)?;
        current.bytes = bytes;
        current.store_metadata(s)
    }
    /// Rebalancing can temporarily duplicate node payloads. Charge the final
    /// tree image before releasing the operation's private undo mark.
    pub(crate) fn finish_allocation<S: Write>(&self, s: &mut S) -> Result<(), S::Error> {
        let current = self.tree.load(s)?;
        if current.generation != self.generation {
            return Err(Error::Corrupt("allocation generation changed"));
        }
        let database = self.tree.database;
        let size = database.page_size(s)?.unwrap_or(4096);
        database.resize_allocation(s, pages(self.bytes, size)?, pages(current.bytes, size)?)
    }
    pub(crate) fn put_object<S: Write>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
        value: &[u8],
    ) -> Result<(), S::Error> {
        self.put_bytes(s, &self.object(kind, id), value)
    }
    pub(crate) fn put_bytes<S: Write>(
        &self,
        s: &mut S,
        key: &[u8],
        value: &[u8],
    ) -> Result<(), S::Error> {
        let old = s.get(key).map_err(Error::Backend)?;
        if old.as_deref() == Some(value) {
            return Ok(());
        }
        self.resize_bytes(s, old.as_ref().map_or(0, Vec::len), value.len())?;
        s.put(key, value).map_err(Error::Backend)
    }
    pub(crate) fn delete_object<S: Write>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
    ) -> Result<(), S::Error> {
        self.delete_bytes(s, &self.object(kind, id))
    }
    pub(crate) fn delete_bytes<S: Write>(&self, s: &mut S, key: &[u8]) -> Result<(), S::Error> {
        let old = s.get(key).map_err(Error::Backend)?;
        if let Some(old) = old {
            self.resize_bytes(s, old.len(), 0)?;
            s.delete(key).map_err(Error::Backend)?;
        }
        Ok(())
    }
}
