use super::*;
use crate::protocol::scope_set::ScopeSet;

/// The caller may retract newly acquired claims if a later owner refuses.
/// Previously retained identities belong to the original reader and survive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AcquiredReader {
    pub id: ReaderId,
    pub newly_acquired: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadSetAdmission {
    /// Entries follow the canonical order of the requested ScopeSet.
    Granted(Vec<AcquiredReader>),
    Blocked,
    Capacity,
}

impl Registry {
    /// Admit all requested scopes, or leave the registry and serial allocation
    /// unchanged. Exact retries retain their identities even under a pending
    /// gate; they never authorize recapturing the underlying physical snapshot.
    pub fn acquire_readers(
        &mut self,
        origin: Origin,
        scopes: &ScopeSet,
        healthy: bool,
    ) -> Result<ReadSetAdmission> {
        self.ready(healthy)?;
        self.validate_origin(origin)?;
        let mut acquired = Vec::with_capacity(scopes.as_slice().len());
        let mut next = self.next;
        let mut count = self.readers.len();
        for scope in scopes.as_slice() {
            if let Some((&serial, _)) = self
                .readers
                .iter()
                .find(|(_, reader)| reader.origin == origin && reader.scope == *scope && reader.alias.is_none())
            {
                acquired.push(AcquiredReader {
                    id: self.reader_id(serial),
                    newly_acquired: false,
                });
                continue;
            }
            let blocked = self.gates.values().any(|gate| {
                core::blocks_new_alias_reader(overlap(&gate.scope, scope), gate.origin == origin, 0, gate.alias.unwrap_or(0))
            });
            if !core::may_capture(self.is_ready(), healthy, blocked) {
                return Ok(ReadSetAdmission::Blocked);
            }
            let Some(after) = allocate(next, count, self.reader_capacity) else {
                return Ok(ReadSetAdmission::Capacity);
            };
            acquired.push(AcquiredReader {
                id: self.reader_id(next),
                newly_acquired: true,
            });
            next = after;
            count += 1;
        }
        // No fallible registry work remains. Publication is under the caller's
        // common reader/writer admission lock.
        for (scope, reader) in scopes.as_slice().iter().zip(&acquired) {
            if reader.newly_acquired {
                self.readers.insert(
                    reader.id.serial,
                    Reader {
                        origin,
                        scope: scope.clone(),
                        alias: None,
                    },
                );
            }
        }
        self.next = next;
        Ok(ReadSetAdmission::Granted(acquired))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_exhaustion_refuses_the_entire_set_without_recycling() {
        let mut registry = Registry::new(0, 1, 8, 8).unwrap();
        registry.finish_recovery().unwrap();
        registry.next = u64::MAX - 1;
        let origin = Origin {
            transaction: crate::protocol::journal::TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 1,
                attempt: 1,
            },
            participant_lease: 1,
            term: 0,
        };
        let a = Scope::new(1, b"a/".to_vec()).unwrap();
        let scopes =
            ScopeSet::new(vec![a.clone(), Scope::new(1, b"z/".to_vec()).unwrap()]).unwrap();
        assert_eq!(
            registry.acquire_readers(origin, &scopes, true).unwrap(),
            ReadSetAdmission::Capacity
        );
        assert_eq!(registry.reader_count(), 0);
        assert_eq!(registry.next, u64::MAX - 1);
        let ReadAdmission::Granted(id) = registry.acquire_reader(origin, a.clone(), true).unwrap()
        else {
            panic!("last serial")
        };
        assert_eq!(id.serial, u64::MAX - 1);
        assert_eq!(
            registry.acquire_reader(origin, a, true).unwrap(),
            ReadAdmission::Granted(id)
        );
        assert!(registry.release_reader(id, origin, true).unwrap());
        assert_eq!(
            registry.acquire_readers(origin, &scopes, true).unwrap(),
            ReadSetAdmission::Capacity
        );
        assert_eq!(registry.reader_count(), 0);
    }
}
