//! Old admission pins eventually drain under explicit resolution/release
//! fairness. Unlimited later admissions cannot extend the captured cut.
use vstd::prelude::*;

verus! {

pub open spec fn old_pins(s: super::range_history::State, cut: u64) -> Set<u64> {
    s.pins.dom().filter(|id: u64| s.pins[id].epoch <= cut)
}

pub proof fn no_new_pin_enters_an_old_cut(s: super::range_history::State, e: super::range_history::Event, cut: u64)
    requires s.current > cut, super::range_history::next(s, e) is Some,
    ensures super::range_history::next(s, e)->Some_0.current >= s.current,
        old_pins(super::range_history::next(s, e)->Some_0, cut).subset_of(old_pins(s, cut)),
{
    let after = super::range_history::next(s, e)->Some_0;
    assert forall|id: u64| #[trigger] old_pins(after, cut).contains(id) implies
        old_pins(s, cut).contains(id) by {
        match e {
            super::range_history::Event::Admit { id: admitted } => {
                if id == admitted { assert(after.pins[id].epoch > cut); }
            },
            _ => {},
        }
    }
}

pub open spec fn execution(states: spec_fn(nat) -> super::range_history::State,
    events: spec_fn(nat) -> super::range_history::Event, cut: u64) -> bool {
    states(0).current > cut
    && forall|at: nat| super::range_history::next(states(at), #[trigger] events(at)) == Some(states(at + 1))
}

pub proof fn cut_stays_in_the_past(states: spec_fn(nat) -> super::range_history::State,
    events: spec_fn(nat) -> super::range_history::Event, cut: u64, at: nat)
    requires execution(states, events, cut),
    ensures states(at).current > cut,
    decreases at,
{
    if at > 0 {
        cut_stays_in_the_past(states, events, cut, (at - 1) as nat);
        no_new_pin_enters_an_old_cut(states((at - 1) as nat), events((at - 1) as nat), cut);
    }
}

pub proof fn old_pins_only_shrink(states: spec_fn(nat) -> super::range_history::State,
    events: spec_fn(nat) -> super::range_history::Event, cut: u64, from: nat, to: nat)
    requires execution(states, events, cut), from <= to,
    ensures old_pins(states(to), cut).subset_of(old_pins(states(from), cut)),
    decreases to - from,
{
    if to > from {
        old_pins_only_shrink(states, events, cut, from, (to - 1) as nat);
        cut_stays_in_the_past(states, events, cut, (to - 1) as nat);
        no_new_pin_enters_an_old_cut(states((to - 1) as nat), events((to - 1) as nat), cut);
    }
}

pub open spec fn released_after(states: spec_fn(nat) -> super::range_history::State,
    cut: u64, id: u64, from: nat) -> bool {
    exists|at: nat| at >= from && !#[trigger] old_pins(states(at), cut).contains(id)
}

/// Prepared/uncertain transactions are not assumed to disappear. This premise
/// requires eventual authoritative resolution and actual affine pin release.
/// A permanent failure violates the premise instead of proving false progress.
pub proof fn captured_epoch_eventually_drains(states: spec_fn(nat) -> super::range_history::State,
    events: spec_fn(nat) -> super::range_history::Event, cut: u64) -> (at: nat)
    requires execution(states, events, cut),
        forall|id: u64, from: nat| old_pins(states(0), cut).contains(id) ==>
            #[trigger] released_after(states, cut, id, from),
    ensures old_pins(states(at), cut).is_empty(),
        forall|id: u64| #[trigger] states(at).pins.contains_key(id) ==> states(at).pins[id].epoch > cut,
        states(at).cut == cut ==> super::range_history::drained(states(at)),
{
    let tasks = old_pins(states(0), cut);
    let done = |at: nat| tasks.difference(old_pins(states(at), cut));
    assert forall|a: nat, b: nat| a <= b implies #[trigger] done(a).subset_of(done(b)) by {
        old_pins_only_shrink(states, events, cut, a, b);
    }
    assert forall|id: u64, from: nat| tasks.contains(id) implies
        #[trigger] super::progress::eventually_done(done, id, from) by {
        assert(released_after(states, cut, id, from));
        let at = choose|at: nat| at >= from && !#[trigger] old_pins(states(at), cut).contains(id);
        assert(done(at).contains(id));
    }
    let at = super::progress::finite_obligations_eventually_complete(tasks, done, 0);
    old_pins_only_shrink(states, events, cut, 0, at);
    assert(old_pins(states(at), cut).is_empty());
    assert forall|id: u64| #[trigger] states(at).pins.contains_key(id) implies
        states(at).pins[id].epoch > cut by {
        if states(at).pins[id].epoch <= cut {
            assert(old_pins(states(at), cut).contains(id));
        }
    }
    at
}

} // verus!
