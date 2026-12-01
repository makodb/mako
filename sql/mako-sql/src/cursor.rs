use crate::kv::sql_error;
use crate::record;
use crate::session::Session;
use mako_sql_storage::{decode_rowid, rowid_key, Record, Seek};
use std::sync::Arc;
use turso_core::storage::logical::{
    BTreeKey, CursorTrait, IOResult, IOResultOr, ImmutableRecord, IndexInfo, SeekKey, SeekOp,
    SeekResult, Session as _, Tree,
};
use turso_core::{LimboError, Register, Result, Value};

pub(crate) struct Cursor {
    session: Arc<Session>,
    tree: i64,
    info: Option<Arc<IndexInfo>>,
    anchor: Option<Vec<u8>>,
    record: Option<ImmutableRecord>,
    valid: bool,
    null: bool,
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
            valid: false,
            null: false,
        }
    }
    fn position(&mut self, row: Option<Record>) {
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
        let row = self.session.read(|s, db| {
            let row = db
                .tree(self.tree)
                .seek(s, key, direction, |a, b| record::compare(a, b, info))?;
            if let Some(row) = row {
                if !exact || record::compare(&row.key, key, info)?.is_eq() {
                    return Ok(Some(row));
                }
            }
            Ok(None)
        })?;
        self.position(row);
        Ok(if self.valid {
            SeekResult::Found
        } else {
            SeekResult::NotFound
        })
    }
    /// Fetch through the current retained authority, including when a cached
    /// record came from this connection's earlier committed writes. Peer writes
    /// and rollback can change a row without moving this cursor's logical key.
    fn refresh(&mut self) -> Result<()> {
        if self.valid {
            if let Some(key) = self.anchor.clone() {
                self.find(&key, SeekOp::GE { eq_only: true })?;
                if !self.valid {
                    self.anchor = Some(key);
                }
            }
        }
        Ok(())
    }
    fn advance(&mut self, reverse: bool) -> IOResultOr<()> {
        if let Some(key) = self.anchor.clone() {
            self.find(&key, if reverse { SeekOp::LT } else { SeekOp::GT })?;
        }
        Ok(IOResult::Done(()))
    }
}
impl CursorTrait for Cursor {
    fn last(&mut self) -> IOResultOr<()> {
        self.null = false;
        let row = self.session.read(|s, db| db.tree(self.tree).last(s))?;
        self.position(row);
        Ok(IOResult::Done(()))
    }
    fn rewind(&mut self) -> IOResultOr<()> {
        self.null = false;
        let row = self.session.read(|s, db| db.tree(self.tree).first(s))?;
        self.position(row);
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
        self.session.write(|s, db| {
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
        self.session.write(|s, db| {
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
