use super::*;

pub(super) struct View(pub sto::CatalogReadView, pub Option<u16>);
impl api::CatalogReadViewBackend for View {
    fn as_any(&self) -> &dyn Any { self }
    fn check_lifetime(&self) -> api::Result<()> {
        self.0.check_lifetime().map_err(error)
    }
    fn catalog_facts(&self) -> api::Result<sto_core::catalog::Facts> {
        self.0.catalog_facts().map_err(error)
    }
    fn read_view_facts(&self) -> api::Result<api::ReadViewCheck> {
        let facts = self.0.read_view_facts().map_err(error)?;
        Ok(api::ReadViewCheck {
            captured_generation: facts.captured_generation,
            current_generation: facts.current_generation,
            captured_epoch: facts.captured_epoch,
            current_epoch: facts.current_epoch,
            writers: facts.writers,
        })
    }
    fn get(&self, key: &[u8]) -> api::Result<api::VersionedValue> {
        let row = self.0.get(key).map_err(error)?;
        Ok(api::VersionedValue {
            value: row.value,
            commit_time: row.commit_time,
        })
    }
    fn scan(
        &self,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<Vec<api::VersionedRow>> {
        self.0
            .scan(lower, upper, reverse, limit)
            .map_err(error)?
            .into_iter()
            .map(|row| {
                Ok(api::VersionedRow {
                    key: row.key,
                    value: row
                        .value
                        .ok_or_else(|| api::Error::invalid("catalog scan returned a tombstone"))?,
                    commit_time: row.commit_time,
                })
            })
            .collect()
    }
}
