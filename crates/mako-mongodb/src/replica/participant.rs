//! A single checkout serializes statements for one session across connections.
//! Keep an in-memory high water mark even when a write fails or has no match.
//! Durable history advances only with an actual mutation.
use super::*;
use crate::session::Id;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Registry {
    entries: Mutex<BTreeMap<Id, Arc<Mutex<Participant>>>>,
}

pub(crate) struct Participant {
    highest: Option<i64>,
    touched: Instant,
}

#[derive(Clone, Copy)]
pub(crate) struct Attempt<'a> {
    pub(crate) id: &'a Id,
    pub(crate) number: i64,
    pub(crate) term: i64,
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "transaction participant is poisoned")
}

impl Registry {
    pub(crate) fn get(&self, id: &Id) -> Result<Arc<Mutex<Participant>>> {
        let mut entries = self.entries.lock().map_err(|_| poisoned())?;
        Ok(Arc::clone(entries.entry(id.clone()).or_insert_with(|| {
            Arc::new(Mutex::new(Participant {
                highest: None,
                touched: Instant::now(),
            }))
        })))
    }

    pub(crate) fn expire(&self, timeout: Duration) -> Result<()> {
        self.entries
            .lock()
            .map_err(|_| poisoned())?
            .retain(|_, entry| {
                Arc::strong_count(entry) > 1
                    || entry
                        .try_lock()
                        .map_or(true, |p| p.touched.elapsed() < timeout)
            });
        Ok(())
    }
}

impl Participant {
    pub(crate) fn checkout(entry: &Mutex<Self>) -> Result<MutexGuard<'_, Self>> {
        loop {
            crate::session_cache::check_interrupt()?;
            match entry.try_lock() {
                Ok(mut guard) => {
                    guard.touched = Instant::now();
                    return Ok(guard);
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(1))
                }
            }
        }
    }

    pub(crate) fn start_write(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        attempt: Attempt<'_>,
    ) -> Result<()> {
        let Attempt { id, number, .. } = attempt;
        if self.highest.is_none() {
            self.highest = store.read_transaction(worker, |tx| tx.last_transaction(id))?;
        }
        if let Some(old) = self.highest.filter(|old| *old > number) {
            return Err(Error::new(225,"TransactionTooOld",format!("Retryable write with txnNumber {number} is prohibited on session {id} because a newer retryable write with txnNumber {old} has already started on this session.")));
        }
        self.highest = Some(number);
        Ok(())
    }
}
