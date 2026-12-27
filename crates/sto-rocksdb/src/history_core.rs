//! HLC history selection and immutable version policy. Hlc is the field view of
//! the public 16-byte Mako timestamp, not a new wire/storage timestamp format.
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

pub fn compatible_version(present: bool, exact_payload: bool) -> (yes: bool)
    ensures yes <==> !present || exact_payload,
{ !present || exact_payload }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Install { Current, HistoryOnly, Conflict }

pub fn install(old_exists: bool, old: Hlc, new: Hlc, exact_payload: bool) -> (out: Install)
    ensures
        (out == Install::Current <==> !old_exists || !le(new, old)),
        (out == Install::Conflict <==> old_exists && new == old && !exact_payload),
        (out == Install::HistoryOnly <==> old_exists && le(new, old) && (new != old || exact_payload)),
{
    if old_exists && at_or_before(new, old) {
        if new.0 == old.0 && new.1 == old.1 && new.2 == old.2 && !exact_payload {
            Install::Conflict
        } else { Install::HistoryOnly }
    } else { Install::Current }
}

pub proof fn hlc_total_order()
    ensures vstd::relations::total_ordering(|a: Hlc, b: Hlc| le(a, b)),
{}

} // verus!
