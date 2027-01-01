//! Catalog and protocol records use the plain metadata family. Row writes and
//! reads are typed so no caller can address a row as plain metadata.
use crate::{
    row::{Version, Write},
    Error, MakoTimestamp,
};
use mako_rocksdb_store::versioned::Put;
use mako_rocksdb_store::{
    BlobError, BlobOp, Blobs, BlockLayout, BoundedEntryVisitor, Durability, RocksBlobs,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, RwLock},
};

pub const META: &str = "__mako_internal_v2";
pub(crate) struct Store {
    pub native: Arc<RocksBlobs>,
    names: RwLock<Arc<BTreeMap<u64, String>>>,
    history: Arc<RwLock<crate::history::Mark>>,
    // Serialize just one native low edit with table creation or another sweep.
    low_edit: std::sync::Mutex<()>,
    // A scheduling hint, never consulted by readers or vote admission.
    // Keep a table pending until the low covers its greatest write HLC.
    pending: std::sync::Mutex<BTreeMap<u64, [u8; 16]>>,
}
pub(crate) struct Snapshot {
    native: mako_rocksdb_store::Snapshot,
    pub cutoff: MakoTimestamp,
    published: Arc<RwLock<crate::history::Mark>>,
    names: Arc<BTreeMap<u64, String>>,
}
fn family(names: &BTreeMap<u64, String>, id: u64) -> Result<&str, BlobError> {
    names
        .get(&id)
        .map(String::as_str)
        .ok_or_else(|| BlobError::corruption(format!("missing column family for table {id}")))
}
impl Store {
    pub fn open_existing_strict(
        path: &Path,
        durability: Durability,
        block_layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::from_native(Arc::new(RocksBlobs::open_rows_with_filter::<
            crate::row::Collapsed,
        >(
            path, META, durability, block_layout, false
        )?))
    }

    pub fn from_native(native: Arc<RocksBlobs>) -> Result<Self, BlobError> {
        if !native.has_family(META) {
            return Err(BlobError::corruption("missing Mako metadata family".into()));
        }
        let snapshot = native.snapshot()?;
        let mut names = BTreeMap::new();
        snapshot.scan_cf(
            META,
            &[0, 3],
            Some(&[0, 4]),
            false,
            usize::MAX,
            &mut |key, value| {
                if key.len() != 10 {
                    return Err(BlobError::corruption("invalid table catalog key".into()));
                }
                let id = u64::from_be_bytes(key[2..].try_into().unwrap());
                let name = String::from_utf8(value.to_vec())
                    .map_err(|_| BlobError::corruption("invalid family name".into()))?;
                if name == META || !native.has_family(&name) {
                    return Err(BlobError::corruption(
                        "missing or reserved user family".into(),
                    ));
                }
                names.insert(id, name);
                Ok(true)
            },
        )?;
        let history = match native.get_cf(META, crate::history::CUTOFF)? {
            None => (MakoTimestamp::ZERO, 0),
            Some(bytes) => crate::history::decode_mark(&bytes)?,
        };
        // No history command can precede completion of the initial copy.
        // Reject this before a writer can install the mark in the MANIFEST.
        if history.1 != 0
            && native
                .get_cf(META, crate::distributed::IMPORTING)?
                .is_some()
        {
            return Err(BlobError::corruption(
                "history mark during incomplete initial import".into(),
            ));
        }
        let cutoff = history.0;
        let clock =
            crate::distributed::decode_clock(native.get_cf(META, crate::distributed::CLOCK)?)
                .map_err(|e| BlobError::corruption(e.to_string()))?;
        if clock < cutoff {
            return Err(BlobError::corruption(
                "history cutoff exceeds durable clock".into(),
            ));
        }
        // No per-table clock on disk. At open use the database maximum
        // until this generation has covered every preexisting write.
        let mut pending = BTreeMap::new();
        if clock > cutoff {
            pending.extend(names.keys().map(|&id| (id, clock.to_be_bytes())));
        }
        let store = Self {
            native,
            history: Arc::new(RwLock::new(history)),
            low_edit: std::sync::Mutex::new(()),
            pending: std::sync::Mutex::new(pending),
            names: RwLock::new(Arc::new(names)),
        };
        // This also runs on read-only ownership preflight and checkpoints.
        store.reconcile(cutoff, false)?;
        Ok(store)
    }
    pub fn cutoff(&self) -> MakoTimestamp {
        self.history_mark().0
    }
    pub fn history_mark(&self) -> crate::history::Mark {
        *self.history.read().unwrap()
    }

