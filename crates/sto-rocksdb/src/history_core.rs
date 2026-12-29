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
/// Generation zero means no version remains in this validation epoch.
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

/// The upper limit from an unfinished participant is strict. Origin zero is
/// reserved, except for the all-zero floor of an unpruned database.
pub fn before_vote(t: Hlc) -> (r: Hlc)
    ensures
        le(r, t),
        t.2 != 0 ==> !le(t, r),
        r.2 != 0 || r == (0u64, 0u32, 0u32),
        forall|u: Hlc| u.2 != 0 && !le(t, u) ==> le(u, r),
{
    if t.2 > 1 {
        (t.0, t.1, t.2 - 1)
    } else if t.1 > 0 {
        (t.0, t.1 - 1, u32::MAX)
    } else if t.0 > 0 {
        (t.0 - 1, u32::MAX, u32::MAX)
    } else {
        (0, 0, 0)
    }
}

pub open spec fn safe_cut(c: Hlc, pin: Option<Hlc>, vote: Option<Hlc>) -> bool {
    (pin is Some ==> le(c, pin->Some_0))
        && (vote is Some ==> !le(vote->Some_0, c))
}

/// The caller supplies the least active read time and the least time of
/// *all* saved unfinished votes, including any with a decision. None means
/// no such bound. An omitted window boundary means keep everything.
pub fn choose_cutoff(old: Hlc, window: Option<Hlc>, pin: Option<Hlc>, vote: Option<Hlc>)
    -> (out: Hlc)
    ensures
        le(old, out),
        window is None ==> out == old,
        out != old ==> window is Some && le(out, window->Some_0),
        safe_cut(old, pin, vote) && (vote is Some ==> vote->Some_0.2 != 0)
            ==> safe_cut(out, pin, vote),
        forall|u: Hlc| u.2 != 0 && window is Some && le(u, window->Some_0)
            && safe_cut(u, pin, vote) ==> le(u, out),
{
    proof { hlc_total_order(); }
    let mut next = match window { Some(t) => t, None => return old };
    if let Some(read) = pin {
        if at_or_before(read, next) { next = read; }
    }
    if let Some(locked) = vote {
        if at_or_before(locked, next) { next = before_vote(locked); }
    }
    if at_or_before(next, old) { old } else { next }
}

pub fn accept_cutoff(old: Hlc, next: Hlc, vote: Option<Hlc>) -> (ok: bool)
    ensures ok == (le(old, next) && safe_cut(next, None, vote)),
{
    at_or_before(old, next) && match vote {
        Some(t) => !at_or_before(t, next),
        None => true,
    }
}

/// Each shared entry belongs to exactly one database. Its dense local
/// receipt cannot be ahead of the shared position or the enclosing cut.
pub fn routed_receipt(owner: u64, member: u64, local: u64, shared: u64, through: u64) -> (ok: bool)
    ensures ok <==> owner != 0 && owner == member && 0 < local <= shared <= through,
{
    owner != 0 && owner == member && local != 0 && local <= shared && shared <= through
}

/// The checkpoint authenticates the earlier prefix. Check each routed
/// suffix entry against the last saved command, including settings at zero.
pub fn latest_change(saved: u64, local: u64, change: bool, same_route: bool) -> (ok: bool)
    ensures ok <==> (local == saved ==> change && same_route) && (change ==> local <= saved),
{
    if local == saved { change && same_route } else { local < saved || !change }
}

/// Complete is durable before the original worker installs the row. Check
/// the store that owns the lock, including an optional volatile accelerator.
pub fn installations_idle(backing: bool, accelerated: bool, votes: bool) -> (ok: bool)
    ensures ok <==> backing && (accelerated ==> votes),
{
    backing && (!accelerated || votes)
}

/// Only authenticated recovery of the live tip can reuse its generation.
/// Publishing a different image must discard every old accelerated row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Publication { Reuse, Direct, Rebuild }

