//! Direct, bounded reads of the committed local log. The key suffix is the
//! big-endian operation timestamp, so a resume does not scan older entries.
use super::*;

fn missing() -> Error {
    Error::new(286,"ChangeStreamHistoryLost","Resume of change stream was not possible, as the resume point may no longer be in the oplog.")
        .with_details(doc!{"errorLabels":["NonResumableChangeStreamError"]})
}

fn timestamp(sequence: &[u8]) -> Result<Timestamp> {
    if sequence.len() != 12 || sequence[..4] != [0; 4] {
        return Err(missing());
    }
    Ok(Timestamp {
        time: u32::from_be_bytes(sequence[4..8].try_into().unwrap()),
        increment: u32::from_be_bytes(sequence[8..].try_into().unwrap()),
    })
}

impl DocumentTransaction<'_> {
    pub(crate) fn log_head(&mut self) -> Result<([u8; 12], Timestamp)> {
        let info = self.tail_info("local", OPLOG)?.ok_or_else(missing)?;
        let last = self
            .inner
            .get_read_only(self.table, &record_address::counter_key(&info.id))?
            .ok_or_else(missing)?;
        Ok((info.id, timestamp(&last)?))
    }

    fn first_log_key(&mut self, id: &[u8; 12]) -> Result<[u8; 12]> {
        let (lo, hi) = scan_range(id, None)?;
        let mut first = None;
        self.inner
            .visit_read_only(self.table, &lo, Some(&hi), false, |key, _| {
                first = key[lo.len()..].try_into().ok();
                false
            })?;
        first.ok_or_else(missing)
    }

    pub(crate) fn oplog_bounds(&mut self) -> Result<Document> {
        let (id, last) = self.log_head()?;
        let first = timestamp(&self.first_log_key(&id)?)?;
        Ok(doc! {"latestOptime":last,"earliestOptime":first})
    }

    pub(crate) fn log_read(
        &mut self,
        id: &[u8; 12],
        from: Timestamp,
    ) -> Result<(Vec<Document>, bool)> {
        let first = self.first_log_key(id)?;
        let position = address(from);
        if first > position
            && self
                .inner
                .get_read_only(self.table, FIRST_RECORD)?
                .as_deref()
                != Some(&first[..])
        {
            return Err(missing());
        }
        let (_, hi) = scan_range(id, None)?;
        let seek = document_key(id, &position);
        let mut rows = Vec::new();
        let mut error = None;
        let mut size = 0;
        let mut more = false;
        self.inner
            .visit_read_only(self.table, &seek, Some(&hi), false, |_, value| {
                if rows.len() >= 128 || size >= 1024 * 1024 {
                    more = true;
                    return false;
                }
                size += value.len();
                match crate::codec::decode(value) {
                    Ok(row) => rows.push(row),
                    Err(e) => {
                        error = Some(e);
                        return false;
                    }
                }
                true
            })?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok((rows, more))
    }

    pub(crate) fn log_lookup(
        &mut self,
        db: &str,
        name: &str,
        uuid: &Bson,
        id: &Bson,
    ) -> Result<Option<Document>> {
        // Drop and reuse of a name must never expose a row from a new
        // collection to an older change event.
        let Some(meta) = self.catalog_entry(db, name)? else {
            return Ok(None);
        };
        if &Bson::from(meta.uuid) != uuid {
            return Ok(None);
        }
        self.get(db, name, id)
    }
}
