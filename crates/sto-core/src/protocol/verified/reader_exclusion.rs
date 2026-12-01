//! Admission decisions for scoped readers and pending/granted exclusion.
//! Native owners supply authority, reserved-writer and physical-release facts.
use super::write_reservation::Phase;
use vstd::prelude::*;

verus! {

pub fn may_capture(ready: bool, healthy: bool, blocked: bool) -> (yes: bool)
    ensures yes == (ready && healthy && !blocked),
{
    ready && healthy && !blocked
}

/// Both pending and granted gates exclude new foreign readers. An existing
/// read owner keeps its claim until its operations finish or are fenced.
pub fn blocks_new_reader(overlap: bool, same_origin: bool) -> (yes: bool)
    ensures yes == (overlap && !same_origin),
{
    overlap && !same_origin
}

pub fn is_foreign_reader(overlap: bool, same_origin: bool, owned_source: bool) -> (yes: bool)
    ensures yes == (overlap && !same_origin && !owned_source),
{
    overlap && !same_origin && !owned_source
}

/// Alias zero is the original transaction's capture authority. A writer may
/// exempt that authority and its own alias, but not a sibling alias.
pub fn is_foreign_alias_reader(overlap: bool, same_origin: bool,
    reader_alias: u64, writer_alias: u64, owned_source: bool) -> (yes: bool)
    ensures yes == (overlap && !owned_source
        && !(same_origin && (reader_alias == 0 || reader_alias == writer_alias))),
{
    overlap && !owned_source
        && !(same_origin && (reader_alias == 0 || reader_alias == writer_alias))
}

/// A new alias cannot borrow another alias's exclusion, even in the same
/// original transaction. Re-entry of an existing reader is checked separately.
pub fn blocks_new_alias_reader(overlap: bool, same_origin: bool,
    reader_alias: u64, writer_alias: u64) -> (yes: bool)
    ensures yes == (overlap && !(same_origin && reader_alias == writer_alias)),
{
    overlap && !(same_origin && reader_alias == writer_alias)
}

pub fn may_exempt(ready: bool, healthy: bool, exact_source: bool, completed: bool) -> (yes: bool)
    ensures yes == (ready && healthy && exact_source && completed),
{
    ready && healthy && exact_source && completed
}

pub fn may_request(ready: bool, healthy: bool, reserved: bool, competing_gate: bool) -> (yes: bool)
    ensures yes == (ready && healthy && reserved && !competing_gate),
{
    ready && healthy && reserved && !competing_gate
}

pub fn may_grant(phase: Phase, healthy: bool, reserved: bool, foreign_readers: usize) -> (yes: bool)
    ensures yes == (phase == Phase::Active && healthy && reserved && foreign_readers == 0),
{
    matches!(phase, Phase::Active) && healthy && reserved && foreign_readers == 0
}

pub fn may_prepare(phase: Phase, granted: bool, healthy: bool, reserved: bool) -> (yes: bool)
    ensures yes == (phase == Phase::Active && granted && healthy && reserved),
{
    matches!(phase, Phase::Active) && granted && healthy && reserved
}

/// Reader release confirms that no borrower can still return data. Gate
/// release confirms the original writer's physical terminal completion.
pub fn may_release(exact_owner: bool, physically_finished: bool) -> (yes: bool)
    ensures yes == (exact_owner && physically_finished),
{
    exact_owner && physically_finished
}

}
