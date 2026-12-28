//! Policy shared by locked admission and immutable row installation. Hlc is
//! the field view of Mako's 16-byte timestamp. The term belongs to the payload.
use vstd::prelude::*;

verus! {

pub type Hlc = (u64, u32, u32);

pub open spec fn le(a: Hlc, b: Hlc) -> bool {
    a.0 < b.0 || (a.0 == b.0 && (a.1 < b.1 || (a.1 == b.1 && a.2 <= b.2)))
}

pub fn at_or_before(a: Hlc, b: Hlc) -> (yes: bool)
    ensures yes == le(a, b),
{
    a.0 < b.0 || (a.0 == b.0 && (a.1 < b.1 || (a.1 == b.1 && a.2 <= b.2)))
}

pub fn next_generation(current: u64) -> (out: Option<u64>)
    ensures
        out is None <==> current == u64::MAX,
        out is Some ==> out->Some_0 == current + 1,
{
    if current == u64::MAX { None } else { Some(current + 1) }
}

/// The observed generation and HLC come from one row, including a deletion.
/// Generation zero means no version has ever been published for this key.
pub open spec fn admissible(locked: bool, current: u64, observed: u64, old: Hlc, new: Hlc) -> bool {
    locked && current == observed && current < u64::MAX && !le(new, old)
}

pub fn can_vote(locked: bool, current: u64, observed: u64, old: Hlc, new: Hlc) -> (yes: bool)
    ensures yes == admissible(locked, current, observed, old, new),
{
    locked && current == observed && current != u64::MAX && !at_or_before(new, old)
}

pub fn compatible_version(present: bool, exact_payload: bool) -> (yes: bool)
    ensures yes <==> !present || exact_payload,
{ !present || exact_payload }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Install { Current, Repeat, Stale, Conflict }

/// An older command is a repeat only with evidence of that exact version.
/// For equal HLCs the head itself is that evidence. A new log position
/// cannot claim to replay a row. Its command must already have been deduplicated.
pub fn install(old_exists: bool, old: Hlc, new: Hlc, historical_match: bool,
    exact_payload: bool, replay: bool) -> (out: Install)
    ensures
        (out == Install::Current <==> !old_exists || !le(new, old)),
        (out == Install::Conflict <==> old_exists && le(new, old)
            && (new == old || historical_match) && !exact_payload),
        (out == Install::Repeat <==> old_exists && le(new, old)
            && (new == old || historical_match) && exact_payload && replay),
        (out == Install::Stale <==> old_exists && le(new, old)
            && ((new != old && !historical_match) || (exact_payload && !replay))),
{
    if old_exists && at_or_before(new, old) {
        let present = (new.0 == old.0 && new.1 == old.1 && new.2 == old.2) || historical_match;
        if !compatible_version(present, exact_payload) {
            Install::Conflict
        } else if present && replay { Install::Repeat } else { Install::Stale }
    } else { Install::Current }
}

pub proof fn hlc_total_order()
    ensures vstd::relations::total_ordering(|a: Hlc, b: Hlc| le(a, b)),
{}

} // verus!
