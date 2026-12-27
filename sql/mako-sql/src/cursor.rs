use crate::kv::sql_error;
use crate::record;
use crate::session::{BlobPin, ReadStamp, Session};
use mako_sql_storage::{decode_rowid, rowid_key, Record, Seek};
use std::sync::Arc;
use turso_core::storage::logical::{
    BTreeKey, Catalog as _, CursorTrait, IOResult, IOResultOr, ImmutableRecord, IndexInfo, SeekKey,
    SeekOp, SeekResult, Session as _, Tree,
};
use turso_core::{LimboError, Register, Result, Value};

pub(crate) struct RecordStream {
    pub session: Arc<Session>,
    pub tree: i64,
    pub table: bool,
    pub stream: mako_sql_storage::RecordStream,
    pub stamp: Option<ReadStamp>,
    pub snapshot: Option<Arc<dyn turso_core::storage::logical::SnapshotIdentity>>,
}

impl turso_core::storage::logical::RecordStream for RecordStream {
    fn resume(
        &mut self,
        snapshot: &dyn turso_core::storage::logical::SnapshotIdentity,
    ) -> IOResultOr<()> {
        use turso_core::storage::logical::SnapshotIdentity;
        let (current, stamp) = self.session.read_stamped(|view, database, stamp| {
            if self.snapshot.is_none() && self.stamp.as_ref().is_some_and(|old| old != stamp) {
                return Err(mako_sql_storage::Error::Invalid(
                    "initial record stream view changed",
                ));
            }
            let current = self.session.snapshot_in_view(view, database, stamp)?;
            if !current.same(snapshot)
                || self
                    .snapshot
                    .as_ref()
                    .is_some_and(|old| !old.same(&current))
            {
                return Err(mako_sql_storage::Error::Invalid(
                    "record stream source image changed",
                ));
            }
            Ok(current)
        })?;
        self.snapshot = Some(Arc::new(current));
        self.stamp = Some(stamp);
        Ok(IOResult::Done(()))
    }
    fn next_record(&mut self) -> IOResultOr<Option<turso_core::storage::logical::RawRecord>> {
        let (record, stamp) = self.session.read_stamped(|s, db, stamp| {
            if self
                .stamp
                .as_ref()
                .is_some_and(|previous| previous != stamp)
            {
                return Err(mako_sql_storage::Error::Invalid(
                    "record stream view changed",
                ));
            }
            self.stream.next(&db.tree(self.tree), s)
        })?;
        self.stamp = Some(stamp);
        let record = record
            .map(|record| -> Result<_> {
                let rowid = if self.table {
                    Some(decode_rowid(&record.key).map_err(sql_error)?)
                } else {
                    None
                };
                Ok(turso_core::storage::logical::RawRecord {
                    rowid,
                    record: ImmutableRecord::from_bin_record(if self.table {
                        record.value
                    } else {
                        record.key
                    }),
                })
            })
            .transpose()?;
        Ok(IOResult::Done(record))
    }
}

