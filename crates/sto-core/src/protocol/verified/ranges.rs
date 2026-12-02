//! Migration exclusion decisions. Coordinates and canonical identities are
//! compared by the range adapter; epoch counts are owned by verified::epochs.
use vstd::prelude::*;

verus! {

pub open spec fn access(epoch: u64, cut: u64, overlaps: bool) -> bool {
    !overlaps || epoch <= cut
}

pub fn ordinary_access(epoch: u64, cut: u64, overlaps: bool) -> (allowed: bool)
    ensures allowed == access(epoch, cut, overlaps),
        overlaps && allowed ==> epoch <= cut,
{ !overlaps || epoch <= cut }

pub fn current(guard: u64, incarnation: u64) -> (yes: bool)
    ensures yes <==> guard == incarnation && incarnation > 0,
{ guard == incarnation && incarnation > 0 }

pub fn enter_io(io: &mut bool, drained: bool) -> (entered: bool)
    ensures entered <==> !*old(io) && drained,
        *final(io) == (*old(io) || entered),
        !entered ==> *final(io) == *old(io),
{
    if *io || !drained { return false; }
    *io = true;
    true
}

pub fn exit_io(io: &mut bool) -> (exited: bool)
    ensures exited == *old(io), !*final(io),
{
    let exited = *io;
    *io = false;
    exited
}

pub fn finishable(io: bool) -> (yes: bool)
    ensures yes == !io,
{ !io }

pub fn reset(incarnation: u64, live_io: bool) -> (next: Option<u64>)
    ensures next is Some <==> 0 < incarnation < u64::MAX && !live_io,
        next is Some ==> next->Some_0 == incarnation + 1 && next->Some_0 > incarnation,
        live_io ==> next is None,
{
    if incarnation == 0 || incarnation == u64::MAX || live_io { None }
    else { Some(incarnation + 1) }
}

pub proof fn drained_live_pin_cannot_access(pins: Map<u64, usize>, cut: u64, epoch: u64)
    requires pins.contains_key(epoch),
        forall|e: u64| #[trigger] pins.contains_key(e) ==> e > cut,
    ensures !access(epoch, cut, true),
{}

pub proof fn new_admission_preserves_drain(
    before: Map<u64, usize>, after: Map<u64, usize>, current: u64, cut: u64, count: usize)
    requires current > cut, after == before.insert(current, count),
        forall|e: u64| #[trigger] before.contains_key(e) ==> e > cut,
    ensures forall|e: u64| #[trigger] after.contains_key(e) ==> e > cut,
{}

pub proof fn release_preserves_drain(
    before: Map<u64, usize>, after: Map<u64, usize>, cut: u64)
    requires after.dom().subset_of(before.dom()),
        forall|e: u64| #[trigger] before.contains_key(e) ==> e > cut,
    ensures forall|e: u64| #[trigger] after.contains_key(e) ==> e > cut,
{}

} // verus!
