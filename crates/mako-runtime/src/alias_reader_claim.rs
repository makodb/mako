//! One dropping claim for each independently captured catalog alias.
use super::*;
use sto_core::protocol::{
    reader_exclusion::AliasReadAdmission, scope_set::Admission, write_reservations::Scope,
};

impl Claims {
    pub(crate) fn try_capture_alias_reader(
        self: &Arc<Self>,
        origin: Origin,
        alias: u64,
        scope: &Scope,
        protection: &Protection,
    ) -> Result<(Admission, Option<Arc<Reader>>)> {
        protection.check()?;
        // An upgraded old guard can become the final owner during this call.
        // Its Drop must run after the common registry mutex is released.
        let mut output = None;
        let result = self.with_state(|state, _| {
            if !state.writers.is_ready() {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "writer admission recovery incomplete",
                ));
            }
            let acquired =
                match state
                    .readers
                    .acquire_alias_reader(origin, alias, scope.clone(), true)?
                {
                    AliasReadAdmission::Granted(acquired) => acquired,
                    AliasReadAdmission::Blocked => return Ok(Admission::Blocked),
                    AliasReadAdmission::Capacity => return Ok(Admission::Capacity),
                };
            if acquired.newly_acquired {
                if state.guards.contains_key(&acquired.id.serial) {
                    let error = Error::new(
                        ErrorCode::Fatal,
                        "new alias reader identity already owns a guard",
                    );
                    state.failure = Some(error.clone());
                    state.readers.release_reader(acquired.id, origin, true)?;
                    return Err(error);
                }
                let guard = Arc::new(Reader::new_alias(
                    self.clone(),
                    acquired.id,
                    origin,
                    scope.clone(),
                    alias,
                ));
                state
                    .guards
                    .insert(acquired.id.serial, Arc::downgrade(&guard));
                output = Some(guard);
            } else {
                let Some(prior) = state.guards.get(&acquired.id.serial) else {
                    let error = Error::new(
                        ErrorCode::Fatal,
                        "retained alias reader has no owning guard",
                    );
                    state.failure = Some(error.clone());
                    return Err(error);
                };
                output = prior.upgrade();
                if output.is_none() {
                    return Err(Error::new(
                        ErrorCode::Busy,
                        "previous alias reader is finishing",
                    ));
                }
            }
            Ok(Admission::Admitted)
        });
        let admission = result?;
        protection.check()?;
        Ok((admission, output))
    }
}
