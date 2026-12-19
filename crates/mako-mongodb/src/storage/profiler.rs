//! Profiler output uses capped storage without generating document IDs.
use super::*;
use crate::profiler::COLLECTION;

impl DocumentTransaction<'_> {
    pub(crate) fn enable_profiler(&mut self, database: &str) -> Result<[u8; 12]> {
        if let Some(collection) = self.metadata(database, COLLECTION, false)? {
            if !collection.capped() {
                return Err(Error::new(
                    48,
                    "NamespaceExists",
                    format!("{database}.{COLLECTION} exists but isn't capped"),
                ));
            }
            return Ok(collection.id);
        }
        let options = crate::collection_validation_options::Options {
            capped: crate::capped::Options {
                enabled: Some(true),
                size: Some(1 << 20),
                ..Default::default()
            },
            ..Default::default()
        };
        self.create_validated_collection(
            database,
            COLLECTION,
            &options,
            &crate::expression::Context::default(),
        )?;
        Ok(self
            .metadata(database, COLLECTION, false)?
            .expect("just created")
            .id)
    }
}

impl Store {
    pub(crate) fn append_profile(
        &self,
        worker: &mut Worker,
        database: &str,
        id: [u8; 12],
        entry: &Document,
    ) -> Result<()> {
        let bytes = crate::codec::encode(entry)?;
        if bytes.len() > MAX_BSON_BYTES {
            return Ok(());
        }
        self.database.check_worker(worker)?;
        let mut gate = self.lock_catalog()?;
        if !self.diagnostic_write_allowed()? {
            return Ok(());
        }
        self.transaction_under_gate(worker, &mut gate, |tx| {
            let Some(metadata) = tx.metadata(database, COLLECTION, false)? else {
                return Ok(());
            };
            // The operation may have started before a concurrent drop and
            // re-enable. Never recreate a namespace from a delayed sample.
            if metadata.id != id || !metadata.capped() || !metadata.indexes.is_empty() {
                return Ok(());
            }
            let generation = tx.allocate_record_id()?;
            let key = tx.capped_address(&id, generation)?;
            tx.inner.insert(tx.table, &key, &bytes)?;
            tx.inner
                .put(tx.table, &record_generation_key(&key)?, &generation)?;
            tx.write_capped(&metadata, entry, None)?;
            tx.touch_collection(&id)?;
            Ok(())
        })
    }
}
