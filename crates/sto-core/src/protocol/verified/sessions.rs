//! Executable retention rules for one database. The log orders session opens,
//! acknowledgements and expirations alongside the normal journal commands.
//! A proof below follows one arbitrary (session, number) through that history.
use super::{admission as stream, journal as j, two_phase::Decision};
use vstd::prelude::*;

verus! {

pub fn allocate(high: u64, proposed: u64, active: usize, limit: u32) -> (yes: bool)
    ensures yes == (high < proposed && active < limit),
{
    high < proposed && active < limit as usize
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission { Unissued, Expired, Old, Busy, Start, Retry }

/// Number zero denotes a legacy claim. For a changed number, supply a
/// nonmatching nonce to the ordinary claim policy, preserving the old lease
/// for its collision check. A valid session nonce is never zero.
pub fn claim_attempt(phase: stream::Phase, binding: Option<(u64, u64)>, previous: u64,
                     nonce: u64, number: u64, fresh: u64) -> (out: stream::Claim)
    ensures
        out == stream::Claim::New <==> nonce != 0 && fresh != 0
            && phase != stream::Phase::Unknown && !stream::active_spec(phase)
            && match binding {
                None => true,
                Some((current, lease)) => (nonce != current || previous != number) && fresh != lease,
            },
        out is Existing ==> previous == number && binding == Some((nonce,out->Existing_0)),
        nonce != 0 && fresh != 0 && binding is Some && binding->Some_0.0 == nonce
            && previous == number ==> out == stream::Claim::Existing(binding->Some_0.1),
{
    let compared = match binding {
        Some((_, lease)) if previous != number => Some((0u64, lease)),
        _ => binding,
    };
    stream::claim(phase, compared, nonce, fresh)
}

pub fn on_lease(bound: u64, attempt: u64) -> (yes: bool)
    ensures yes == (bound == 0 || bound == attempt),
{
    bound == 0 || bound == attempt
}

/// Until a pending acknowledgement reaches the log neither body may
/// run a number the other has already declared finished. This permits
/// both arrival orders when the numbers are independent.
pub fn compatible(n: u64, ack: u64, other: u64, prefix: u64) -> (yes: bool)
    ensures yes == (n != other && prefix < n && ack < other),
{
    n != other && n > prefix && other > ack
}

/// An execution packet belongs to an admitted live body. Once Begin has
/// registered the frozen descriptor only the journal protocol can progress.
pub fn execute_body(pinned: bool, registered: bool, control: bool) -> (yes: bool)
    ensures yes == (pinned && !registered && !control),
{
    pinned && !(registered || control)
}

pub open spec fn writable(choice: Admission, begin: bool, control: bool) -> bool {
    !control && (choice == Admission::Retry || (choice == Admission::Start && begin))
}

/// The first durable operation is Begin. A saved non-storage gateway reply
/// occupies its number just as a committed transaction would.
pub fn allow_record(choice: Admission, begin: bool, control: bool) -> (yes: bool)
    ensures yes == writable(choice, begin, control),
{
    !control && (matches!(choice, Admission::Retry)
        || (matches!(choice, Admission::Start) && begin))
}

pub open spec fn admission(issued: bool, live: bool, ack: u64, n: u64, window: u32,
                           retained: bool) -> Admission {
    if !issued || n == 0 { Admission::Unissued }
    else if !live { Admission::Expired }
    else if n <= ack { Admission::Old }
    else if retained { Admission::Retry }
    else if n - ack > window { Admission::Busy }
    else { Admission::Start }
}

/// A lowered window never stops completion of an already admitted number.
pub fn admit(issued: bool, live: bool, ack: u64, n: u64, window: u32,
             retained: bool) -> (out: Admission)
    ensures out == admission(issued, live, ack, n, window, retained),
        out == Admission::Start ==> live && issued && ack < n && n - ack <= window && !retained,
        retained ==> out != Admission::Start,
{
    if !issued || n == 0 { Admission::Unissued }
    else if !live { Admission::Expired }
    else if n <= ack { Admission::Old }
    else if retained { Admission::Retry }
    else if n - ack > window as u64 { Admission::Busy }
    else { Admission::Start }
}

/// A gap is legal (the client can seal unused numbers). A registered or
/// running attempt is never implicitly cancelled by a prefix advancement.
pub fn advance(ack: u64, sent: u64, crosses_unfinished: bool) -> (out: Option<u64>)
    ensures
        out is Some <==> sent <= ack || !crosses_unfinished,
        out is Some ==> out->Some_0 == if ack < sent { sent } else { ack },
        out is Some ==> ack <= out->Some_0 && sent <= out->Some_0,
{
    if sent <= ack { Some(ack) }
    else if crosses_unfinished { None }
    else { Some(sent) }
}

pub open spec fn due(now: u64, last: u64, idle: u64, current: bool, running: bool,
                     unresolved: bool) -> bool {
    current && !running && !unresolved && last <= now && now - last >= idle
}

pub fn expire(now: u64, last: u64, idle: u64, current: bool, running: bool,
              unresolved: bool) -> (yes: bool)
    ensures yes == due(now, last, idle, current, running, unresolved),
        yes ==> current && !running && !unresolved,
{
    current && !running && !unresolved && last <= now && now - last >= idle
}

pub open spec fn finished(s: j::State) -> bool {
    j::wf(s) && s.decision != Decision::Pending && s.outcome == s.decision
}

pub fn terminal(s: j::State) -> (yes: bool)
    ensures yes == finished(s), yes ==> !s.has_rows,
{
    j::valid(s) && !matches!(s.decision, Decision::Pending)
        && super::two_phase::same_decision(s.outcome, s.decision)
}

pub open spec fn deletable(s: j::State, n: u64, ack: u64, expired: bool) -> bool {
    finished(s) && (expired || n <= ack)
}

/// A control reply is already terminal by construction.
pub fn discard_reply(n: u64, ack: u64, expired: bool) -> (yes: bool)
    ensures yes == (expired || n <= ack),
{
    expired || ack >= n
}

/// The same decision covers the result, its number index, and any receipt.
pub fn discard(s: j::State, n: u64, ack: u64, expired: bool) -> (yes: bool)
    ensures yes == deletable(s, n, ack, expired),
        yes ==> (expired || n <= ack) && !s.has_rows && s.outcome != Decision::Pending,
{
    terminal(s) && discard_reply(n, ack, expired)
}

// Project a history after issuing this session onto any one number. A step
// for another number can advance the prefix or leave this projection alone.
// An expired ID cannot be allocated again (allocate requires a larger ID).
pub struct Slot {
    pub live: bool,
    pub ack: u64,
    pub saved: Option<j::State>,
    pub control: bool,
}

pub enum Action {
    Write(j::Command, j::PayloadMatch, u32),
    Reply(u32),
    Ack(u64),
    Expire(u64, u64, u64, bool, bool),
}

pub open spec fn wf(s: Slot, n: u64) -> bool {
    n > 0 && (s.saved is Some ==> s.live && s.ack < n && j::wf(s.saved->Some_0))
        && (s.control ==> s.live && s.ack < n && s.saved is None)
}

pub open spec fn occupied(s: Slot) -> bool {
    s.saved is Some || s.control
}

pub open spec fn prior(s: Slot) -> j::State {
    match s.saved {
        Some(entry) => entry,
        None => j::State { begun: false, intent: false, has_rows: false, has_digest: false,
            decision: Decision::Pending, outcome: Decision::Pending },
    }
}

pub open spec fn legal(s: Slot, a: Action, t: Slot, n: u64) -> bool {
    wf(s, n) && match a {
        Action::Write(command, comparison, window) => {
            let choice = admission(true, s.live, s.ack, n, window, occupied(s));
            writable(choice, command == j::Command::Begin, s.control)
            && j::enabled(prior(s), command, true, comparison)
            && t == Slot { saved: Some(j::next(prior(s), command)), ..s }
        },
        Action::Reply(window) => {
            admission(true, s.live, s.ack, n, window, occupied(s)) == Admission::Start
            && t == Slot { control: true, ..s }
        },
        Action::Ack(sent) => {
            let ack = if s.ack < sent { sent } else { s.ack };
            let remove = s.saved is Some && deletable(prior(s), n, ack, false);
            (s.saved is Some && n <= ack ==> finished(prior(s)))
            && t == Slot { ack, saved: if remove { None } else { s.saved },
                control: s.control && n > ack, ..s }
        },
        Action::Expire(now, last, idle, current, running) => {
            due(now, last, idle, current, running, s.saved is Some && !finished(prior(s)))
            && t == Slot { saved: None, control: false, live: false, ..s }
        },
    }
}

pub open spec fn sealed(s: Slot, n: u64) -> bool {
    !s.live || n <= s.ack || s.control || (s.saved is Some && finished(prior(s)))
}

pub open spec fn publishes(s: Slot, a: Action) -> bool {
    match a {
        Action::Write(c, _, _) => j::emits(prior(s), c),
        _ => false,
    }
}

pub proof fn retention_step(s: Slot, a: Action, t: Slot, n: u64)
    requires legal(s, a, t, n),
    ensures
        wf(t, n), s.ack <= t.ack, !s.live ==> !t.live,
        occupied(s) && t.live && t.ack < n ==> occupied(t) && s.control == t.control,
        s.saved is Some && t.saved is None ==> finished(prior(s)) && (!t.live || n <= t.ack),
        sealed(s, n) ==> sealed(t, n) && !publishes(s, a),
        publishes(s, a) ==> sealed(t, n),
        sealed(s, n) ==> forall|w: u32| #[trigger] admission(true, s.live, s.ack, n, w, occupied(s))
            != Admission::Start,
        finished(prior(s)) && t.live && t.ack < n ==> prior(s) == prior(t),
{
    if let Action::Write(command, comparison, _) = a {
        j::preserves_terminal(prior(s), command, true, comparison);
    }
}

pub open spec fn history(slots: Seq<Slot>, actions: Seq<Action>, n: u64) -> bool {
    slots.len() == actions.len() + 1 && wf(slots[0], n)
    && forall|i: int| 0 <= i < actions.len() ==>
        legal(#[trigger] slots[i], actions[i], slots[i+1], n)
}

pub proof fn retention_history(slots: Seq<Slot>, actions: Seq<Action>, n: u64, first: int, end: int)
    requires history(slots, actions, n), 0 <= first < end <= actions.len(),
    ensures
        slots[first].ack <= slots[end].ack, !slots[first].live ==> !slots[end].live,
        occupied(slots[first]) && !occupied(slots[end]) ==>
            !slots[end].live || n <= slots[end].ack,
        occupied(slots[first]) && slots[end].live && slots[end].ack < n ==>
            slots[first].control == slots[end].control,
        sealed(slots[first], n) ==> sealed(slots[end], n),
        finished(prior(slots[first])) && slots[end].live && slots[end].ack < n ==>
            prior(slots[end]) == prior(slots[first]),
    decreases end - first,
{
    if first + 1 < end {
        retention_history(slots, actions, n, first, end - 1);
    }
    retention_step(slots[end-1], actions[end-1], slots[end], n);
}

pub proof fn once_even_after_deletion(slots: Seq<Slot>, actions: Seq<Action>, n: u64,
                                      first: int, later: int)
    requires history(slots, actions, n), 0 <= first < later < actions.len(),
        publishes(slots[first], actions[first]) || sealed(slots[first], n),
    ensures !publishes(slots[later], actions[later]),
        forall|w: u32| #[trigger] admission(true, slots[later].live, slots[later].ack, n, w,
            occupied(slots[later])) != Admission::Start,
{
    retention_step(slots[first], actions[first], slots[first+1], n);
    if first + 1 < later {
        retention_history(slots, actions, n, first+1, later);
    }
    retention_step(slots[later], actions[later], slots[later+1], n);
}

} // verus!
