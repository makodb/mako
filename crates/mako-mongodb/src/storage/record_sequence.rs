//! Durable record identities preserve index traversal order across ObjectId
//! counter wrap, clock changes and process restarts. Allocation commits with
//! the record; client-visible ObjectIds still use the BSON generator.
use super::*;

// Global singleton, deliberately outside the per-namespace cleanup prefixes.
pub(super) const KEY: [u8; 1] = [12];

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
    pub(super) fn allocate_record_id(&mut self) -> Result<[u8; 12]> {
        let bytes = self
            .inner
            .get(self.table, &KEY)?
            .ok_or_else(|| Error::new(1, "InternalError", "missing document record sequence"))?;
        let id = successor(decode(&bytes)?)?;
        self.inner.put(self.table, &KEY, &id)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests;
