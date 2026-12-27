//! Bind one dropping guard to each registry identity under the Claims lock.
use super::*;
use sto_core::protocol::{
    reader_exclusion::ReadSetAdmission,
    scope_set::{Admission, ScopeSet},
    write_reservations::Scope,
};

/// `output` belongs to the caller and must outlive its Claims lock guard.
/// On failure it may contain borrowed old guards. Dropping them here could
/// run their last-owner cleanup while that same mutex is held.
pub(super) fn capture<T>(
    registry: &mut reader_exclusion::Registry,
    guards: &mut BTreeMap<u64, Weak<T>>,
    origin: Origin,
    scopes: &ScopeSet,
    output: &mut [Option<Arc<T>>],
    make: impl Fn(ReaderId, &Scope) -> T,
) -> Result<()> {
    match try_capture(registry, guards, origin, scopes, output, make)? {
        Admission::Admitted => Ok(()),
        Admission::Blocked => Err(Error::new(
            ErrorCode::Busy,
            "SQL catalog excludes new admission",
        )),
        Admission::Capacity => Err(Error::new(
            ErrorCode::Capacity,
            "SQL catalog admission capacity exhausted",
        )),
    }
}

pub(super) fn try_capture<T>(
    registry: &mut reader_exclusion::Registry,
    guards: &mut BTreeMap<u64, Weak<T>>,
    origin: Origin,
    scopes: &ScopeSet,
    output: &mut [Option<Arc<T>>],
    make: impl Fn(ReaderId, &Scope) -> T,
) -> Result<Admission> {
    let acquired = match registry.acquire_readers(origin, scopes, true)? {
        ReadSetAdmission::Granted(acquired) => acquired,
        ReadSetAdmission::Blocked => return Ok(Admission::Blocked),
        ReadSetAdmission::Capacity => return Ok(Admission::Capacity),
    };
    let mut refusal = None;
    for (reader, slot) in acquired.iter().zip(output.iter_mut()) {
        if reader.newly_acquired {
            if guards.contains_key(&reader.id.serial) {
                refusal = Some(Error::new(
                    ErrorCode::Fatal,
                    "new reader identity already owns a guard",
                ));
                break;
            }
        } else {
            match guards.get(&reader.id.serial) {
                Some(prior) => {
                    *slot = prior.upgrade();
                    if slot.is_none() {
                        refusal = Some(Error::new(ErrorCode::Busy, "previous reader is finishing"));
                        break;
                    }
                }
                None => {
                    refusal = Some(Error::new(
                        ErrorCode::Fatal,
                        "retained reader has no owning guard",
                    ));
                    break;
                }
            }
        }
    }
    if let Some(error) = refusal {
        // New entries have no dropping guard yet. Old entries and their Arc
        // owners survive; a concurrent last Drop may already be waiting on us.
        for reader in acquired.iter().filter(|reader| reader.newly_acquired) {
            if !registry.release_reader(reader.id, origin, true)? {
                return Err(Error::new(
                    ErrorCode::Fatal,
                    "new reader cleanup lost its identity",
                ));
            }
        }
        return Err(error);
    }
    for ((reader, scope), slot) in acquired.iter().zip(scopes.as_slice()).zip(output) {
        if reader.newly_acquired {
            let guard = Arc::new(make(reader.id, scope));
            guards.insert(reader.id.serial, Arc::downgrade(&guard));
            *slot = Some(guard);
        }
    }
    Ok(Admission::Admitted)
}
