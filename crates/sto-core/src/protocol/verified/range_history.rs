//! History composition for one fixed logical range. Non-overlapping accesses
//! are independent. Epochs and range decisions are canonical executable code;
//! the host supplies affine pin ownership, mutex serialization, exact range/
//! identity comparison and the controller's terminal-publication/cleanup facts.
//! Reset additionally requires closed admission and settled old physical work.
use vstd::prelude::*;
use super::two_phase::{Phase, Decision};

verus! {

pub struct Pin {
    pub epoch: u64,
    pub holding: bool,
    pub phase: Phase,
}

pub struct State {
    pub current: u64,
    pub incarnation: u64,
    pub generation: u64,
    pub active: bool,
    pub cut: u64,
    pub io: bool,
    pub pins: Map<u64, Pin>,
}

pub enum Event {
    Admit { id: u64 },
    Access { id: u64 },
    Prepare { id: u64 },
    Resolve { id: u64, decision: Decision, confirmed: bool, applied: bool },
    ReleasePin { id: u64 },
    Acquire { generation: u64 },
    EnterIo { incarnation: u64, generation: u64 },
    ExitIo { incarnation: u64, generation: u64 },
    Finish { incarnation: u64, generation: u64, published: bool, cleaned: bool },
    Reset { closed: bool, settled: bool },
    DropGuard,
}

pub open spec fn inv(s: State) -> bool {
    &&& s.current > 0 && s.incarnation > 0
    &&& (s.active ==> 0 < s.cut < s.current && s.generation > 0)
    &&& (s.io ==> s.active)
    &&& forall|id: u64| #[trigger] s.pins.contains_key(id) ==> {
        &&& 0 < s.pins[id].epoch <= s.current
        &&& (s.active && s.pins[id].holding ==> s.pins[id].epoch <= s.cut)
        &&& (s.io ==> s.pins[id].epoch > s.cut)
    }
}

pub open spec fn initial(s: State) -> bool {
    s.current == 1 && s.incarnation == 1 && s.generation == 0
    && !s.active && s.cut == 0 && !s.io && s.pins == Map::<u64, Pin>::empty()
}

pub open spec fn guard(s: State, incarnation: u64, generation: u64) -> bool {
    s.active && s.incarnation == incarnation && s.generation == generation
}

pub open spec fn drained(s: State) -> bool {
    forall|id: u64| #[trigger] s.pins.contains_key(id) ==> s.pins[id].epoch > s.cut
}

pub open spec fn next(s: State, event: Event) -> Option<State> {
    match event {
        Event::Admit { id } => if s.pins.contains_key(id) { None } else {
            Some(State { pins: s.pins.insert(id, Pin { epoch: s.current,
                holding: false, phase: Phase::Executing }), ..s })
        },
        Event::Access { id } => if s.pins.contains_key(id)
            && (!s.active || super::ranges::access(s.pins[id].epoch, s.cut, true)) {
            Some(State { pins: s.pins.insert(id, Pin { holding: true, ..s.pins[id] }), ..s })
        } else { None },
        Event::Prepare { id } => if s.pins.contains_key(id)
            && s.pins[id].phase != Phase::Committed && s.pins[id].phase != Phase::Aborted {
            Some(State { pins: s.pins.insert(id, Pin { phase: Phase::Prepared, ..s.pins[id] }), ..s })
        } else { None },
        Event::Resolve { id, decision, confirmed, applied } => if s.pins.contains_key(id) {
            Some(State { pins: s.pins.insert(id, Pin {
                phase: super::two_phase::finish_result(s.pins[id].phase, decision, confirmed, applied),
                ..s.pins[id] }), ..s })
        } else { None },
        Event::ReleasePin { id } => if s.pins.contains_key(id)
            && (s.pins[id].phase == Phase::Committed || s.pins[id].phase == Phase::Aborted) {
            Some(State { pins: s.pins.remove(id), ..s })
        } else { None },
        Event::Acquire { generation } => if !s.active && !s.io && generation > s.generation
            && s.current < u64::MAX {
            Some(State { current: (s.current + 1) as u64, cut: s.current,
                generation, active: true, ..s })
        } else { None },
        Event::EnterIo { incarnation, generation } => if guard(s, incarnation, generation)
            && !s.io && drained(s) {
            Some(State { io: true, ..s })
        } else { None },
        Event::ExitIo { incarnation, generation } => if guard(s, incarnation, generation) && s.io {
            Some(State { io: false, ..s })
        } else { None },
        Event::Finish { incarnation, generation, published, cleaned } =>
            if guard(s, incarnation, generation) && !s.io && published && cleaned {
                Some(State { active: false, ..s })
            } else { None },
        Event::Reset { closed, settled } => if !s.io && closed && settled && s.incarnation < u64::MAX {
            Some(State { incarnation: (s.incarnation + 1) as u64, active: false,
                generation: 0, cut: 0, ..s })
        } else { None },
        Event::DropGuard => Some(s),
    }
}

