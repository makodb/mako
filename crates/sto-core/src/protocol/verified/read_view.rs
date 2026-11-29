//! Ordering rules for certifying retained participant snapshots. Storage must
//! supply immutable views, monotone change generations, incarnation checks and
//! outstanding-writer facts. These rules alone do not implement a read view.
use vstd::prelude::*;

verus! {

pub fn same_view(captured_generation: u64, current_generation: u64,
    captured_epoch: u64, current_epoch: u64, writers: u64) -> (yes: bool)
    ensures yes == (captured_generation == current_generation
        && captured_epoch == current_epoch && writers == 0),
{
    captured_generation == current_generation && captured_epoch == current_epoch && writers == 0
}

/// A completed source owns exactly own_mutations new row versions. Any
/// additional publication makes its original base plus those effects stale.
pub fn same_successor(captured_generation: u64, own_mutations: u64,
    current_generation: u64, captured_epoch: u64, current_epoch: u64,
    writers: u64) -> (yes: bool)
    ensures yes == (captured_generation as int + own_mutations as int == current_generation as int
        && captured_epoch == current_epoch && writers == 0),
{
    if own_mutations > u64::MAX - captured_generation { return false; }
    same_view(captured_generation + own_mutations, current_generation,
        captured_epoch, current_epoch, writers)
}

/// All snapshots must be captured before the first certification. A failed or
/// duplicate reply poisons the round; it cannot become ready by later replies.
pub struct Round {
    members: Vec<u8>,
    validating: bool,
    failed: bool,
}

impl Round {
    pub closed spec fn wf(&self) -> bool {
        0 < self.members.len() <= 256
        && (forall|i: int| 0 <= i < self.members.len() ==> self.members[i] <= 2)
        && (self.validating ==> self.captured())
        && (!self.validating ==> forall|i: int| 0 <= i < self.members.len() ==> self.members[i] <= 1)
    }
    pub closed spec fn captured(&self) -> bool {
        forall|i: int| 0 <= i < self.members.len() ==> self.members[i] >= 1
    }
    pub closed spec fn certified(&self) -> bool {
        forall|i: int| 0 <= i < self.members.len() ==> self.members[i] == 2
    }
    pub closed spec fn refused(&self) -> bool { self.failed }
    pub closed spec fn checking(&self) -> bool { self.validating }
    pub closed spec fn count(&self) -> nat { self.members.len() as nat }
    pub closed spec fn member_state(&self, member: int) -> u8 {
        self.members[member]
    }
    pub closed spec fn unobserved(&self, member: int) -> bool {
        0 <= member < self.members.len() && self.members[member] == 0
    }
    pub closed spec fn pending_check(&self, member: int) -> bool {
        0 <= member < self.members.len() && self.members[member] == 1
    }

    pub fn new(participants: usize) -> (out: Option<Self>)
        ensures out is Some <==> 0 < participants <= 256,
            out is Some ==> out->Some_0.wf() && out->Some_0.count() == participants
                && !out->Some_0.refused() && !out->Some_0.checking(),
    {
        if participants == 0 || participants > 256 { return None; }
        let mut members: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < participants
            invariant 0 < participants <= 256, i <= participants, members.len() == i,
                forall|j: int| 0 <= j < i ==> members[j] == 0,
            decreases participants - i,
        {
            members.push(0);
            i += 1;
        }
        Some(Self { members, validating: false, failed: false })
    }

    pub fn record_capture(&mut self, member: usize) -> (accepted: bool)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).count() == old(self).count(),
            !accepted ==> final(self).refused(),
            old(self).refused() ==> final(self).refused(),
            accepted <==> !old(self).refused() && !old(self).checking()
                && old(self).unobserved(member as int),
            accepted ==> final(self).pending_check(member as int) && !final(self).refused(),
            final(self).checking() == old(self).checking(),
            forall|i: int| 0 <= i < old(self).count() ==>
                final(self).member_state(i) == (if accepted && i == member { 1 } else { old(self).member_state(i) }),
    {
        if self.failed || self.validating || member >= self.members.len() || self.members[member] != 0 {
            self.failed = true;
            return false;
        }
        self.members.set(member, 1);
        true
    }

    fn all_captured(&self) -> (yes: bool)
        ensures yes == self.captured(),
    {
        let mut i = 0;
        while i < self.members.len()
            invariant i <= self.members.len(),
                forall|j: int| 0 <= j < i ==> self.members[j] >= 1,
            decreases self.members.len() - i,
        {
            if self.members[i] == 0 { return false; }
            i += 1;
        }
        true
    }

    pub fn begin_validation(&mut self) -> (accepted: bool)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).count() == old(self).count(),
            accepted <==> !old(self).refused() && !old(self).checking() && old(self).captured(),
            accepted ==> final(self).checking() && final(self).captured() && !final(self).refused(),
            !accepted ==> final(self).refused(),
            old(self).refused() ==> final(self).refused(),
            forall|i: int| 0 <= i < old(self).count() ==>
                final(self).member_state(i) == old(self).member_state(i),
    {
        if self.failed || self.validating || !self.all_captured() {
            self.failed = true;
            return false;
        }
        self.validating = true;
        true
    }

    pub fn record_check(&mut self, member: usize, current: bool) -> (accepted: bool)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).count() == old(self).count(),
            accepted <==> !old(self).refused() && old(self).checking() && current
                && old(self).pending_check(member as int),
            accepted ==> !final(self).refused(),
            !accepted ==> final(self).refused(),
            old(self).refused() ==> final(self).refused(),
            final(self).checking() == old(self).checking(),
            forall|i: int| 0 <= i < old(self).count() ==>
                final(self).member_state(i) == (if accepted && i == member { 2 } else { old(self).member_state(i) }),
    {
        if self.failed || !self.validating || !current
            || member >= self.members.len() || self.members[member] != 1 {
            self.failed = true;
            return false;
        }
        self.members.set(member, 2);
        true
    }

    pub fn ready(&self) -> (yes: bool)
        ensures yes == (self.checking() && !self.refused() && self.certified()),
    {
        if !self.validating || self.failed { return false; }
        let mut i = 0;
        while i < self.members.len()
            invariant i <= self.members.len(),
                forall|j: int| 0 <= j < i ==> self.members[j] == 2,
            decreases self.members.len() - i,
        {
            if self.members[i] != 2 { return false; }
            i += 1;
        }
        true
    }
}

/// A monotone generation equal at capture and check is also equal at the
/// intervening common capture cut. Epoch and writer facts remain separate.
pub proof fn generation_at_cut(history: Seq<u64>, capture: int, cut: int, check: int)
    requires 0 <= capture <= cut <= check < history.len(),
        forall|i: int, j: int| 0 <= i <= j < history.len() ==> history[i] <= history[j],
        history[capture] == history[check],
    ensures history[cut] == history[capture],
{
    assert(history[capture] <= history[cut]);
    assert(history[cut] <= history[check]);
}

}
