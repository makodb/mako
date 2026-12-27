use super::*;
pub(super) struct Alias(pub native::CatalogAlias);
impl api::CatalogAliasBackend for Alias {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn prefix(&self) -> &[u8] {
        self.0.prefix()
    }
    fn is_writable(&self) -> bool {
        self.0.is_writable()
    }
    fn is_writer_pending(&self) -> bool {
        self.0.is_writer_pending()
    }
}
pub(super) fn native_alias(alias: &api::CatalogAlias) -> api::Result<&native::CatalogAlias> {
    alias
        .as_any()
        .downcast_ref::<Alias>()
        .map(|alias| &alias.0)
        .ok_or_else(|| api::Error::invalid("foreign catalog alias backend"))
}
pub(super) fn value(value: native::VersionedValue) -> api::VersionedValue {
    api::VersionedValue {
        value: value.value,
        commit_time: value.commit_time,
    }
}
pub(super) fn scan(scan: native::VersionedScan) -> api::VersionedScan {
    api::VersionedScan {
        read_dependency: scan.read_dependency,
        rows: scan
            .rows
            .into_iter()
            .map(|row| api::VersionedRow {
                key: row.key,
                value: row.value,
                commit_time: row.commit_time,
            })
            .collect(),
    }
}
