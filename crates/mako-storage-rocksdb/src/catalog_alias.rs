use super::*;
pub(super) struct Alias {
    pub native: sto::CatalogAlias,
    pub logical: Option<u16>,
}
impl api::CatalogAliasBackend for Alias {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn prefix(&self) -> &[u8] {
        self.native.prefix()
    }
    fn is_writable(&self) -> bool {
        self.native.is_writable()
    }
    fn is_writer_pending(&self) -> bool {
        self.native.is_writer_pending()
    }
}
pub(super) fn alias(alias: &api::CatalogAlias) -> api::Result<&Alias> {
    alias
        .as_any()
        .downcast_ref::<Alias>()
        .ok_or_else(|| api::Error::invalid("foreign catalog alias backend"))
}
pub(super) fn capacity(message: &str) -> api::Error {
    api::Error {
        kind: api::ErrorKind::Capacity,
        message: message.into(),
    }
}
pub(super) fn point(alias: &Alias, key: &[u8]) -> api::Result<()> {
    if key.len() > sto_core::limits::MAX_KEY {
        return Err(capacity("catalog key limit"));
    }
    if !key.starts_with(alias.native.prefix()) {
        return Err(api::Error::invalid("key outside catalog alias"));
    }
    Ok(())
}
pub(super) fn bounds(
    alias: &Alias,
    lower: Bound<&[u8]>,
    upper: Bound<&[u8]>,
    limit: usize,
) -> api::Result<()> {
    for bound in [lower, upper] {
        if let Bound::Included(key) | Bound::Excluded(key) = bound {
            if key.len() > sto_core::limits::MAX_KEY + 1 {
                return Err(capacity("catalog bound limit"));
            }
        }
    }
    if limit > 4096 {
        return Err(capacity("catalog row limit"));
    }
    if !sto_core::catalog::contains_range(alias.native.prefix(), lower, upper) {
        return Err(api::Error::invalid("range outside catalog alias"));
    }
    Ok(())
}

/// Commands run on the existing owner lane and original native Transaction.
/// Handles carry only alias metadata; all private rows remain in native STO.
pub(super) enum Operation {
    Bind(sto::CatalogReadView),
    Stage(sto::CatalogAlias, u64),
    Confirm(sto::CatalogAlias, u64),
    Cancel(sto::CatalogAlias, u64),
    Get(sto::CatalogAlias, Vec<u8>),
    Mutate(sto::CatalogAlias, u16, api::Mutation, Vec<u8>, Vec<u8>),
    Scan(
        sto::CatalogAlias,
        Bound<Vec<u8>>,
        Bound<Vec<u8>>,
        bool,
        usize,
    ),
}
