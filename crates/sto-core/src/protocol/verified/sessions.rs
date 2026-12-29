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

/// An ID alone names a log position, which a lost log tail can hand out
/// again. A request reaches a session only with the token saved at its open.
/// Zero is never issued and stands for a request without a token.
pub fn same_token(saved: [u64; 2], sent: [u64; 2]) -> (yes: bool)
    ensures yes == (saved[0] == sent[0] && saved[1] == sent[1]
        && !(sent[0] == 0 && sent[1] == 0)),
{
    saved[0] == sent[0] && saved[1] == sent[1] && !(sent[0] == 0 && sent[1] == 0)
}

/// Open and restore must both accept exactly the tokens that can name
/// their own session.
pub fn valid_token(token: [u64; 2]) -> (yes: bool)
    ensures yes == (token[0] != 0 || token[1] != 0),
{
    same_token(token, token)
}

/// A later result may already fill the budget before the next number
/// arrives. Only that first gap can start over budget. Retries still pass.
pub fn within_budget(stored: u64, limit: u64, retained: bool, ack: u64, n: u64) -> (yes: bool)
    ensures yes == (retained || stored < limit || n == ack + 1),
        limit > 0 && stored == 0 ==> yes,
        yes && !retained && stored >= limit ==> n == ack + 1,
{
    retained || stored < limit || (ack < n && n - ack == 1)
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

pub open spec fn fills_gap(logged: u64, sent: u64, n: u64) -> bool {
    n == (if logged < sent { sent } else { logged }) + 1
}

/// Until a pending acknowledgement reaches the log neither body may
/// run a number the other has already declared finished. This permits
/// both arrival orders when the numbers are independent. Two compatible
/// bodies cannot both claim the budget exception on the same logged prefix.
pub fn compatible(n: u64, ack: u64, other: u64, prefix: u64) -> (yes: bool)
    ensures yes == (n != other && prefix < n && ack < other),
        yes ==> forall|logged: u64| #[trigger] fills_gap(logged, ack, n) ==>
            !fills_gap(logged, prefix, other),
{
    n != other && n > prefix && other > ack
}

/// The oldest participant still holding its rows limits the prefix, even
/// after the log has applied Complete. Close and expiry cover every number.
pub fn crosses_participant(prefix: u64, first: Option<u64>) -> (yes: bool)
    ensures yes == (first is Some && first->Some_0 <= prefix),
        first is Some && !yes ==> prefix < first->Some_0,
        first is Some && prefix == u64::MAX ==> yes,
{
    match first {
        Some(number) => number <= prefix,
        None => false,
    }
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
/// or a seal occupies its number just as a committed transaction would.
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

/// Before issuing an embedded number, it must be possible to seal it
/// using just the logged prefix if Begin never reaches the journal.
pub fn sealable(logged: u64, n: u64, maximum: u32) -> (yes: bool)
    ensures
        yes == (logged < n && n - logged <= maximum),
        yes == (admission(true, true, logged, n, maximum, false) == Admission::Start),
        forall|later: u64| yes && logged <= later < n ==>
            #[trigger] admission(true, true, later, n, maximum, false) == Admission::Start,
{
    logged < n && n - logged <= maximum as u64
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

pub open spec fn abandoned(gateway: bool, s: j::State) -> bool {
    gateway && finished(s) && s.decision == Decision::Abort
}

/// The gateway server may run a request again under its number after a run
/// ended in Abort: that run published nothing and its answer was not given
/// out. A Commit always closes the number. Other clients never rerun one.
pub fn rerun(gateway: bool, s: j::State) -> (yes: bool)
    ensures yes == abandoned(gateway, s),
        yes ==> s.outcome == Decision::Abort && !s.has_rows,
{
    gateway && terminal(s) && matches!(s.decision, Decision::Abort)
}

/// A final answer without a storage registration takes a free number, or
/// the place of an abandoned gateway run. It never replaces another answer.
pub fn allow_reply(choice: Admission, abandoned: bool, control: bool) -> (yes: bool)
    ensures yes == (!control && (choice == Admission::Start || abandoned)),
{
    !control && (abandoned || matches!(choice, Admission::Start))
}

/// A client may give up its results early, but not a transaction which is
/// running or still needs a decision.
pub fn close(running: bool, unresolved: bool) -> (yes: bool)
    ensures yes == (!running && !unresolved),
{
    !(running || unresolved)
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
    /// Fixed when the session opens.
    pub gateway: bool,
    pub live: bool,
    pub ack: u64,
    pub saved: Option<j::State>,
    pub control: bool,
}

pub enum Action {
    Write(j::Command, j::PayloadMatch, u32),
    /// Begin of another gateway run, with a new transaction descriptor.
    Rerun,
    /// A gateway answer, or the seal of a number that never began.
    Reply(u32),
    Ack(u64),
    Expire(u64, u64, u64, bool, bool),
    Close(bool),
}

pub open spec fn wf(s: Slot, n: u64) -> bool {
    n > 0 && (s.saved is Some ==> s.live && s.ack < n && j::wf(s.saved->Some_0))
        && (s.control ==> s.live && s.ack < n && s.saved is None)
}

pub open spec fn occupied(s: Slot) -> bool {
    s.saved is Some || s.control
}

pub open spec fn vacant() -> j::State {
    j::State { begun: false, intent: false, has_rows: false, has_digest: false,
        decision: Decision::Pending, outcome: Decision::Pending }
}

pub open spec fn prior(s: Slot) -> j::State {
    match s.saved {
        Some(entry) => entry,
        None => vacant(),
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
        Action::Rerun => {
            s.saved is Some && abandoned(s.gateway, prior(s))
            && t == Slot { saved: Some(j::next(vacant(), j::Command::Begin)), ..s }
        },
        Action::Reply(window) => {
            (admission(true, s.live, s.ack, n, window, occupied(s)) == Admission::Start
                || (s.saved is Some && abandoned(s.gateway, prior(s))))
            && t == Slot { control: true, saved: None, ..s }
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
        Action::Close(running) => {
            s.live && !running && !(s.saved is Some && !finished(prior(s)))
            && t == Slot { saved: None, control: false, live: false, ..s }
        },
    }
}

/// The number has its final answer. An abandoned gateway run is not one.
pub open spec fn settled(s: Slot) -> bool {
    s.saved is Some && finished(prior(s)) && !abandoned(s.gateway, prior(s))
}

pub open spec fn sealed(s: Slot, n: u64) -> bool {
    !s.live || n <= s.ack || s.control || settled(s)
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
        wf(t, n), s.gateway == t.gateway, s.ack <= t.ack, !s.live ==> !t.live,
        occupied(s) && t.live && t.ack < n ==> occupied(t),
        sealed(s, n) && t.live && t.ack < n ==> s.control == t.control,
        s.saved is Some && t.saved is None ==> finished(prior(s))
            && (!t.live || n <= t.ack || (t.control && abandoned(s.gateway, prior(s)))),
        sealed(s, n) ==> sealed(t, n) && !publishes(s, a),
        publishes(s, a) ==> sealed(t, n),
        sealed(s, n) ==> forall|w: u32| #[trigger] admission(true, s.live, s.ack, n, w, occupied(s))
            != Admission::Start,
        settled(s) && t.live && t.ack < n ==> prior(s) == prior(t),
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
        slots[first].gateway == slots[end].gateway,
        slots[first].ack <= slots[end].ack, !slots[first].live ==> !slots[end].live,
        occupied(slots[first]) && !occupied(slots[end]) ==>
            !slots[end].live || n <= slots[end].ack,
        sealed(slots[first], n) && slots[end].live && slots[end].ack < n ==>
            slots[first].control == slots[end].control,
        sealed(slots[first], n) ==> sealed(slots[end], n),
        settled(slots[first]) && slots[end].live && slots[end].ack < n ==>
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
