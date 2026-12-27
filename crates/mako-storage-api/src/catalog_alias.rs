use super::*;
pub use sto_core::catalog::adoption::Admission as CatalogWriterAdmission;

/// Backend-owned metadata for one original participant and physical capture.
/// This handle contains no independent transaction or private row ledger.
pub trait CatalogAliasBackend: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn prefix(&self) -> &[u8];
    fn is_writable(&self) -> bool;
    fn is_writer_pending(&self) -> bool;
}

/// Clones retain one binding. The backend must verify its exact original frame
/// on every operation, even if a stale handle still reports writable state.
#[derive(Clone)]
pub struct CatalogAlias(Arc<dyn CatalogAliasBackend>);
impl CatalogAlias {
    pub fn new(backend: impl CatalogAliasBackend) -> Self {
        Self(Arc::new(backend))
    }
    pub fn as_any(&self) -> &dyn Any {
        self.0.as_any()
    }
    pub fn prefix(&self) -> &[u8] {
        self.0.prefix()
    }
    pub fn is_writable(&self) -> bool {
        self.0.is_writable()
    }
    pub fn is_writer_pending(&self) -> bool {
        self.0.is_writer_pending()
    }
}
