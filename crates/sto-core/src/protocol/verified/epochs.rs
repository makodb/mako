//! Admission pin accounting. The host supplies mutex exclusion and affine Pin
//! ownership; this module owns the epoch/counter transitions and drain query.
use vstd::prelude::*;
use std::collections::BTreeMap;

verus! {

pub struct Epochs {
    current: u64,
    active: BTreeMap<u64, usize>,
}

impl Epochs {
    pub closed spec fn epoch(&self) -> u64 { self.current }
    pub closed spec fn pins(&self) -> Map<u64, usize> { self.active@ }
    pub closed spec fn wf(&self) -> bool {
        self.current > 0 && forall|e: u64| #[trigger] self.active@.contains_key(e) ==>
            0 < e <= self.current && self.active@[e] > 0
    }

    pub fn new(current: u64) -> (out: Option<Self>)
        ensures out is Some <==> current > 0,
            out is Some ==> out->Some_0.wf() && out->Some_0.epoch() == current
                && out->Some_0.pins() == Map::<u64, usize>::empty(),
    {
        if current == 0 { None } else { Some(Self { current, active: BTreeMap::new() }) }
    }

    pub fn enter(&mut self) -> (out: Option<u64>)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).epoch() == old(self).epoch(),
            out is Some ==> out->Some_0 == old(self).epoch()
                && final(self).pins() == old(self).pins().insert(old(self).epoch(),
                    if old(self).pins().contains_key(old(self).epoch()) {
                        (old(self).pins()[old(self).epoch()] + 1) as usize
                    } else { 1 }),
            out is None <==> old(self).pins().contains_key(old(self).epoch())
                && old(self).pins()[old(self).epoch()] == usize::MAX,
            out is None ==> final(self).pins() == old(self).pins(),
    {
        let count = match self.active.get(&self.current) { Some(n) => *n, None => 0 };
        if count == usize::MAX { return None; }
        self.active.insert(self.current, count + 1);
        Some(self.current)
    }

    pub fn release(&mut self, epoch: u64) -> (released: bool)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).epoch() == old(self).epoch(),
            released <==> old(self).pins().contains_key(epoch),
            !released ==> final(self).pins() == old(self).pins(),
            released ==> final(self).pins() == if old(self).pins()[epoch] == 1 {
                old(self).pins().remove(epoch)
            } else { old(self).pins().insert(epoch, (old(self).pins()[epoch] - 1) as usize) },
    {
        let count = match self.active.get(&epoch) { Some(n) => *n, None => return false };
        if count == 1 { self.active.remove(&epoch); }
        else { self.active.insert(epoch, count - 1); }
        true
    }

    pub fn cut(&mut self) -> (out: Option<u64>)
        requires old(self).wf(),
        ensures final(self).wf(), final(self).pins() == old(self).pins(),
            out is Some <==> old(self).epoch() < u64::MAX,
            out is Some ==> out->Some_0 == old(self).epoch()
                && final(self).epoch() == old(self).epoch() + 1,
            out is None ==> final(self).epoch() == old(self).epoch(),
    {
        if self.current == u64::MAX { return None; }
        let cut = self.current;
        self.current += 1;
        Some(cut)
    }

    pub fn drained(&self, cut: u64) -> (out: Option<bool>)
        requires self.wf(),
        ensures out is Some <==> 0 < cut < self.epoch(),
            out is Some ==> out->Some_0 == (forall|e: u64| #[trigger] self.pins().contains_key(e) ==> e > cut),
    {
        if cut == 0 || cut >= self.current { return None; }
        let mut keys = self.active.keys();
        let ghost all = vstd::std_specs::iter::IteratorSpec::remaining(&keys);
        match keys.next() {
            None => Some(true),
            Some(first) => {
                if *first <= cut {
                    proof { assert(all.unref()[0] == *first); assert(self.active@.contains_key(*first)); assert(self.pins().contains_key(*first));
                        assert(!(forall|e: u64| #[trigger] self.pins().contains_key(e) ==> e > cut)); }
                    return Some(false);
                }
                proof {
                    assert forall|e: u64| self.active@.contains_key(e) implies e > cut by {
                        assert(all.unref().to_set().contains(e));
                        let i = choose|i: int| 0 <= i < all.unref().len() && all.unref()[i] == e;
                        assert(*all[i] == e);
                        if i > 0 {
                            assert(vstd::std_specs::btree::increasing_seq(all));
                            assert(<&u64 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&all[0], &all[i]) is Less);
                        }
                    }
                }
                Some(true)
            },
        }
    }
}

/// Once earlier pins have drained, every remaining live pin belongs to an
/// epoch strictly after the cut. Range admission rejects that pin on overlap.
pub proof fn drained_excludes_earlier_pins(pins: Map<u64, usize>, cut: u64, live: u64)
    requires pins.contains_key(live),
        forall|e: u64| #[trigger] pins.contains_key(e) ==> e > cut,
    ensures live > cut,
{}

} // verus!
