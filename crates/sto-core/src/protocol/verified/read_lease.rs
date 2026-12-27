//! Decisions for immutable read handles after their originating participant ends.
//! The adapter supplies monotone time, owner binding and confirmed outcomes.
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase { Pending, Committed, Aborted }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    pub incarnation: u64,
    pub serial: u64,
    pub deadline: u64,
    pub phase: Phase,
}

pub open spec fn matches(l: Lease, incarnation: u64, serial: u64) -> bool {
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
}
pub open spec fn live_spec(l: Lease, incarnation: u64, serial: u64, now: u64) -> bool {
    matches(l, incarnation, serial) && now < l.deadline
}
pub open spec fn terminal(phase: Phase) -> bool {
    phase == Phase::Committed || phase == Phase::Aborted
}

pub fn live(l: Lease, incarnation: u64, serial: u64, now: u64) -> (yes: bool)
    ensures yes == live_spec(l, incarnation, serial, now),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
        && now < l.deadline
}

pub fn may_read(l: Lease, incarnation: u64, serial: u64, now: u64, healthy: bool) -> (yes: bool)
    ensures yes == (live_spec(l, incarnation, serial, now) && healthy && terminal(l.phase)),
{
    live(l, incarnation, serial, now) && healthy
        && matches!(l.phase, Phase::Committed | Phase::Aborted)
}

pub fn renew(l: Lease, incarnation: u64, serial: u64, now: u64,
    deadline: u64, healthy: bool) -> (out: Option<Lease>)
    ensures out is Some <==> live_spec(l, incarnation, serial, now) && healthy
                && deadline >= l.deadline && deadline > now,
        out is Some ==> out->Some_0 == (Lease { deadline, ..l }),
{
    if !live(l, incarnation, serial, now) || !healthy
        || deadline < l.deadline || deadline <= now { return None; }
    Some(Lease { deadline, ..l })
}

pub fn complete(l: Lease, incarnation: u64, serial: u64, now: u64,
    decision: Phase, confirmed: bool) -> (out: Option<Lease>)
    ensures out is Some <==> live_spec(l, incarnation, serial, now) && confirmed
                && terminal(decision) && (l.phase == Phase::Pending || l.phase == decision),
        out is Some ==> out->Some_0 == (Lease { phase: decision, ..l }),
{
    let same = matches!((l.phase, decision),
        (Phase::Pending, Phase::Pending) | (Phase::Committed, Phase::Committed)
        | (Phase::Aborted, Phase::Aborted));
    if !live(l, incarnation, serial, now) || !confirmed
        || !matches!(decision, Phase::Committed | Phase::Aborted)
        || (!matches!(l.phase, Phase::Pending) && !same) { return None; }
    Some(Lease { phase: decision, ..l })
}

/// Release may be repeated after expiry, but cannot close a different handle.
pub fn may_close(l: Lease, incarnation: u64, serial: u64) -> (yes: bool)
    ensures yes == matches(l, incarnation, serial),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && serial == l.serial
}

/// Serial numbers are never recycled within an incarnation, including after
/// an entry expires or is closed. Exhaustion refuses admission without wrap.
pub fn allocate(next: u64, count: usize, capacity: usize) -> (out: Option<u64>)
    ensures out is Some <==> next != 0 && next < u64::MAX && count < capacity,
        out is Some ==> out->Some_0 == next + 1 && out->Some_0 > next,
{
    if next == 0 || next == u64::MAX || count >= capacity { return None; }
    Some(next + 1)
}

}
