//! Link private SQL views to the actual STO coordinator and OCC theorems.
//! A publication is a serial cut at the decision, not an assertion that
//! every remote participant has already applied its writes.
use vstd::prelude::*;
use crate::occ;
use crate::two_phase::{self, Coordinator, Decision, Phase};
use crate::refinement::*;
use crate::transaction::*;

verus! {
pub open spec fn publication(tx: Tx,d: Decision) -> Option<Base> {
    match d {
        Decision::Pending => None,
        Decision::Abort => Some(tx.base),
        Decision::Commit => Some(|k: Key| overlay(tx.base,tx.writes,k)),
    }
}

pub open spec fn atomic_view(tx: Tx,d: Decision) -> bool {
    match d {
        Decision::Pending => publication(tx,d).is_none(),
        Decision::Abort => publication(tx,d).is_some()
            && snapshot(publication(tx,d).unwrap(),tx.initial),
        Decision::Commit => !tx.poisoned && publication(tx,d).is_some()
            && snapshot(publication(tx,d).unwrap(),tx.image),
    }
}

pub proof fn atomic_decision(tx: Tx,d: Decision)
    requires well_formed(tx), d == Decision::Commit ==> !tx.poisoned,
    ensures atomic_view(tx,d),
{
    if d == Decision::Commit {
        let b = publication(tx,d).unwrap();
        assert forall|q: Key| #[trigger] b(q) == get(tx.image,q) by {
            assert(overlay(tx.base,tx.writes,q) == get(tx.image,q));
        }
    }
}

// Bind a single frozen SQL attempt to one pending coordinator by value.
// No decision call can change its identity, owner, or staged writes.
// Correct initial routing and durable storage of the votes remain inputs.
pub struct Bound {
    core: Coordinator,
    frozen: Ghost<Tx>,
    owner: Ghost<nat>,
}

impl Bound {
    pub closed spec fn tx(&self) -> Tx { self.frozen@ }
    pub closed spec fn owner_id(&self) -> nat { self.owner@ }
    pub closed spec fn decision(&self) -> Decision { self.core.outcome() }
    pub closed spec fn ready(&self) -> bool { self.core.prepared() && !self.core.vetoed() }
    pub closed spec fn wf(&self) -> bool {
        self.core.wf() && well_formed(self.tx()) && atomic_view(self.tx(),self.decision())
    }

    pub fn bind(core: Coordinator,Ghost(tx): Ghost<Tx>,Ghost(owner): Ghost<nat>) -> (c: Self)
        requires core.wf(), core.outcome() == Decision::Pending, well_formed(tx),
        ensures c.wf(), c.tx() == tx, c.owner_id() == owner, c.decision() == Decision::Pending,
            c.ready() == (core.prepared() && !core.vetoed()),
    {
        proof { atomic_decision(tx,Decision::Pending); }
        Bound { core, frozen: Ghost(tx), owner: Ghost(owner) }
    }

    pub fn decide(&mut self,d: Decision,saved: bool) -> (ok: bool)
        requires old(self).wf(), old(self).tx().poisoned ==> d == Decision::Abort,
        ensures final(self).wf(), final(self).tx() == old(self).tx(),
            final(self).owner_id() == old(self).owner_id(),
            ok ==> saved && d != Decision::Pending && final(self).decision() == d,
            final(self).decision() == Decision::Commit ==> final(self).ready(),
            old(self).decision() == Decision::Pending && saved && d == Decision::Commit
                && old(self).ready() ==> ok,
            !ok || old(self).decision() != Decision::Pending ==>
                final(self).decision() == old(self).decision(),
    {
        let ok = self.core.record_decision(d,saved);
        proof { atomic_decision(self.tx(),self.decision()); }
        ok
    }

    pub proof fn view(&self)
        requires self.wf(),
        ensures atomic_view(self.tx(),self.decision()),
    {}
}

// A protected prepared participant cannot serve a resolved value until
// confirmed apply. Replaying an opposite message cannot reverse a terminal.
pub fn install(d: Decision,confirmed: bool,applied: bool) -> (out: Phase)
    ensures
        out == Phase::Committed <==> d == Decision::Commit && confirmed && applied,
        out == Phase::Aborted <==> d == Decision::Abort && confirmed && applied,
        !confirmed || !applied || d == Decision::Pending ==> out == Phase::Prepared,
        out != Phase::Prepared ==> forall|other: Decision|
            #[trigger] two_phase::finish_result(out,other,true,true) == out,
{
    two_phase::finish(Phase::Prepared,d,confirmed,applied)
}

