//! Membership exclusion shares the writer and actual-reader admission lock.
use super::*;
use sto_core::protocol::reader_exclusion::{Admission, Exclusion};

impl Claims {
    pub(crate) fn exclude_connections(
        &self,
        held: &mut Held,
        origin: Origin,
        source: Option<ConnectionLeaseId>,
        connection: Option<&ConnectionClaim>,
        protection: &Protection,
    ) -> Result<Admission> {
        self.exclude_connection_owner(held, origin, None, (source, connection), protection)
    }

    pub(crate) fn exclude_alias_connections(
        &self,
        held: &mut Held,
        origin: Origin,
        alias: u64,
        source: (Option<ConnectionLeaseId>, Option<&ConnectionClaim>),
        protection: &Protection,
    ) -> Result<Admission> {
        self.exclude_connection_owner(held, origin, Some(alias), source, protection)
    }

    fn exclude_connection_owner(
        &self,
        held: &mut Held,
        origin: Origin,
        alias: Option<u64>,
        (source, connection): (Option<ConnectionLeaseId>, Option<&ConnectionClaim>),
        protection: &Protection,
    ) -> Result<Admission> {
        protection.check()?;
        self.with_state(|state, now| {
            if held.exclusion_alias != alias {
                return Err(Error::new(ErrorCode::Invalid, "connection exclusion reader alias changed"));
            }
            if held.claim.mode != Mode::Reserved || held.promotion_pending {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "connection exclusion requires final Reserved ownership",
                ));
            }
            state
                .writers
                .renew(held.id, origin, now, LEASE_MILLIS, true)?;
            state
                .writers
                .check_reserved(held.id, origin, &held.claim.scope, now, true)?;
            let actual = held.exclusion.ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "connection exclusion requires granted reader exclusion",
                )
            })?;
            let actual = state.readers.state(actual, origin)?;
            if !actual.granted || actual.phase != Phase::Active {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "connection exclusion requires granted reader exclusion",
                ));
            }
            let result = if let Some(gate) = held.connection_exclusion {
                if held.connection_source != source {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "connection exclusion source changed",
                    ));
                }
                state.connections.advance(gate, origin, true, true)?
            } else {
                let exemption = match (source, connection) {
                    (None, None) => None,
                    (Some(_), Some(connection)) => {
                        Some(connection.source_under(&state.connections, &held.claim.scope)?)
                    }
                    _ => {
                        return Err(Error::new(
                            ErrorCode::Invalid,
                            "connection exclusion source is not confirmed",
                        ))
                    }
                };
                if let Some(alias) = alias {
                    state.connections.request_alias(origin, alias, held.claim.scope.clone(), exemption, true, true)?
                } else { state.connections.request(
                    origin,
                    held.claim.scope.clone(),
                    exemption,
                    true,
                    true,
                )? }
            };
            match result {
                Exclusion::Pending(gate) | Exclusion::Granted(gate) => {
                    // Save partial ownership before a later check or reply.
                    held.connection_exclusion = Some(gate);
                    held.connection_source = source;
                    Ok(if matches!(result, Exclusion::Granted(_)) {
                        Admission::Granted
                    } else {
                        Admission::Pending
                    })
                }
                Exclusion::Capacity => Ok(Admission::Capacity),
                Exclusion::Blocked => Err(Error::new(
                    ErrorCode::Conflict,
                    "Reserved writer conflicts with another connection gate",
                )),
            }
        })
    }
}
