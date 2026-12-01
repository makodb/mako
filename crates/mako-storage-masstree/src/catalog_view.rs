use super::*;

pub(super) struct View(pub native::CatalogReadView);
impl api::CatalogReadViewBackend for View {
    fn as_any(&self) -> &dyn Any { self }
    fn check_lifetime(&self) -> api::Result<()> {
        self.0.check_lifetime().map_err(error)
    }
    fn catalog_facts(&self) -> api::Result<sto_core::catalog::Facts> {
        self.0.catalog_facts().map_err(error)
    }
    fn read_view_facts(&self) -> api::Result<api::ReadViewCheck> {
        self.0.read_view_facts().map(view_facts).map_err(error)
    }
    fn get(&self, key: &[u8]) -> api::Result<api::VersionedValue> {
        self.0
            .get(key)
            .map(|row| api::VersionedValue {
                value: row.value,
                commit_time: row.commit_time,
            })
            .map_err(error)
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
            .map(|rows| {
                rows.into_iter()
                    .map(|row| api::VersionedRow {
                        key: row.key,
                        value: row.value,
                        commit_time: row.commit_time,
                    })
                    .collect()
            })
            .map_err(error)
    }
}
