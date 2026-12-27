use super::*;
use sto_core::catalog::Facts;

/// One bounded immutable table view. Clones share the same physical retention
/// and catalog reservations. Reads do not enroll native STO dependencies.
#[derive(Clone)]
pub struct CatalogReadView {
    table: Table,
    pin: sto_masstree::rows::CatalogPin,
    base: Arc<OwnedReadView>,
}
impl Database {
    pub fn capture_catalog_read_view(
        &self,
        table: &Table,
        prefix: &[u8],
    ) -> Result<CatalogReadView> {
        self.check_view_lifetime()?;
        if !table.belongs_to(self) {
            return Err(invalid("foreign database table"));
        }
        // The marker precedes physical capture. Publication during capture
        // prevents certification without invalidating already captured views.
        let pin = table.inner.capture_catalog_pin(prefix).map_err(access)?;
        let base = self.capture_read_view()?;
        let view = CatalogReadView {
            table: table.clone(),
            pin,
            base,
        };
        view.check_lifetime()?;
        Ok(view)
    }
}
impl CatalogReadView {
    pub(super) fn base(&self) -> &Arc<OwnedReadView> {
        &self.base
    }
    pub(super) fn pin(&self) -> sto_masstree::rows::CatalogPin {
        self.pin.clone()
    }
    pub fn table(&self) -> &Table {
        &self.table
    }
    pub fn prefix(&self) -> &[u8] {
        self.pin.prefix()
    }
    pub fn belongs_to(&self, db: &Database) -> bool {
        self.table.belongs_to(db)
    }
    pub fn check_lifetime(&self) -> Result<()> {
        self.catalog_facts().map(|_| ())
    }
    /// Publication changes currentness, not the immutable data. Writer adoption
    /// must still enroll row/range dependencies in the original STO participant.
    pub fn catalog_facts(&self) -> Result<Facts> {
        self.base.check_lifetime()?;
        self.pin.facts().map_err(row_error)
    }
    /// Preserve global facts for the existing distributed-cut certification.
    pub fn read_view_facts(&self) -> Result<ReadViewFacts> {
        self.check_lifetime()?;
        self.base.read_view_facts()
    }
    pub fn get(&self, key: &[u8]) -> Result<VersionedValue> {
        self.check_lifetime()?;
        if !key.starts_with(self.prefix()) {
            return Err(invalid("key outside catalog view"));
        }
        let row = self.base.get(&self.table, key)?;
        self.check_lifetime()?;
        Ok(row)
    }
    pub fn scan(
        &self,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<VersionedRow>> {
        self.check_lifetime()?;
        if !sto_core::catalog::contains_range(self.prefix(), lower, upper) {
            return Err(invalid("range outside catalog view"));
        }
        let rows = self.base.scan(&self.table, lower, upper, reverse, limit)?;
        self.check_lifetime()?;
        Ok(rows)
    }
}