pub fn publication(restoring: bool, same: bool, accelerated: bool) -> (p: Publication)
    ensures
        (p == Publication::Reuse <==> restoring && same),
        (p == Publication::Rebuild <==> !(restoring && same) && accelerated),
        (p == Publication::Direct <==> !(restoring && same) && !accelerated),
{
    if restoring && same { Publication::Reuse }
    else if accelerated { Publication::Rebuild }
    else { Publication::Direct }
}

pub fn readable(cut: Hlc, at: Hlc) -> (ok: bool)
    ensures ok == le(cut, at),
{ at_or_before(cut, at) }

/// Every participant must have either applied a local Complete or still
/// be able to refuse the first vote. Include proposals awaiting application.
pub open spec fn closable(cut: Hlc, at: Hlc, pending: Option<Hlc>, vote: Option<Hlc>) -> bool {
    le(cut, at) && safe_cut(at, None, pending) && safe_cut(at, None, vote)
}

pub fn can_close(cut: Hlc, at: Hlc, pending: Option<Hlc>, vote: Option<Hlc>) -> (ok: bool)
    ensures ok <==> closable(cut, at, pending, vote),
{
    accept_cutoff(cut, at, pending) && accept_cutoff(cut, at, vote)
}

/// Only the initial grant has complete history back to the shard cutoff.
/// A later grant also needs the recorded time of its successful final copy.
pub open spec fn grant_visible(generation: u64, ready: Option<Hlc>, at: Hlc) -> bool {
    generation == 0 || (ready is Some && ready->Some_0.2 != 0 && le(ready->Some_0, at))
}

pub fn grant_readable(generation: u64, ready: Option<Hlc>, at: Hlc) -> (ok: bool)
    ensures ok <==> grant_visible(generation, ready, at),
{
    generation == 0 || match ready {
        Some(time) => time.2 != 0 && at_or_before(time, at),
        None => false,
    }
}

/// After a tombstone has gone there need be no per-key time left. The
/// database floor still strictly dominates every retired key for new writes.
pub fn above_cutoff(cut: Hlc, proposed: Hlc) -> (ok: bool)
    ensures ok <==> !le(proposed, cut),
        ok ==> forall|retired: Hlc| le(retired, cut) ==> !le(proposed, retired),
{
    proof { hlc_total_order(); }
    !at_or_before(proposed, cut)
}

pub fn retired_delete(cut: Hlc, time: Hlc, deleted: bool) -> (retired: bool)
    ensures retired == (deleted && le(time, cut)),
{ deleted && at_or_before(time, cut) }

/// A collapsed suffix is meaningful only in conjunction with a retained
/// header. Do not accept arbitrary suffixes from the hidden prefix.
pub fn valid_suffix(cut: Hlc, time: Hlc, same: bool, zero: bool) -> (ok: bool)
    ensures ok == (same || (zero && le(time, cut))),
{
    same || (zero && at_or_before(time, cut))
}

/// Unsigned big-endian numeric value of physical[8], logical[4], origin[4].
pub open spec fn packed(t: Hlc) -> nat {
    (t.0 as nat) * 18446744073709551616 + (t.1 as nat) * 4294967296 + (t.2 as nat)
}

pub fn pack(t: Hlc) -> (n: u128)
    ensures
        n == packed(t),
        forall|other: Hlc| (#[trigger] le(other, t) <==> packed(other) <= n),
{
    (t.0 as u128) * 18446744073709551616u128 + (t.1 as u128) * 4294967296u128 + (t.2 as u128)
}

/// RocksDB retains all suffixes >= low plus the newest one < low.
/// The immediate *byte* successor is a native bound, not an allocated HLC.
/// MAX is terminal and is never selected as a new cutoff.
pub open spec fn native_before(t: u128, low: u128) -> bool { t < low }

pub fn native_low(cut: u128) -> (low: Option<u128>)
    ensures low is None <==> cut == u128::MAX,
        low is Some ==> low->Some_0 == cut + 1,
        low is Some ==> forall|t: u128| (#[trigger] native_before(t, low->Some_0) <==> t <= cut),
{
    if cut == u128::MAX { None } else { Some(cut + 1) }
}

} // verus!
