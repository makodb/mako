//! Live certificates for participants that hold their row locks. A first
//! Prepare in a persistent journal must match the immutable redo and the
//! transaction ID of one of them, whichever engine owns the live rows.
//! Durable retries and follower replay have a journal receipt instead.
use super::{CommitTime, Error, ErrorKind, RedoRow, Result, TransactionId};
use std::{
    collections::{btree_map::Entry, BTreeMap},
    sync::{Arc, Mutex},
};

/// Shared by all workers of one open database.
#[derive(Default)]
pub struct Votes(Mutex<BTreeMap<TransactionId, Arc<[RedoRow]>>>);

/// Drop this before the participant releases its locks.
pub struct Reservation {
    votes: Arc<Votes>,
    pub id: TransactionId,
    pub time: CommitTime,
    pub rows: Arc<[RedoRow]>,
}

fn conflict(message: &str) -> Error {
    Error {
        kind: ErrorKind::Conflict,
        message: message.into(),
    }
}

impl Votes {
    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }

    pub fn register(
        self: &Arc<Self>,
        id: TransactionId,
        time: CommitTime,
        rows: Vec<RedoRow>,
    ) -> Result<Reservation> {
        let rows = Arc::from(rows);
        match self.0.lock().unwrap().entry(id) {
            Entry::Occupied(_) => return Err(conflict("transaction already has a participant")),
            Entry::Vacant(entry) => entry.insert(Arc::clone(&rows)),
        };
        Ok(Reservation {
            votes: Arc::clone(self),
            id,
            time,
            rows,
        })
    }

    pub fn check(&self, id: TransactionId, rows: &[RedoRow]) -> Result<()> {
        let expected = self.0.lock().unwrap().get(&id).cloned();
        if expected.as_deref() != Some(rows) {
            return Err(conflict("Prepare does not match a locked participant"));
        }
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.votes.0.lock().unwrap().remove(&self.id);
    }
}
