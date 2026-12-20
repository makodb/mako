//! Direct, bounded reads of the committed local log. The key suffix is the
//! big-endian operation timestamp, so a resume does not scan older entries.
use super::*;

fn missing() -> Error {
    Error::new(286,"ChangeStreamHistoryLost","Resume of change stream was not possible, as the resume point may no longer be in the oplog.")
}

impl DocumentTransaction<'_> {
    pub(crate) fn log_head(&mut self) -> Result<([u8; 12], Timestamp)> {
        let info = self.tail_info("local", OPLOG)?.ok_or_else(missing)?;
        let (lo, hi) = scan_range(&info.id, None)?;
        let mut last = None;
        self.inner
            .visit_read_only(self.table, &lo, Some(&hi), true, |key, _| {
                last = (|| {
                    let suffix = key.get(lo.len() + 4..)?;
                    Some(Timestamp {
                        time: u32::from_be_bytes(suffix.get(..4)?.try_into().ok()?),
                        increment: u32::from_be_bytes(suffix.get(4..)?.try_into().ok()?),
                    })
                })();
                false
            })?;
        Ok((info.id, last.ok_or_else(missing)?))
    }

    pub(crate) fn log_read(
        &mut self,
        id: &[u8; 12],
        from: Timestamp,
    ) -> Result<(Vec<Document>, bool)> {
        let (lo, hi) = scan_range(id, None)?;
        let seek = document_key(id, &address(from));
        let mut lost = true;
        self.inner
            .visit_read_only(self.table, &lo, Some(&hi), false, |key, bytes| {
                // The initiation sentinel proves history has never rolled over.
                lost = key > seek.as_slice()
                    && !crate::codec::decode(bytes).is_ok_and(|row| {
                        row.get_str("op") == Ok("n")
                            && row
                                .get_document("o")
                                .is_ok_and(|o| o.get_str("msg") == Ok("initiating set"))
                    });
                false
            })?;
        if lost {
            return Err(missing());
        }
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