// Classify client knowledge separately from the actual durable decision.
// A lost reader after Commit is NOT permission to retry. Unknown is a
// consumed attempt whose ID must be resolved, even if a decision exists.
pub enum Reply { Ok, CommittedFailure, UnknownCommit, DefiniteError }
pub open spec fn knowledge(r: Reply) -> Decision {
    match r {
        Reply::Ok | Reply::CommittedFailure => Decision::Commit,
        Reply::UnknownCommit => Decision::Pending,
        Reply::DefiniteError => Decision::Abort,
    }
}
pub struct Receipt {
    pub id: Attempt,
    pub known: Decision,
}
pub open spec fn learn(a: Receipt,id: Attempt,d: Decision,confirmed: bool) -> Receipt {
    if a.id == id && a.known == Decision::Pending && confirmed {
        Receipt { known: d, ..a }
    } else { a }
}

pub proof fn recovery(tx: Tx,r: Reply,record: Attempt,d: Decision,confirmed: bool,other: Decision)
    requires well_formed(tx), d == Decision::Commit ==> !tx.poisoned,
        record == tx.id && confirmed && knowledge(r) != Decision::Pending ==> d == knowledge(r),
        knowledge(r) == Decision::Commit ==> !tx.poisoned,
    ensures ({
        let initial = Receipt { id: tx.id, known: knowledge(r) };
        let a = learn(initial,record,d,confirmed);
        &&& atomic_view(tx,a.known)
        &&& a.id == tx.id
        &&& record != tx.id || !confirmed ==> a == initial
        &&& record == tx.id && confirmed ==> a.known == d
        &&& a.known != Decision::Pending ==> learn(a,tx.id,other,true) == a
        &&& r == Reply::CommittedFailure ==> a.known == Decision::Commit
        &&& r == Reply::UnknownCommit && !(record == tx.id && confirmed)
            ==> publication(tx,a.known).is_none()
    }),
{
    let a = learn(Receipt { id: tx.id, known: knowledge(r) },record,d,confirmed);
    atomic_decision(tx,a.known);
}

// A decoder may depend on multiple physical keys (root, chunks, etc.).
// Feed it a partial observation function restricted to the validated
// region. A missing byte string inside that region is a serial absence.
pub type Bytes = Option<Seq<u8>>;
pub type Observation = spec_fn(int) -> Option<Bytes>;
pub open spec fn observed(h: Seq<occ::Transaction>,o: occ::Observation,
                          initial: spec_fn(int) -> Bytes) -> Observation {
    |k: int| if o.region.contains(k) { Some(occ::observed_value(h,o,k,initial)) } else { None }
}

pub proof fn serial_private_read(h: Seq<occ::Transaction>,t: int,r: int,
    initial: spec_fn(int) -> Bytes,decode: spec_fn(Observation) -> Option<Cell>,q: Key,tx: Tx)
    -> (order: Seq<int>)
    requires occ::contract(h), occ::valid_tx(h,t), 0 <= r < h[t].reads.len(),
        well_formed(tx), (tx.base)(q) == decode(observed(h,h[t].reads[r],initial)),
    ensures occ::serialization(h,order),
        forall|k: int| #[trigger] h[t].reads[r].region.contains(k) ==>
            occ::serial_read(h,t,h[t].reads[r],k)
            && (observed(h,h[t].reads[r],initial)(k) == Some(None) <==>
                match (h[t].reads[r].observed)(k) {
                    Some(w) => h[w].writes[k].value.is_none(),
                    None => initial(k).is_none(),
                }),
        get(tx.image,q) == match (tx.writes)(q) {
            Some(value) => value,
            None => decode(observed(h,h[t].reads[r],initial)),
        },
{
    let order = occ::committed_history_is_serializable(h);
    assert(overlay(tx.base,tx.writes,q) == get(tx.image,q));
    assert forall|k: int| #[trigger] h[t].reads[r].region.contains(k) implies
        occ::serial_read(h,t,h[t].reads[r],k)
        && (observed(h,h[t].reads[r],initial)(k) == Some(None) <==>
            match (h[t].reads[r].observed)(k) {
                Some(w) => h[w].writes[k].value.is_none(),
                None => initial(k).is_none(),
            }) by {
        occ::serial_absence_includes_deletions(h,t,r,k,initial);
    }
    order
}
} // verus!
