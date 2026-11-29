//! Scope and lifetime decisions for distributed writer reservations. The
//! adapter supplies original identity, authority and physical completion facts.
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode { Shared, Reserved }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase { Active, Prepared, Uncertain }

/// A promotion is reversible only until its owner confirms it. Repetition
/// remembers the previous result, while a new promotion uses a fresh serial.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Promotion { None, Pending, Confirmed, Reverted }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    pub incarnation: u64,
    pub serial: u64,
    pub deadline: u64,
    pub phase: Phase,
}

pub open spec fn prefix_spec(prefix: Seq<u8>, key: Seq<u8>) -> bool {
    prefix.len() <= key.len()
        && forall|i: int| 0 <= i < prefix.len() ==> prefix[i] == key[i]
}

pub fn is_prefix(prefix: &[u8], key: &[u8]) -> (yes: bool)
    ensures yes == prefix_spec(prefix@, key@),
{
    if prefix.len() > key.len() { return false; }
    let mut i = 0usize;
    while i < prefix.len()
        invariant i <= prefix.len() <= key.len(),
            forall|j: int| 0 <= j < i ==> prefix[j] == key[j],
        decreases prefix.len() - i,
    {
        if prefix[i] != key[i] { return false; }
        i += 1;
    }
    true
}

pub fn overlaps(left_table: u64, left: &[u8], right_table: u64, right: &[u8]) -> (yes: bool)
    ensures yes == (left_table == right_table
        && (prefix_spec(left@, right@) || prefix_spec(right@, left@))),
{
    left_table == right_table && (is_prefix(left, right) || is_prefix(right, left))
}

pub fn compatible(left: Mode, right: Mode, same_origin: bool, scopes_overlap: bool) -> (yes: bool)
    ensures yes == (same_origin || !scopes_overlap
        || (left == Mode::Shared && right == Mode::Shared)),
{
    same_origin || !scopes_overlap || matches!((left, right), (Mode::Shared, Mode::Shared))
}

/// Repetition cannot downgrade an existing exclusive writer reservation.
pub fn stronger(current: Mode, requested: Mode) -> (out: Mode)
    ensures out == Mode::Reserved <==> current == Mode::Reserved || requested == Mode::Reserved,
{
    if matches!(current, Mode::Reserved) || matches!(requested, Mode::Reserved) {
        Mode::Reserved
    } else { Mode::Shared }
}

pub open spec fn matches(l: Lease, incarnation: u64, serial: u64) -> bool {
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
}

pub fn may_change(l: Lease, incarnation: u64, serial: u64, now: u64, healthy: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
        && healthy && matches!(l.phase, Phase::Active) && now < l.deadline
}

pub fn may_promote(l: Lease, incarnation: u64, serial: u64, mode: Mode,
    promotion: Promotion, now: u64, healthy: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline
        && ((mode == Mode::Shared && (promotion == Promotion::None || promotion == Promotion::Reverted))
            || (mode == Mode::Reserved && promotion == Promotion::Pending))),
{
    let live = may_change(l, incarnation, serial, now, healthy);
    live && matches!((mode, promotion),
        (Mode::Shared, Promotion::None | Promotion::Reverted) | (Mode::Reserved, Promotion::Pending))
}

pub fn may_confirm_promotion(l: Lease, incarnation: u64, serial: u64, mode: Mode,
    promotion: Promotion, now: u64, healthy: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline && mode == Mode::Reserved
        && (promotion == Promotion::Pending || promotion == Promotion::Confirmed)),
{
    may_change(l, incarnation, serial, now, healthy) && matches!(mode, Mode::Reserved)
        && matches!(promotion, Promotion::Pending | Promotion::Confirmed)
}

pub fn may_revert_promotion(l: Lease, incarnation: u64, serial: u64, mode: Mode,
    promotion: Promotion, now: u64, healthy: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline
        && ((mode == Mode::Reserved && promotion == Promotion::Pending)
            || (mode == Mode::Shared && promotion == Promotion::Reverted))),
{
    may_change(l, incarnation, serial, now, healthy)
        && matches!((mode, promotion),
            (Mode::Reserved, Promotion::Pending) | (Mode::Shared, Promotion::Reverted))
}

pub fn promotion_is_final(promotion: Promotion) -> (yes: bool)
    ensures yes == (promotion != Promotion::Pending),
{
    !matches!(promotion, Promotion::Pending)
}

pub fn prepare(l: Lease, incarnation: u64, serial: u64, now: u64, healthy: bool) -> (out: Option<Lease>)
    ensures out is Some <==> matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline,
        out is Some ==> out->Some_0 == (Lease { phase: Phase::Prepared, ..l }),
{
    if !may_change(l, incarnation, serial, now, healthy) { return None; }
    Some(Lease { phase: Phase::Prepared, ..l })
}

pub fn renew(l: Lease, incarnation: u64, serial: u64, now: u64, deadline: u64,
    healthy: bool) -> (out: Option<Lease>)
    ensures out is Some <==> matches(l, incarnation, serial) && healthy
        && l.phase == Phase::Active && now < l.deadline
        && deadline >= l.deadline && deadline > now,
        out is Some ==> out->Some_0 == (Lease { deadline, ..l }),
{
    if !may_change(l, incarnation, serial, now, healthy)
        || deadline < l.deadline || deadline <= now { return None; }
    Some(Lease { deadline, ..l })
}

/// An unknown prepare or installation freezes lifetime until exact resolution.
pub fn uncertain(l: Lease, incarnation: u64, serial: u64) -> (out: Option<Lease>)
    ensures out is Some <==> matches(l, incarnation, serial),
        out is Some ==> out->Some_0 == (Lease { phase: Phase::Uncertain, ..l }),
{
    if incarnation == 0 || serial == 0 || l.incarnation != incarnation || l.serial != serial {
        return None;
    }
    Some(Lease { phase: Phase::Uncertain, ..l })
}

/// Time alone never releases a claim. The participant must first be cancelled
/// and fenced, and a prepared or uncertain claim requires physical resolution.
pub fn may_expire(l: Lease, incarnation: u64, serial: u64, now: u64,
    participant_cancelled: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && l.phase == Phase::Active
        && now >= l.deadline && participant_cancelled),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
        && matches!(l.phase, Phase::Active) && now >= l.deadline && participant_cancelled
}

pub fn may_finish(l: Lease, incarnation: u64, serial: u64, physically_confirmed: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && physically_confirmed),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
        && physically_confirmed
}

/// Undo a refused admission before any private effect. The adapter must check
/// that admission has not already been exposed to its caller.
pub fn may_cancel(l: Lease, incarnation: u64, serial: u64, before_effects: bool) -> (yes: bool)
    ensures yes == (matches(l, incarnation, serial) && l.phase == Phase::Active && before_effects),
{
    incarnation != 0 && serial != 0 && l.incarnation == incarnation && l.serial == serial
        && matches!(l.phase, Phase::Active) && before_effects
}

}
