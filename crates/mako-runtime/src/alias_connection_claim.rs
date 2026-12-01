//! Alias membership survives its data snapshot without retaining data pins.
use super::*;
use sto_core::protocol::reader_exclusion::AliasReadAdmission;

impl Claims {
    pub(crate) fn capture_alias_connection(
        self: &Arc<Self>,
        origin: Origin,
        alias: u64,
        reader: &Reader,
        protection: &Protection,
    ) -> Result<Arc<ConnectionClaim>> {
        protection.check()?;
        // The last upgraded guard must drop after the registry mutex unlocks.
        let mut output = None;
        self.with_state(|state, _| {
            if reader.origin != origin || reader.alias != Some(alias) {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "connection seed alias changed",
                ));
            }
            state
                .readers
                .check_reader(reader.id, origin, state.writers.is_ready())?;
            let acquired = match state.connections.acquire_alias_reader(
                origin,
                alias,
                reader.scope().clone(),
                true,
            )? {
                AliasReadAdmission::Granted(acquired) => acquired,
                AliasReadAdmission::Blocked => {
                    return Err(Error::new(
                        ErrorCode::Busy,
                        "catalog excludes new connections",
                    ))
                }
                AliasReadAdmission::Capacity => {
                    return Err(Error::new(
                        ErrorCode::Capacity,
                        "connection claim capacity exhausted",
                    ))
                }
            };
            if acquired.newly_acquired {
                if state.connection_guards.contains_key(&acquired.id.serial) {
                    let error = Error::new(
                        ErrorCode::Fatal,
                        "new alias membership already owns a guard",
                    );
                    state.failure = Some(error.clone());
                    state
                        .connections
                        .release_reader(acquired.id, origin, true)?;
                    return Err(error);
                }
                let guard = Arc::new(ConnectionClaim {
                    claims: self.clone(),
                    id: acquired.id,
                    origin,
                });
                state
                    .connection_guards
                    .insert(acquired.id.serial, Arc::downgrade(&guard));
                output = Some(guard);
            } else {
                let Some(prior) = state.connection_guards.get(&acquired.id.serial) else {
                    let error = Error::new(
                        ErrorCode::Fatal,
                        "retained alias membership has no owning guard",
                    );
                    state.failure = Some(error.clone());
                    return Err(error);
                };
                output = prior.upgrade();
                if output.is_none() {
                    return Err(Error::new(
                        ErrorCode::Busy,
                        "previous alias membership is finishing",
                    ));
                }
            }
            Ok(())
        })?;
        protection.check()?;
        Ok(output.expect("admitted alias connection"))
    }
}
