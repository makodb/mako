//! Group client inserts before opening per-document retries. All validation
//! precedes RecordId allocation. A failed storage attempt consumes its range
//! of collection-local RecordIds, but no document or index entry survives.
use super::*;
use crate::insert::Prepared;

#[cfg(test)]
mod tests;

impl Store {
    /// True means the group committed. False asks the command to retry its
    /// already prepared documents individually in the requested order.
    pub(crate) fn insert_group(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
        group: &[(usize, Prepared)],
        bypass_validation: bool,
    ) -> Result<bool> {
        debug_assert!(!group.is_empty());
        self.database.check_worker(worker)?;
        let mut gate = self.lock_gate()?;
        let mut failed_reservation = false;
        let mut retryable = false;
        let result = self.transaction_under_gate(worker, &mut gate, |tx| {
            retryable = true;
            crate::profiler::writable(database, collection)?;
            let metadata = tx
                .metadata(database, collection, true)?
                .expect("created collection");
            if group.len() > 1 && metadata.capped() {
                retryable = false;
                return Ok(false);
            }
            tx.bypass_document_validation(bypass_validation);
            for (_, prepared) in group {
                tx.validate_document(database, collection, &metadata, None, prepared.document())?;
            }
            // Only ordinary sequenced collections have independent record
            // addresses and no eviction while we defer the primary index.
            let mut append = if group.len() > 1
                && metadata.sequenced()
                && !metadata.clustered()
                && !metadata.options.contains_key("timeseries")
            {
                let ids = group
                    .iter()
                    .map(|(_, row)| row.document().get("_id").expect("prepared identifier"));
                Tree::primary(&mut tx.inner, tx.table, &metadata, false)
                    .and_then(|mut tree| tree.prepare_append(ids))
                    .inspect_err(|_| failed_reservation = true)?
            } else {
                None
            };
            for (_, prepared) in group {
                let document = prepared.document();
                let value = crate::codec::encode(document)?;
                if value.len() > prepared.maximum_size() {
                    return Err(Error::new(
                        10334,
                        "BSONObjectTooLarge",
                        "document exceeds 16 MiB",
                    ));
                }
                tx.insert_encoded(
                    database,
                    collection,
                    &metadata,
                    document,
                    &value,
                    append.as_mut(),
                )
                .inspect_err(|_| failed_reservation = true)?;
            }
            if let Some(append) = append {
                Tree::primary(&mut tx.inner, tx.table, &metadata, false)
                    .and_then(|mut tree| tree.finish_append(append))
                    .inspect_err(|_| failed_reservation = true)?;
            }
            // A commit or publication failure can have an uncertain outcome.
            // Only retry a group that was rolled back during execution.
            retryable = false;
            Ok(true)
        });
        match result {
            Ok(committed) => Ok(committed),
            Err(error) if !retryable || matches!(error.code, 50 | 11600 | 11601) => Err(error),
            Err(error) => {
                if failed_reservation {
                    // Keep the gate across rollback and counter update. A
                    // concurrent rename/drop must never redirect the gap.
                    self.transaction_under_gate(worker, &mut gate, |tx| {
                        let metadata = tx
                            .metadata(database, collection, true)?
                            .expect("created collection");
                        tx.skip_addresses(&metadata, group.len())
                    })?;
                }
                if group.len() == 1 {
                    Err(error)
                } else {
                    Ok(false)
                }
            }
        }
    }
}
