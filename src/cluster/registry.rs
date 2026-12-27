//! Logical shard lifecycle. The identity domain is separate from live members.
use vstd::prelude::*;
verus! {
pub const ID_LIMIT: u32 = 256;
pub const JOINING: u8 = 0;
pub const ACTIVE: u8 = 1;
pub const DRAINING: u8 = 2;
pub const REMOVING: u8 = 3;
pub const REMOVED: u8 = 4;

pub fn allocate(next: u32, id: u32) -> (out: Option<u32>)
    ensures match out { Some(n) => id >= next && id < ID_LIMIT && n == id + 1 && n > next, None => id < next || id >= ID_LIMIT },
{
    if id < next || id >= ID_LIMIT { None } else { Some(id + 1) }
}
pub fn activate(phase: u8, ready: bool) -> (ok: bool)
    ensures ok == (phase == JOINING && ready),
{ phase == JOINING && ready }
pub fn drain(phase: u8) -> (ok: bool)
    ensures ok == (phase == ACTIVE),
{ phase == ACTIVE }
pub fn seal(phase: u8, owns_ranges: bool, migration_active: bool) -> (ok: bool)
    ensures ok == (phase == DRAINING && !owns_ranges && !migration_active),
{ phase == DRAINING && !owns_ranges && !migration_active }
pub fn cancel(phase: u8, owns_ranges: bool, migration_active: bool) -> (ok: bool)
    ensures ok == (phase == JOINING && !owns_ranges && !migration_active),
{ phase == JOINING && !owns_ranges && !migration_active }
pub fn retire(phase: u8, admission_closed: bool, pins_drained: bool,
    participants_complete: bool, coordinators_complete: bool) -> (ok: bool)
    ensures ok == (phase == REMOVING && admission_closed && pins_drained
        && participants_complete && coordinators_complete),
{ phase == REMOVING && admission_closed && pins_drained && participants_complete && coordinators_complete }
pub fn can_coordinate(phase: u8) -> (ok: bool)
    ensures ok == (phase == ACTIVE),
{ phase == ACTIVE }
pub fn can_participate(phase: u8) -> (ok: bool)
    ensures ok == (phase == ACTIVE || phase == DRAINING),
{ phase == ACTIVE || phase == DRAINING }
pub fn can_migrate(source: u8, destination: u8) -> (ok: bool)
    ensures ok == ((source == ACTIVE || source == DRAINING) && destination == ACTIVE),
{ (source == ACTIVE || source == DRAINING) && destination == ACTIVE }
pub fn accept_version(old: u64, new: u64, same: bool) -> (ok: bool)
    ensures ok == (new >= old && (new == old ==> same)),
{ new > old || (new == old && same) }
pub fn can_reconfigure(phase: u8, pending: bool, expected: u64, actual: u64) -> (ok: bool)
    ensures ok == ((phase == ACTIVE || phase == DRAINING) && !pending && expected == actual),
{ (phase == ACTIVE || phase == DRAINING) && !pending && expected == actual }
pub fn replica_complete(expected: u64, actual: u64, desired: bool) -> (ok: bool)
    ensures ok == (actual > expected && desired),
{ actual > expected && desired }
}
