//! Buffer the source query separately from residual aggregation stages. Source
//! EOF releases the collection dependency while buffered rows remain readable.
use super::*;

const SOURCE_BYTES: usize = 4 * 1024 * 1024;

impl Pipeline {
    fn load_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
    ) -> Result<()> {
        if generation.is_none() {
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        if tx.collection_generation(database, collection)? != generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        let point = match self.stages.first() {
            Some(Stage::Match(query)) if self.source_end != 0 => query.point_id().cloned(),
            _ => None,
        };
        if let Some(id) = point {
            if let Some(document) = tx.get(database, collection, &id)? {
                if let Some(value) =
                    self.apply_range(Value::from_document(document)?, 0, self.source_end)?
                {
                    self.source_batch.push_back(value);
                }
            }
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        let after = self.after.clone();
        let mut bytes = 0usize;
        let exhausted =
            tx.visit_documents_after(database, collection, after.as_deref(), |key, document| {
                let output =
                    self.apply_range(Value::from_document(document)?, 0, self.source_end)?;
                self.after = Some(key.to_vec());
                if let Some(value) = output {
                    bytes = bytes.saturating_add(value.bytes());
                    self.source_batch.push_back(value);
                }
                Ok(self.cutoff.is_none()
                    && bytes <= SOURCE_BYTES
                    && (self.source_batch_count == 0
                        || self.source_batch.len() < self.source_batch_count))
            })?;
        if exhausted || self.cutoff.is_some() {
            self.close_source(self.source_end);
            // A source limit has finished loading its buffer. A later limit
            // must still be able to dispose the remaining buffered rows.
            self.cutoff = None;
        } else if self.source_batch_count != 0 && self.source_batch.len() >= self.source_batch_count
        {
            self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
        }
        Ok(())
    }

    pub(super) fn consume_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        batch: &mut Batch,
    ) -> Result<()> {
        loop {
            if self.source_batch.is_empty() && !self.source_done {
                self.load_source(tx, database, collection, generation)?;
            }
            let Some(value) = self.source_batch.pop_front() else {
                return Ok(());
            };
            if let Some(output) = self.apply(value, self.source_end)? {
                self.emit(output, batch)?;
            }
            if let Some(cutoff) = self.cutoff.filter(|index| *index >= self.source_end) {
                self.source_batch.clear();
                self.close_source(cutoff + 1);
            }
            if batch.full() || self.pending.is_some() {
                return Ok(());
            }
        }
    }
}