pub proof fn initial_invariant(s: State)
    requires initial(s),
    ensures inv(s),
{}

pub proof fn preserves_invariant(s: State, event: Event)
    requires inv(s), next(s, event) is Some,
    ensures inv(next(s, event)->Some_0),
{
    let after = next(s, event)->Some_0;
    match event {
        Event::Admit { id } | Event::Access { id } | Event::Prepare { id }
            | Event::Resolve { id, .. } | Event::ReleasePin { id } => {
            assert forall|p: u64| #[trigger] after.pins.contains_key(p) implies {
                &&& 0 < after.pins[p].epoch <= after.current
                &&& (after.active && after.pins[p].holding ==> after.pins[p].epoch <= after.cut)
                &&& (after.io ==> after.pins[p].epoch > after.cut)
            } by {
                if p != id { assert(s.pins.contains_key(p)); }
            }
        },
        Event::Acquire { .. } => {
            assert forall|p: u64| #[trigger] after.pins.contains_key(p) implies {
                &&& 0 < after.pins[p].epoch <= after.current
                &&& (after.active && after.pins[p].holding ==> after.pins[p].epoch <= after.cut)
                &&& (after.io ==> after.pins[p].epoch > after.cut)
            } by { assert(s.pins.contains_key(p)); }
        },
        Event::EnterIo { .. } => {
            assert forall|p: u64| #[trigger] after.pins.contains_key(p) implies {
                &&& 0 < after.pins[p].epoch <= after.current
                &&& (after.active && after.pins[p].holding ==> after.pins[p].epoch <= after.cut)
                &&& (after.io ==> after.pins[p].epoch > after.cut)
            } by { assert(s.pins.contains_key(p)); }
        },
        _ => {},
    }
}

pub open spec fn history(states: Seq<State>, events: Seq<Event>) -> bool {
    states.len() == events.len() + 1 && initial(states[0])
    && forall|i: int| 0 <= i < events.len() ==>
        next(#[trigger] states[i], events[i]) == Some(states[i + 1])
}

pub proof fn history_invariant(states: Seq<State>, events: Seq<Event>, at: int)
    requires history(states, events), 0 <= at < states.len(),
    ensures inv(states[at]),
    decreases at,
{
    if at == 0 { initial_invariant(states[at]); }
    else {
        history_invariant(states, events, at - 1);
        preserves_invariant(states[at - 1], events[at - 1]);
    }
}

pub proof fn migration_io_excludes_transaction_holds(states: Seq<State>, events: Seq<Event>, at: int)
    requires history(states, events), 0 <= at < states.len(), states[at].io,
    ensures forall|p: u64| #[trigger] states[at].pins.contains_key(p) ==> !states[at].pins[p].holding,
{
    history_invariant(states, events, at);
}

/// The affine host maps every live transaction pin to an epoch counter. The
/// verified Epochs::drained query supplies the second premise. This direction
/// only needs coverage: extra pins may delay migration but cannot weaken safety.
pub proof fn epoch_query_establishes_range_drain(s: State, counters: Map<u64, usize>)
    requires
        forall|id: u64| #[trigger] s.pins.contains_key(id) ==>
            counters.contains_key(s.pins[id].epoch),
        forall|epoch: u64| #[trigger] counters.contains_key(epoch) ==> epoch > s.cut,
    ensures drained(s),
{
    assert forall|id: u64| #[trigger] s.pins.contains_key(id) implies s.pins[id].epoch > s.cut by {
        super::epochs::drained_excludes_earlier_pins(counters, s.cut, s.pins[id].epoch);
    }
}

pub proof fn uncertainty_retains_pin(s: State, id: u64, decision: Decision, confirmed: bool, applied: bool)
    requires inv(s), s.pins.contains_key(id), !confirmed || !applied,
    ensures next(s, Event::Resolve { id, decision, confirmed, applied }) is Some,
        next(s, Event::Resolve { id, decision, confirmed, applied })->Some_0.pins == s.pins,
{
    assert(s.pins.insert(id, Pin { phase: super::two_phase::finish_result(
        s.pins[id].phase, decision, confirmed, applied), ..s.pins[id] }) =~= s.pins);
}

pub proof fn prepared_pin_cannot_be_released(s: State, id: u64)
    requires s.pins.contains_key(id), s.pins[id].phase == Phase::Preparing || s.pins[id].phase == Phase::Prepared,
    ensures next(s, Event::ReleasePin { id }) is None,
{}

pub proof fn dropping_guard_retains_reservation(s: State)
    ensures next(s, Event::DropGuard) == Some(s),
{}

pub proof fn stale_guard_cannot_affect_reservation(s: State, incarnation: u64, generation: u64)
    requires incarnation != s.incarnation || generation != s.generation,
    ensures next(s, Event::EnterIo { incarnation, generation }) is None,
        next(s, Event::ExitIo { incarnation, generation }) is None,
        next(s, Event::Finish { incarnation, generation, published: true, cleaned: true }) is None,
{}

} // verus!
