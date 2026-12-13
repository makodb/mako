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

/// Identity of a certified catalog base, independent of its transaction and
/// leases. Equality is meaningful only within the same backend. It proves
/// equal captured contents, not current authority or the absence of later
/// writers. Providers may conservatively change it for unrelated publications.
/// Private writes and committed overlays are not represented by this token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogSnapshot {
    scope: SqlScope,
    participants: Vec<(u32, u64, u64, u64)>,
}

impl CatalogSnapshot {
    /// Provider constructor: owner, process incarnation, storage epoch and captured
    /// generation for each original participant, in ascending owner order. These come
    /// from the certified capture, never from a new observation of current data.
    pub fn new(scope: SqlScope, participants: Vec<(u32, u64, u64, u64)>) -> Result<Self> {
        if participants.is_empty()
            || participants.iter().any(|participant| participant.1 == 0)
            || participants.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return Err(Error::invalid(
                "snapshot participants must be nonempty, ordered and have nonzero incarnations",
            ));
        }
        Ok(Self {
            scope,
            participants,
        })
    }
}
