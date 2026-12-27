//! Ordered physical index reads for dbCheck. A visitor may consult other
//! trees on the same read snapshot before advancing the cursor.
use super::*;
use crate::index_bounds::Bounds;

impl<'worker> Tree<'_, 'worker> {
    pub(crate) fn check_records(
        &mut self,
        bounds: &Bounds,
        mut visit: impl FnMut(&mut Transaction<'worker>, &[u8], &[u8], &Document) -> Result<bool>,
    ) -> Result<()> {
        self.visit_entries(bounds, None, false, true, |tree, key, entry, decoded| {
            let raw = tree.get(&entry.record)?.ok_or_else(invalid)?;
            let row = match decoded {
                Some(row) => row,
                None => crate::codec::decode(&raw)?,
            };
            if tree.ordered_entry_key(entry, &row)? != key {
                return Err(invalid());
            }
            visit(tree.transaction, &entry.record, &raw, &row)
        })?;
        Ok(())
    }

    pub(crate) fn check_index_keys(
        &mut self,
        bounds: &Bounds,
        skip_lookup: bool,
        mut visit: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<()> {
        self.visit_entries(bounds, None, false, true, |tree, key, entry, decoded| {
            // Storage uses compact typed key prefixes. Reconstruct the original
            // BSON components before emitting a KeyString for the digest.
            let mut row = match decoded {
                Some(doc) => doc,
                None => tree.document(entry)?,
            };
            let (logical, values) = if tree.pattern.is_some() {
                if !skip_lookup {
                    let mut forward = tree.record(entry)?;
                    *forward.first_mut().ok_or_else(invalid)? =
                        crate::storage::RECORD_LOCATOR_ID_KIND;
                    if tree.get(&forward)?.as_deref() != Some(&entry.record[13..25])
                        || tree.ordered_entry_key(entry, &row)? != key
                    {
                        return Err(invalid());
                    }
                }
                let pattern = tree.pattern.as_ref().ok_or_else(invalid)?;
                let logical = pattern.logical_key(key)?;
                (logical, pattern.document_for_key(&row, logical)?)
            } else {
                if !skip_lookup && tree.ordered_entry_key(entry, &row)? != key {
                    return Err(invalid());
                }
                (key, doc! {"_id":row.remove("_id").ok_or_else(invalid)?})
            };
            visit(logical, values)
        })?;
        Ok(())
    }
}
