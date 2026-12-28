//! Live certificates for direct RocksDB participants. An ordinary journal
//! proposal must match the immutable redo and transaction ID of a locked
//! participant. Durable retries and follower replay have a journal receipt.
use super::{api, error, sto, TransactionId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(super) struct Votes(Mutex<BTreeMap<TransactionId, Arc<[api::RedoRow]>>>);

pub(super) struct Reservation {
    votes: Arc<Votes>,
    pub id: TransactionId,
    pub rows: Arc<[api::RedoRow]>,
}

impl Votes {
    pub fn register(
        self: &Arc<Self>,
        id: TransactionId,
        rows: Vec<api::RedoRow>,
    ) -> api::Result<Reservation> {
        let rows = Arc::from(rows);
        let mut active = self.0.lock().unwrap();
        match active.entry(id) {
            std::collections::btree_map::Entry::Occupied(_) => Err(error(sto::Error::Conflict)),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Arc::clone(&rows));
                Ok(Reservation {
                    votes: Arc::clone(self),
                    id,
                    rows,
                })
            }
        }
    }

    pub fn check(&self, id: TransactionId, rows: &[api::RedoRow]) -> api::Result<()> {
        let expected = self.0.lock().unwrap().get(&id).cloned();
        if expected.as_deref() != Some(rows) {
            return Err(api::Error {
                kind: api::ErrorKind::Conflict,
                message: "Prepare does not match a locked participant".into(),
            });
        }
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.votes.0.lock().unwrap().remove(&self.id);
    }
}
