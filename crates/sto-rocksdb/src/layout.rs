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
}
pub(crate) struct Snapshot {
    native: mako_rocksdb_store::Snapshot,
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
        Self::from_native(Arc::new(RocksBlobs::open_rows(
            path,
            META,
            durability,
            block_layout,
            false,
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
        Ok(Self {
            native,
            names: RwLock::new(Arc::new(names)),
        })
    }
    pub fn snapshot(&self) -> Result<Snapshot, BlobError> {
        // Capture the immutable catalog and the native sequence together.
        // The writer publishes a new map only after the catalog batch commits.
        let names = self.names.read().unwrap();
        Ok(Snapshot {
            native: self.native.snapshot()?,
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
        let names = self.names.read().unwrap();
        let name = names.get(&table).ok_or(Error::UnknownTable(table))?;
        self.native.read_at(name, key, at.to_be_bytes(), |bytes| {
            let row = bytes
                .map(|b| Version::decode(b, at))
                .transpose()?
                .unwrap_or_default();
            Ok(inspect(row))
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
        self.native
            .read_at(self.name(table)?, key, at.to_be_bytes(), |bytes| {
                let row = bytes
                    .map(|b| Version::decode(b, at))
                    .transpose()?
                    .unwrap_or_default();
                Ok(row.owned())
            })?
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
        self.native.scan_at::<Error>(
            self.name(table)?,
            (start, end),
            reverse,
            at.to_be_bytes(),
            |key, bytes, suffix| visitor(key, Version::from_entry(bytes, at, suffix)?),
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
