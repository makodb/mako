use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AliasReadAdmission {
    Granted(AcquiredReader),
    Blocked,
    Capacity,
}

impl Registry {
    /// Acquire a distinct reader for one alias of the original transaction.
    /// Exact retries retain its existing guard. Native capture owns monotone
    /// alias serials and must never reuse a completed/canceled capture identity.
    pub fn acquire_alias_reader(
        &mut self,
        origin: Origin,
        alias: u64,
        scope: Scope,
        healthy: bool,
    ) -> Result<AliasReadAdmission> {
        self.ready(healthy)?;
        self.validate_origin(origin)?;
        if alias == 0 {
            return Err(invalid("catalog alias serial must be nonzero"));
        }
        if let Some((&serial, reader)) = self
            .readers
            .iter()
            .find(|(_, reader)| reader.origin == origin && reader.alias == Some(alias))
        {
            if reader.scope != scope {
                return Err(conflict("catalog alias reader changed scope"));
            }
            return Ok(AliasReadAdmission::Granted(AcquiredReader {
                id: self.reader_id(serial),
                newly_acquired: false,
            }));
        }
        let blocked = self.gates.values().any(|gate| {
            core::blocks_new_alias_reader(
                overlap(&gate.scope, &scope),
                gate.origin == origin,
                alias,
                gate.alias.unwrap_or(0),
            )
        });
        if !core::may_capture(self.is_ready(), healthy, blocked) {
            return Ok(AliasReadAdmission::Blocked);
        }
        let Some(next) = allocate(self.next, self.readers.len(), self.reader_capacity) else {
            return Ok(AliasReadAdmission::Capacity);
        };
        let id = self.reader_id(self.next);
        self.readers.insert(
            id.serial,
            Reader {
                origin,
                scope,
                alias: Some(alias),
            },
        );
        self.next = next;
        Ok(AliasReadAdmission::Granted(AcquiredReader {
            id,
            newly_acquired: true,
        }))
    }

    /// Reserved ownership must belong to this exact alias's original native
    /// writer. A sibling reader keeps the gate pending until its final borrower
    /// releases it. The original transaction capture remains exempt.
    pub fn request_alias(
        &mut self,
        origin: Origin,
        alias: u64,
        scope: Scope,
        source: Option<Source>,
        reserved: bool,
        healthy: bool,
    ) -> Result<Exclusion> {
        self.ready(healthy)?;
        self.validate_origin(origin)?;
        if alias == 0
            || !self.readers.values().any(|reader| {
                reader.origin == origin && reader.alias == Some(alias) && reader.scope == scope
            })
        {
            return Err(conflict("exclusion requires its exact live alias reader"));
        }
        self.request_owner(origin, scope, source, Some(alias), reserved, healthy)
    }
}