    fn reconcile(&self, cutoff: MakoTimestamp, write: bool) -> Result<(), BlobError> {
        for name in self.native.row_families(META) {
            self.reconcile_family(&name, cutoff, write)?;
        }
        Ok(())
    }

    fn reconcile_family(
        &self,
        name: &str,
        cutoff: MakoTimestamp,
        write: bool,
    ) -> Result<(), BlobError> {
        let _edit = crate::mutex(&self.low_edit);
        let actual = self.native.history_low(name)?;
        // A concurrent advance may have published a later, durable mark
        // and a new family may already have inherited it.
        if actual > crate::history::native_low(self.cutoff()) {
            return Err(BlobError::corruption(format!(
                "history low ahead of replicated cutoff in {name}"
            )));
        }
        let target = crate::history::native_low(cutoff);
        if let Some(low) = target.filter(|_| write && actual < target) {
            self.native.advance_history(name, low)?;
        }
        Ok(())
    }

    /// The application batch and its clock precede every MANIFEST low. On a
    /// crash any subset of families may need the same edit again.
    pub fn publish_history(&self, mark: crate::history::Mark) -> Result<(), BlobError> {
        let (cutoff, _) = mark;
        if !cutoff.is_zero() {
            self.native.publish_history(cutoff.to_be_bytes())?;
        }
        // Publish before the first native edit. An older reader racing
        // FailIfReadCollapsedHistory must already see the typed floor.
        // New snapshots wait for this whole operation at the apply gate.
        *self.history.write().unwrap() = mark;
        Ok(())
    }

    // A journal-backed mark is immediately authoritative for reads and
    // votes. MANIFEST edits must also survive opening the older row image
    // before replay, so limit physical collection to its durable cutoff.
    fn covered_cutoff(&self, cutoff: MakoTimestamp) -> Result<MakoTimestamp, BlobError> {
        MakoTimestamp::from_be_bytes(self.native.covered_history(cutoff.to_be_bytes())?)
            .ok_or_else(|| BlobError::corruption("invalid covered history cutoff".into()))
    }

    pub fn refresh_history(&self) -> Result<(), BlobError> {
        let cutoff = self.covered_cutoff(self.cutoff())?;
        if !cutoff.is_zero() {
            self.reconcile(cutoff, true)?;
        }
        Ok(())
    }

    /// Background work after ordered publication. Capture IDs before
    /// acquiring the immutable catalog and hold neither lock during I/O.
    /// Concurrent writes are above this cutoff and stay pending.
    pub fn refresh_changed(&self, cutoff: MakoTimestamp) -> Result<(), BlobError> {
        let cutoff = self.covered_cutoff(cutoff)?;
        let ids: Vec<_> = crate::mutex(&self.pending).keys().copied().collect();
        if !cutoff.is_zero() && !ids.is_empty() {
            let names = Arc::clone(&self.names.read().unwrap());
            for id in ids {
                self.reconcile_family(family(&names, id)?, cutoff, true)?;
            }
            let covered = cutoff.to_be_bytes();
            crate::mutex(&self.pending).retain(|_, last| *last > covered);
        }
        Ok(())
    }

    pub fn activate_history(&self, mark: crate::history::Mark) -> Result<(), BlobError> {
        self.publish_history(mark)?;
        self.refresh_history()
    }

    pub fn snapshot(&self) -> Result<Snapshot, BlobError> {
        // Capture the immutable catalog and the native sequence together.
        // The writer publishes a new map only after the catalog batch commits.
        let names = self.names.read().unwrap();
        Ok(Snapshot {
            native: self.native.snapshot()?,
            cutoff: self.cutoff(),
            published: Arc::clone(&self.history),
            names: Arc::clone(&names),
        })
    }
    pub fn has_snapshot_leases(&self) -> bool {
        Arc::strong_count(&self.native) > 1
    }
    pub fn checkpoint(&self, path: &Path) -> Result<(), BlobError> {
        self.native.checkpoint(path)
    }

