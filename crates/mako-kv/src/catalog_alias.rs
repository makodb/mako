use crate::{Error, Result, SqlScope, TransactionId};

/// One independently captured catalog base in an existing transaction.
/// Cloning preserves identity. Dropping a handle does not release its snapshot
/// or dependencies before the original transaction completes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogAlias {
    transaction: TransactionId,
    serial: u64,
    scope: SqlScope,
}

impl CatalogAlias {
    /// For session providers. The provider must verify the exact handle against
    /// its confirmed captures on every operation; construction grants no access.
    pub fn new(transaction: TransactionId, serial: u64, scope: SqlScope) -> Result<Self> {
        if serial == 0 {
            return Err(Error::invalid("catalog alias serial must be nonzero"));
        }
        Ok(Self {
            transaction,
            serial,
            scope,
        })
    }
    pub fn transaction_id(&self) -> TransactionId {
        self.transaction
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn scope(&self) -> &SqlScope {
        &self.scope
    }
}

/// A refused capture preserves existing aliases, modes and private effects.
/// Errors retain the original transaction's cleanup and fencing requirements.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AliasCapture {
    Ready(CatalogAlias),
    Blocked,
    Capacity,
}
