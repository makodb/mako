//! Application recovery and admission bound to an immutable log permit.
use vstd::prelude::*;
verus! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate { prepared: u64, recovering: Option<u64>, stopped: bool }
pub ghost struct Image { pub prepared: u64, pub recovering: Option<u64>, pub stopped: bool }
impl Gate {
    pub closed spec fn view(&self) -> Image { Image { prepared:self.prepared, recovering:self.recovering, stopped:self.stopped } }
    pub fn prepared_term(&self) -> (term: u64) ensures term == self.view().prepared, { self.prepared }
    pub fn empty() -> (s: Self)
        ensures s.view() == (Image { prepared: 0, recovering: None, stopped: false }),
    { Self { prepared: 0, recovering: None, stopped: false } }
    pub fn start(&mut self, term: u64) -> (ok: bool)
        ensures ok <==> !old(self).view().stopped && term != 0,
            ok ==> final(self).view().prepared == 0 && final(self).view().recovering == Some(term) && !final(self).view().stopped,
            !ok ==> *final(self) == *old(self),
            ok ==> step(old(self).view(), final(self).view(), Event::Start(term)),
    {
        if self.stopped || term == 0 { return false; }
        self.prepared = 0; self.recovering = Some(term); true
    }
    pub fn finish(&mut self, term: u64, recovered: bool) -> (ready: bool)
        ensures ready <==> !old(self).view().stopped && old(self).view().recovering == Some(term)
                && term != 0 && recovered,
            ready ==> final(self).view().prepared == term && final(self).view().recovering == None && !final(self).view().stopped,
            !ready ==> final(self).view().prepared == 0,
            final(self).view().stopped == old(self).view().stopped,
            step(old(self).view(), final(self).view(), Event::Finish(term, recovered)),
    {
        let ready = !self.stopped && self.recovering == Some(term) && term != 0 && recovered;
        self.prepared = if ready { term } else { 0 };
        self.recovering = None;
        ready
    }
    pub fn revoke(&mut self)
        ensures step(old(self).view(), final(self).view(), Event::Revoke),
    { self.prepared = 0; self.recovering = None; }
    pub fn stop(&mut self)
        ensures step(old(self).view(), final(self).view(), Event::Stop), final(self).view().stopped,
    { self.prepared = 0; self.recovering = None; self.stopped = true; }
    pub fn allows(&self, authority: Option<u64>, recovery: Option<u64>) -> (ok: bool)
        ensures ok <==> allowed(self.view(), authority, recovery),
            ok ==> !self.view().stopped && authority is Some && authority->Some_0 != 0,
            ok && recovery == None ==> authority == Some(self.view().prepared),
            ok && recovery is Some ==> authority == recovery && self.view().recovering == recovery,
    {
        if self.stopped { return false; }
        match (authority, recovery) {
            (Some(term), Some(target)) => term != 0 && term == target && self.recovering == Some(target),
            (Some(term), None) => term != 0 && self.prepared == term,
            _ => false,
        }
    }
}
pub open spec fn allowed(s: Image, authority: Option<u64>, recovery: Option<u64>) -> bool {
    !s.stopped && authority is Some && authority->Some_0 != 0 &&
        match recovery {
            None => s.prepared == authority->Some_0,
            Some(term) => authority == Some(term) && s.recovering == Some(term),
        }
}

/// Effects must operate through the recovery view for this term. Resolving
/// retained decisions is permitted independently of application readiness.
pub trait RecoveryEffects {
    spec fn term(&self) -> u64;
    spec fn stage(&self) -> nat;
    spec fn observed(&self) -> Option<u64>;
    fn resolve(&mut self) -> (ok: bool)
        requires old(self).stage() == 0,
        ensures final(self).term() == old(self).term(), final(self).stage() == if ok { 1nat } else { 0nat };
    fn reload(&mut self) -> (ok: bool)
        requires old(self).stage() == 1,
        ensures final(self).term() == old(self).term(), final(self).stage() == if ok { 2nat } else { 1nat };
    fn sequencers(&mut self) -> (ok: bool)
        requires old(self).stage() == 2,
        ensures final(self).term() == old(self).term(), final(self).stage() == if ok { 3nat } else { 2nat };
    fn authority(&mut self) -> (term: Option<u64>)
        requires old(self).stage() == 3,
        ensures final(self).term() == old(self).term(), final(self).stage() == 3, final(self).observed() == term;
}
pub fn recover<E: RecoveryEffects>(effects: &mut E, term: u64) -> (ok: bool)
    requires old(effects).stage() == 0, old(effects).term() == term,
    ensures final(effects).term() == term, ok ==> term != 0 && final(effects).stage() == 3 && final(effects).observed() == Some(term),
{
    if term == 0 || !effects.resolve() || !effects.reload() || !effects.sequencers() { return false; }
    matches!(effects.authority(), Some(current) if current == term)
}

/// The log must fence proposals against the attempt's captured term. An
/// observation made before begin is deliberately absent from this theorem.
pub proof fn admitted_effect_uses_recovered_term(s: Image, captured: u64, actual: u64)
    requires allowed(s, Some(captured), None), actual == captured,
    ensures actual == s.prepared, !s.stopped, actual != 0,
{}
pub proof fn stale_ready_cannot_authorize_new_term(s: Image, old_term: u64, new_term: u64)
    requires s.prepared == old_term, new_term != old_term,
    ensures !allowed(s, Some(new_term), None),
{}

pub ghost enum Event {
    Start(u64), Finish(u64, bool), Revoke, Stop,
}
pub open spec fn step(a: Image, b: Image, e: Event) -> bool {
    match e {
        Event::Start(t) => !a.stopped && t != 0 && b == (Image {prepared:0, recovering:Some(t), stopped:false}),
        Event::Finish(t, ok) => b == (Image {
            prepared: if !a.stopped && a.recovering == Some(t) && t != 0 && ok {t} else {0},
            recovering:None, stopped:a.stopped }),
        Event::Revoke => b == (Image {prepared:0, recovering:None, stopped:a.stopped}),
        Event::Stop => b == (Image {prepared:0, recovering:None, stopped:true}),
    }
}
pub proof fn stopped_gate_cannot_reopen(a: Image, b: Image, e: Event)
    requires a.stopped, step(a,b,e),
    ensures b.stopped, b.prepared == 0,
        forall |term:u64, recovery:Option<u64>| !allowed(b,Some(term),recovery),
{}

/// Recovery success is an effect contract: all three steps succeeded through
/// the term-bound view, followed by the fresh authority check in recover().
pub proof fn readiness_has_recovery_witness(states: Seq<Image>, events: Seq<Event>)
    requires states.len() == events.len()+1,
        states[0] == (Image {prepared:0,recovering:None,stopped:false}),
        forall |i:int| 0 <= i < events.len() ==> step(states[i],states[i+1],events[i]),
    ensures states.last().prepared != 0 ==> exists |i:int| 0 <= i < events.len()
        && events[i] == Event::Finish(states.last().prepared, true),
        states.last().stopped ==> states.last().prepared == 0,
    decreases events.len(),
{
    if events.len() > 0 {
        let n = events.len()-1;
        readiness_has_recovery_witness(states.subrange(0,n+1),events.subrange(0,n));
        match events[n] {
            Event::Finish(t, ok) => { if states.last().prepared != 0 { assert(events[n] == Event::Finish(states.last().prepared,true)); } },
            _ => {},
        }
    }
}
}
