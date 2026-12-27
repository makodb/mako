//! Live row pins for incremental BLOB handles. Tokens expire on SQL row
//! mutations in the same catalog handle. Attached aliases retain their own views.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Weak;

pub(crate) struct BlobPin {
    catalog_id: u64,
    tree: i64,
    rowid: i64,
    expired: AtomicBool,
}
impl BlobPin {
    pub(crate) fn check(&self) -> mako_sql_storage::Result<(), Failure> {
        if self.expired.load(Ordering::Acquire) {
            Err(mako_sql_storage::Error::Backend(Failure::Sql(
                LimboError::BlobHandleExpired,
            )))
        } else {
            Ok(())
        }
    }
}

impl Session {
    pub(crate) fn pin_blob(&self, tree: i64, rowid: i64) -> Result<Arc<BlobPin>> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        let pin = Arc::new(BlobPin {
            catalog_id: self.catalog_id,
            tree,
            rowid,
            expired: AtomicBool::new(false),
        });
        // Only live handles keep entries. Repeated open/close does not leave
        // a row-write history or retain a storage transaction.
        state.blob_pins.retain(|pin| pin.strong_count() != 0);
        state.blob_pins.push(Arc::downgrade(&pin));
        Ok(pin)
    }
}

impl State {
    pub(super) fn expire_blob_row(&mut self, catalog_id: u64, tree: i64, rowid: Option<i64>) {
        self.blob_pins.retain(|weak: &Weak<BlobPin>| {
            let Some(pin) = weak.upgrade() else {
                return false;
            };
            if pin.catalog_id == catalog_id
                && pin.tree == tree
                && rowid.is_none_or(|rowid| rowid == pin.rowid)
            {
                pin.expired.store(true, Ordering::Release);
            }
            true
        });
    }
}
