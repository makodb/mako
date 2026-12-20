//! Durable record identities preserve index traversal order across ObjectId
//! counter wrap, clock changes and process restarts. Allocation commits with
//! the record; client-visible ObjectIds still use the BSON generator.
use super::*;

// Global singleton, deliberately outside the per-namespace cleanup prefixes.
pub(super) const KEY: [u8; 1] = [12];

type Generation = [u8; 12];

// An idle snapshot may outlive several committed inserts. While holding
// the publication gate, allocate above the durable sequence and the last
// allocation of every open batch. Only the largest id per batch is needed.
#[derive(Default)]
pub(super) struct Reservations(Mutex<BTreeSet<Generation>>);

pub(super) struct Reservation {
    table: Arc<Reservations>,
    highest: Generation,
}

impl Reservations {
    pub(super) fn reserve(self: &Arc<Self>, highest: Generation) -> Reservation {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(active.insert(highest), "duplicate pending generation");
        Reservation {
            table: Arc::clone(self),
            highest,
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut active = self.table.0.lock().unwrap_or_else(|e| e.into_inner());
        active.remove(&self.highest);
    }
}

pub(super) struct Allocation<'a> {
    reserved: &'a Reservations,
    pub(super) last: Option<Generation>,
}

impl<'a> Allocation<'a> {
    pub(super) fn new(reserved: &'a Reservations) -> Self {
        Self {
            reserved,
            last: None,
        }
    }
}

fn decode(bytes: &[u8]) -> Result<[u8; 12]> {
    bytes
        .try_into()
        .map_err(|_| Error::new(1, "InternalError", "invalid document record sequence"))
}

pub(super) fn successor(mut id: [u8; 12]) -> Result<[u8; 12]> {
    for byte in id.iter_mut().rev() {
        let (next, carry) = byte.overflowing_add(1);
        *byte = next;
        if !carry {
            return Ok(id);
        }
    }
    Err(Error::new(
        1,
        "InternalError",
        "document record sequence exhausted",
    ))
}

impl Store {
    pub(super) fn prepare_record_sequence(&self) -> Result<()> {
        let mut worker = self.attach_worker()?;
        self.transaction(&mut worker, |tx| {
            if let Some(bytes) = tx.inner.get(tx.table, &KEY)? {
                decode(&bytes)?;
                return Ok(());
            }
            // Upgrade stores that used ObjectIds for record incarnations and
            // locators. Preserve every existing identity and initialize above
            // their maximum, including records awaiting namespace cleanup.
            // Stream without retaining a read set proportional to the store.
            let mut maximum = [0; 12];
            for kind in [RECORD_GENERATION_KIND, RECORD_LOCATOR_ID_KIND] {
                tx.inner.visit_read_only(
                    tx.table,
                    &[kind],
                    Some(&[kind + 1]),
                    false,
                    |key, value| {
                        if key.len() >= 13 {
                            if let Ok(id) = <[u8; 12]>::try_from(value) {
                                maximum = maximum.max(id);
                            }
                        }
                        // This discovery pass does not decode dead namespace
                        // contents. Live record readers validate their values.
                        true
                    },
                )?;
            }
            tx.inner.put(tx.table, &KEY, &maximum)?;
            Ok(())
        })
    }
}

impl DocumentTransaction<'_> {
    fn current_sequence(&mut self) -> Result<Generation> {
        let bytes = self
            .inner
            .current_record_sequence(self.table)?
            .ok_or_else(|| Error::new(1, "InternalError", "missing document record sequence"))?;
        decode(&bytes)
    }

    pub(super) fn allocate_record_id(&mut self) -> Result<Generation> {
        let last = match self.record_ids.last {
            Some(last) => last,
            None => {
                let current = self.current_sequence()?;
                let active = self
                    .record_ids
                    .reserved
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                current.max(active.last().copied().unwrap_or_default())
            }
        };
        let id = successor(last)?;
        self.inner.put(self.table, &KEY, &id)?;
        self.record_ids.last = Some(id);
        Ok(id)
    }

    pub(super) fn publish_sequence(&mut self, bytes: &[u8]) -> Result<()> {
        if decode(bytes)? > self.current_sequence()? {
            self.inner.put(self.table, &KEY, bytes)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