    pub fn inspect<T>(
        &self,
        table: u64,
        key: &[u8],
        at: MakoTimestamp,
        inspect: impl FnOnce(Version<&[u8]>) -> T,
    ) -> crate::Result<T> {
        let cut = self.cutoff();
        crate::history::check_read(cut, at)?;
        if !cut.is_zero() && at == cut {
            let anchor = self.snapshot()?.read(table, key, at)?;
            return Ok(inspect(anchor.borrow()));
        }
        let names = self.names.read().unwrap();
        let name = names.get(&table).ok_or(Error::UnknownTable(table))?;
        self.native.read_at(name, key, at.to_be_bytes(), |bytes| {
            let row = bytes
                .map(|b| Version::decode(b, at))
                .transpose()?
                .unwrap_or_default();
            Ok(inspect(row.visible(cut)))
        })?
    }

    pub fn read(
        &self,
        table: u64,
        key: &[u8],
        at: MakoTimestamp,
    ) -> crate::Result<Version<Vec<u8>>> {
        self.inspect(table, key, at, |row| row.owned())
    }

    pub fn write_rows(&self, rows: &[Write<'_>], ops: &[BlobOp<'_>]) -> Result<(), BlobError> {
        let mut published = self.names.write().unwrap();
        let mut names = Arc::clone(&published);
        // Column-family creation is idempotent and precedes catalog publication.
        // A crash can leave an empty family; replay of the catalog command adopts
        // it. No row can be served before its catalog record commits.
        for op in ops {
            if let BlobOp::Put { key, val } = op {
                if key.starts_with(&[0, 3]) && key.len() == 10 {
                    let id = u64::from_be_bytes(key[2..].try_into().unwrap());
                    let name = std::str::from_utf8(val)
                        .map_err(|_| BlobError::corruption("invalid family name".into()))?;
                    if name == META || name.contains('\0') {
                        return Err(BlobError::corruption(
                            "reserved or invalid family name".into(),
                        ));
                    }
                    if names.get(&id).is_some_and(|prior| prior != name)
                        || names
                            .iter()
                            .any(|(other, prior)| *other != id && prior == name)
                    {
                        return Err(BlobError::corruption(
                            "column-family identity changed".into(),
                        ));
                    }
                    self.native.ensure_family(name)?;
                    self.reconcile_family(name, self.covered_cutoff(self.cutoff())?, true)?;
                    Arc::make_mut(&mut names).insert(id, name.to_owned());
                }
            }
        }
        let puts = rows
            .iter()
            .map(|row| {
                Ok(Put {
                    family: family(&names, row.table)?,
                    key: row.key,
                    timestamp: row.timestamp,
                    value: &row.bytes,
                })
            })
            .collect::<Result<Vec<_>, BlobError>>()?;
        self.native.write_versioned(&puts, META, ops)?;
        if !rows.is_empty() {
            let mut pending = crate::mutex(&self.pending);
            for row in rows {
                let last = pending.entry(row.table).or_default();
                *last = (*last).max(row.timestamp);
            }
        }
        *published = names;
        Ok(())
    }
}
impl Blobs for Store {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        self.native.get_cf(META, key)
    }
    fn write_batch(&self, ops: &[BlobOp<'_>]) -> Result<(), BlobError> {
        self.write_rows(&[], ops)
    }
    fn for_each_key(&self, f: &mut dyn FnMut(&[u8])) -> Result<(), BlobError> {
        self.for_each_entry_from(b"", usize::MAX, &mut |k, _| {
            f(k);
            Ok(true)
        })
    }
    fn for_each_entry_from(
        &self,
        start: &[u8],
        limit: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        self.snapshot()?.scan(start, None, false, limit, visitor)
    }
    fn disk_usage_bytes(&self) -> Result<Option<u64>, BlobError> {
        self.native.disk_usage_bytes()
    }
}
impl Snapshot {
    pub fn published_cutoff(&self) -> MakoTimestamp {
        self.published.read().unwrap().0
    }