pub(crate) struct Cursor {
    session: Arc<Session>,
    tree: i64,
    info: Option<Arc<IndexInfo>>,
    anchor: Option<Vec<u8>>,
    record: Option<ImmutableRecord>,
    stamp: Option<ReadStamp>,
    path: Option<mako_sql_storage::SeekPath>,
    valid: bool,
    null: bool,
    blob_pin: Option<Arc<BlobPin>>,
}
impl Cursor {
    pub fn new(session: Arc<Session>, tree: i64, kind: Tree) -> Self {
        let info = match kind {
            Tree::Index { info } | Tree::WithoutRowid { info, .. } => Some(info),
            _ => None,
        };
        Self {
            session,
            tree,
            info,
            anchor: None,
            record: None,
            stamp: None,
            path: None,
            valid: false,
            null: false,
            blob_pin: None,
        }
    }
    fn position(&mut self, row: Option<Record>) {
        self.stamp = None;
        self.path = None;
        self.valid = row.is_some();
        match row {
            Some(row) => {
                let payload = if self.info.is_some() {
                    row.key.clone()
                } else {
                    row.value
                };
                self.anchor = Some(row.key);
                self.record = Some(ImmutableRecord::from_bin_record(payload));
            }
            None => {
                self.anchor = None;
                self.record = None;
            }
        }
    }
    fn find(&mut self, key: &[u8], op: SeekOp) -> Result<SeekResult> {
        let direction = match op {
            SeekOp::GE { .. } => Seek::Ge,
            SeekOp::GT => Seek::Gt,
            SeekOp::LE { .. } => Seek::Le,
            SeekOp::LT => Seek::Lt,
        };
        let exact = matches!(
            op,
            SeekOp::GE { eq_only: true } | SeekOp::LE { eq_only: true }
        );
        let info = self.info.as_deref();
        // A failed seek must not leave a partially populated path attached
        // to the previous position. Check authority before any reuse.
        let mut path = self.path.take();
        let (row, stamp) = self.session.read_stamped(|s, db, stamp| {
            let tree = db.tree(self.tree);
            let row = if stamp.can_reuse_record() {
                if path.is_none()
                    || self.stamp.as_ref() != Some(stamp)
                    || !s
                        .validate_record_cache()
                        .map_err(mako_sql_storage::Error::Backend)?
                {
                    path = Some(tree.seek_path(s)?);
                }
                path.as_mut()
                    .expect("initialized path")
                    .seek(s, key, direction, |a, b| record::compare(a, b, info))?
            } else {
                path = None;
                tree.seek(s, key, direction, |a, b| record::compare(a, b, info))?
            };
            if let Some(row) = row {
                if !exact || record::compare(&row.key, key, info)?.is_eq() {
                    return Ok(Some(row));
                }
            }
            Ok(None)
        })?;
        self.position(row);
        self.stamp = Some(stamp);
        self.path = path;
        Ok(if self.valid {
            SeekResult::Found
        } else {
            SeekResult::NotFound
        })
    }
    /// Reuse a positioned record in the same untouched active catalog only
    /// after the provider validates its original participant authorities.
    /// Metadata alone is insufficient when row objects live on another owner.
    fn refresh(&mut self) -> Result<()> {
        if self.valid {
            if let Some(key) = self.anchor.clone() {
                let info = self.info.as_deref();
                let (changed, stamp) = self.session.read_stamped(|s, db, stamp| {
                    let tree = db.tree(self.tree);
                    if self.record.is_some()
                        && self.stamp.as_ref() == Some(stamp)
                        && stamp.can_reuse_record()
                        && s.validate_record_cache()
                            .map_err(mako_sql_storage::Error::Backend)?
                    {
                        return Ok(None);
                    }
                    let row = tree.seek(s, &key, Seek::Ge, |a, b| record::compare(a, b, info))?;
                    let row = match row {
                        Some(row) if record::compare(&row.key, &key, info)?.is_eq() => Some(row),
                        _ => None,
                    };
                    Ok(Some(row))
                })?;
                if let Some(row) = changed {
                    self.position(row);
                    if !self.valid {
                        self.anchor = Some(key);
                    }
                }
                self.stamp = Some(stamp);
            }
        }
        Ok(())
    }
    fn blob_pin(&mut self) -> Result<Arc<BlobPin>> {
        if self.info.is_some() {
            return Err(LimboError::InternalError(
                "incremental blob I/O requires a rowid table".into(),
            ));
        }
        if let Some(pin) = &self.blob_pin {
            return Ok(pin.clone());
        }
        let key = self.anchor.as_ref().ok_or(LimboError::BlobHandleExpired)?;
        let rowid = decode_rowid(key).map_err(sql_error)?;
        let pin = self.session.pin_blob(self.tree, rowid)?;
        self.blob_pin = Some(pin.clone());
        Ok(pin)
    }
    fn blob_record(&mut self) -> Result<&ImmutableRecord> {
        let pin = self.blob_pin()?;
        let key = self.anchor.as_ref().ok_or(LimboError::BlobHandleExpired)?;
        let (row, stamp) = self.session.read_stamped(|s, db, _| {
            pin.check()?;
            blob_row(db.tree(self.tree), s, key)
        })?;
        self.position(Some(row));
        self.stamp = Some(stamp);
        Ok(self.record.as_ref().expect("BLOB row is present"))
    }
    fn advance(&mut self, reverse: bool) -> IOResultOr<()> {
        if let Some(key) = self.anchor.clone() {
            self.find(&key, if reverse { SeekOp::LT } else { SeekOp::GT })?;
        }
        Ok(IOResult::Done(()))
    }
}
impl CursorTrait for Cursor {
    fn blob_reset(&mut self) -> Result<()> {
        self.session.check_connection()?;
        self.blob_pin = None;
        Ok(())
    }
    fn blob_column_len(&mut self, column: usize) -> IOResultOr<usize> {
        let record = self.blob_record()?;
        let range = turso_core::storage::logical::blob_column_range(record.get_payload(), column)?;
        Ok(IOResult::Done(range.len()))
    }
    fn blob_read_column(
        &mut self,
        column: usize,
        off: usize,
        len: usize,
        out: &mut turso_core::ValueBlob,
    ) -> IOResultOr<()> {
        let record = self.blob_record()?;
        let range = turso_core::storage::logical::blob_column_range(record.get_payload(), column)?;
        let selected = blob_byte_range(range, off, len)?;
        out.clear();
        out.try_reserve(len)?;
        out.extend_from_slice(&record.get_payload()[selected]);
        Ok(IOResult::Done(()))
    }
    fn blob_write_column(&mut self, column: usize, off: usize, data: &[u8]) -> IOResultOr<()> {
        let pin = self.blob_pin()?;
        let key = self.anchor.as_ref().ok_or(LimboError::BlobHandleExpired)?;
        let row = self.session.write(|s, db| {
            pin.check()?;
            let tree = db.tree(self.tree);
            let mut row = blob_row(tree, s, key)?;
            let range = turso_core::storage::logical::blob_column_range(&row.value, column)
                .map_err(|e| mako_sql_storage::Error::Backend(crate::kv::Failure::Sql(e)))?;
            let selected = blob_byte_range(range, off, data.len())
                .map_err(|e| mako_sql_storage::Error::Backend(crate::kv::Failure::Sql(e)))?;
            // Preserve the serialized header, raw TEXT bytes, and every other
            // column. The ordinary tree put retains the same row identity.
            row.value[selected].copy_from_slice(data);
            tree.put(s, key, &row.value, |a, b| record::compare(a, b, None))?;
            Ok(row)
        })?;
        self.position(Some(row));
        Ok(IOResult::Done(()))
    }
    fn last(&mut self) -> IOResultOr<()> {
        self.null = false;
        let (row, stamp) = self
            .session
            .read_stamped(|s, db, _| db.tree(self.tree).last(s))?;
        self.position(row);
        self.stamp = Some(stamp);
        Ok(IOResult::Done(()))
    }
    fn rewind(&mut self) -> IOResultOr<()> {
        self.null = false;
        let (row, stamp) = self
            .session
            .read_stamped(|s, db, _| db.tree(self.tree).first(s))?;
        self.position(row);
        self.stamp = Some(stamp);
        Ok(IOResult::Done(()))
    }
    fn next(&mut self) -> IOResultOr<()> {
        self.advance(false)
    }
    fn prev(&mut self) -> IOResultOr<()> {
        self.advance(true)
    }
    fn rowid(&mut self) -> IOResultOr<Option<i64>> {
        if self.null || !self.valid {
            return Ok(IOResult::Done(None));
        }
        self.refresh()?;
        if !self.valid {
            return Ok(IOResult::Done(None));
        }
        let rowid = if let Some(info) = &self.info {
            if !info.has_rowid {
                None
            } else {
                Some(
                    self.record
                        .as_ref()
                        .expect("positioned record")
                        .get_values()?
                        .last()
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| {
                            LimboError::Corrupt("index rowid is not an integer".into())
                        })?,
                )
            }
        } else {
            Some(decode_rowid(self.anchor.as_ref().expect("positioned key")).map_err(sql_error)?)
        };
        Ok(IOResult::Done(rowid))
    }
    fn record(&mut self) -> IOResultOr<Option<&ImmutableRecord>> {
        if self.null {
            return Ok(IOResult::Done(None));
        }
        self.refresh()?;
        Ok(IOResult::Done(if self.valid {
            self.record.as_ref()
        } else {
            None
        }))
    }
    fn seek(&mut self, key: SeekKey<'_>, op: SeekOp) -> IOResultOr<SeekResult> {
        self.null = false;
        let key = match key {
            SeekKey::TableRowId(rowid) if self.info.is_none() => rowid_key(rowid).to_vec(),
            SeekKey::IndexKey(record) if self.info.is_some() => record.get_payload().to_vec(),
            _ => return Err(LimboError::Corrupt("SQL seek key/tree kind mismatch".into()).into()),
        };
        Ok(IOResult::Done(self.find(&key, op)?))
    }
    fn seek_unpacked(&mut self, registers: &[Register], op: SeekOp) -> IOResultOr<SeekResult> {
        self.null = false;
        if self.info.is_none() {
            return Err(LimboError::Corrupt("unpacked seek on rowid tree".into()).into());
        }
        let record = ImmutableRecord::from_registers(registers, registers.len())?;
        Ok(IOResult::Done(self.find(record.get_payload(), op)?))
    }
    fn insert(&mut self, key: &BTreeKey) -> IOResultOr<()> {
        let payload = key
            .get_record()
            .ok_or_else(|| LimboError::Corrupt("SQL insert without record".into()))?
            .get_payload()
            .to_vec();
        let ordering_key = if self.info.is_some() {
            payload.clone()
        } else {
            rowid_key(
                key.maybe_rowid()
                    .ok_or_else(|| LimboError::Corrupt("table insert without rowid".into()))?,
            )
            .to_vec()
        };
        let value = if self.info.is_some() {
            Vec::new()
        } else {
            payload
        };
        let rowid = if self.info.is_none() {
            key.maybe_rowid()
        } else {
            None
        };
        self.session.write_row(self.tree, rowid, |s, db| {
            db.tree(self.tree).put(s, &ordering_key, &value, |a, b| {
                record::compare(a, b, self.info.as_deref())
            })
        })?;
        self.position(Some(Record {
            key: ordering_key,
            value,
        }));
        Ok(IOResult::Done(()))
    }
    fn delete(&mut self) -> IOResultOr<()> {
        let key = self
            .anchor
            .as_ref()
            .ok_or_else(|| LimboError::Corrupt("delete on unpositioned SQL cursor".into()))?;
        let rowid = if self.info.is_none() {
            Some(decode_rowid(key).map_err(sql_error)?)
        } else {
            None
        };
        self.session.write_row(self.tree, rowid, |s, db| {
            db.tree(self.tree)
                .delete(s, key, |a, b| record::compare(a, b, self.info.as_deref()))
        })?;
        self.valid = false;
        self.record = None;
        Ok(IOResult::Done(()))
    }
    fn exists(&mut self, key: &Value) -> IOResultOr<bool> {
        let rowid = key
            .as_int()
            .ok_or_else(|| LimboError::Corrupt("rowid lookup requires integer".into()))?;
        Ok(IOResult::Done(matches!(
            self.find(&rowid_key(rowid), SeekOp::GE { eq_only: true })?,
            SeekResult::Found
        )))
    }
    fn clear_btree(&mut self) -> IOResultOr<u64> {
        self.position(None);
        self.session.clear_tree(self.tree)
    }
    fn btree_destroy(&mut self) -> IOResultOr<Option<usize>> {
        self.position(None);
        Ok(match self.session.destroy_tree(self.tree)? {
            IOResult::Done(()) => IOResult::Done(None),
            IOResult::IO(completion) => IOResult::IO(completion),
        })
    }
    fn count(&mut self) -> IOResultOr<usize> {
        let count = self.session.read(|s, db| db.tree(self.tree).count(s))?;
        Ok(IOResult::Done(
            usize::try_from(count).map_err(|_| LimboError::TooBig)?,
        ))
    }
    fn is_empty(&self) -> bool {
        !self.valid
    }
    fn root_page(&self) -> i64 {
        self.tree
    }
    fn has_record(&self) -> bool {
        self.valid
    }
    fn set_has_record(&mut self, valid: bool) {
        self.valid = valid;
    }
    fn index_info(&self) -> Option<&Arc<IndexInfo>> {
        self.info.as_ref()
    }
    fn seek_end(&mut self) -> IOResultOr<()> {
        self.last()
    }
    fn seek_to_last(&mut self) -> IOResultOr<()> {
        self.last()
    }
    fn invalidate_record(&mut self) {
        self.record = None;
        self.path = None;
        self.stamp = None;
    }
    fn has_rowid(&self) -> bool {
        self.info.as_ref().is_none_or(|info| info.has_rowid)
    }
    fn get_skip_advance(&self) -> bool {
        false
    }
    fn set_null_flag(&mut self, flag: bool) {
        self.null = flag;
    }
    fn get_null_flag(&self) -> bool {
        self.null
    }
}

fn blob_row<S: mako_sql_storage::Read<Error = crate::kv::Failure>>(
    tree: mako_sql_storage::Tree,
    reader: &mut S,
    key: &[u8],
) -> mako_sql_storage::Result<Record, crate::kv::Failure> {
    tree.seek(reader, key, Seek::Ge, |a, b| record::compare(a, b, None))?
        .filter(|row| row.key == key)
        .ok_or(mako_sql_storage::Error::Backend(crate::kv::Failure::Sql(
            LimboError::BlobHandleExpired,
        )))
}

fn blob_byte_range(
    range: std::ops::Range<usize>,
    off: usize,
    len: usize,
) -> Result<std::ops::Range<usize>> {
    let end = off
        .checked_add(len)
        .filter(|end| *end <= range.len())
        .ok_or_else(|| LimboError::InternalError("blob access out of range".into()))?;
    Ok(range.start + off..range.start + end)
}