    /// A native sequence lease protects values, not their physical suffixes.
    /// A rewrite after capture can zero a suffix under this same generation's
    /// newer cutoff. Validate against that bound only for collapsed entries.
    #[inline]
    pub fn decode_entry<'a>(
        &self,
        bytes: &'a [u8],
        at: MakoTimestamp,
        suffix: &[u8],
    ) -> crate::Result<Version<&'a [u8]>> {
        let allowed = if suffix == [0; 16] {
            self.published_cutoff()
        } else {
            self.cutoff
        };
        Version::from_entry_at(bytes, at, suffix, allowed)
    }

    pub fn name(&self, table: u64) -> crate::Result<&str> {
        self.names
            .get(&table)
            .map(String::as_str)
            .ok_or(Error::UnknownTable(table))
    }
    pub fn native_family(
        &self,
        id: u64,
    ) -> Result<(&mako_rocksdb_store::Snapshot, &str), BlobError> {
        Ok((&self.native, family(&self.names, id)?))
    }
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        self.native.get_cf(META, key)
    }

    pub fn read(
        &self,
        table: u64,
        key: &[u8],
        at: MakoTimestamp,
    ) -> crate::Result<Version<Vec<u8>>> {
        crate::history::check_read(self.cutoff, at)?;
        let boundary = at == self.cutoff && !at.is_zero();
        let time = if boundary {
            crate::history::native_low(at).ok_or(Error::InvalidCommand("invalid cutoff"))?
        } else {
            at.to_be_bytes()
        };
        // At equality the low is the only physical suffix that could hide
        // the anchor. Usually even this read can use a pinned point lookup.
        let result = self
            .native
            .read_at(self.name(table)?, key, time, |bytes| {
                if boundary && bytes.is_some_and(|value| value.starts_with(&time)) {
                    return Ok::<_, Error>(None);
                }
                let row = bytes
                    .map(|b| Version::decode(b, at))
                    .transpose()?
                    .unwrap_or_default();
                Ok(Some(row.visible(self.cutoff).owned()))
            })??;
        result.map_or_else(|| self.anchor(table, key), Ok)
    }

    /// At the exact cutoff, the physical *successor* may itself be a
    /// perfectly valid write (e.g. another origin at the same tick). Use
    /// timestamp-range iteration for this key, ignoring the newer suffixes.
    #[cold]
    fn anchor(&self, table: u64, key: &[u8]) -> crate::Result<Version<Vec<u8>>> {
        let mut upper = key.to_vec();
        upper.push(0);
        let mut anchor = Version::default();
        self.native.scan_versions::<Error>(
            self.name(table)?,
            key,
            Some(&upper),
            |found, bytes, suffix| {
                if found != key {
                    return Err(Error::Corruption(
                        "history seek escaped requested key".into(),
                    ));
                }
                if suffix > self.cutoff.to_be_bytes().as_slice() {
                    return Ok(true);
                }
                anchor = Version::from_entry_at(bytes, self.cutoff, suffix, self.cutoff)?
                    .visible(self.cutoff)
                    .owned();
                Ok(false)
            },
        )?;
        Ok(anchor)
    }

    pub fn visit(
        &self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        at: MakoTimestamp,
        mut visitor: impl FnMut(&[u8], Version<&[u8]>) -> crate::Result<bool>,
    ) -> crate::Result<()> {
        crate::history::check_read(self.cutoff, at)?;
        let boundary = at == self.cutoff && !at.is_zero();
        let time = if boundary {
            crate::history::native_low(at).ok_or(Error::InvalidCommand("invalid cutoff"))?
        } else {
            at.to_be_bytes()
        };
        self.native.scan_at::<Error>(
            self.name(table)?,
            (start, end),
            reverse,
            time,
            |key, bytes, suffix| {
                if boundary && suffix == time {
                    let anchor = self.anchor(table, key)?;
                    return if anchor.generation == 0 {
                        Ok(true)
                    } else {
                        visitor(key, anchor.borrow())
                    };
                }
                let version = self.decode_entry(bytes, at, suffix)?;
                if version.retired(self.cutoff) {
                    Ok(true)
                } else {
                    visitor(key, version)
                }
            },
        )
    }

    pub fn scan(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        limit: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        self.native
            .scan_cf(META, start, end, reverse, limit, visitor)
    }
}
