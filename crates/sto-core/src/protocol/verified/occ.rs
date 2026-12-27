//! OCC history theorem over the STO storage contract and global lock barrier.
//! Event positions are trace indices, not HLC timestamps. A decided transaction
//! may still have uninstalled rows; readers cannot pass its retained write locks.
use vstd::prelude::*;

verus! {

pub struct Write {
    pub lock: int,
    pub installed: Option<int>,
    pub released: Option<int>,
    pub value: Option<Seq<u8>>,
}

/// A point read has a singleton region. A predicate covers every logical key
/// satisfying it, including absent keys. Read/validation instants may differ by
/// key (a scan need not observe its whole range at one instant).
pub struct Observation {
    pub region: ISet<int>,
    pub observed: spec_fn(int) -> Option<int>,
    pub read_at: spec_fn(int) -> int,
    pub validated_at: spec_fn(int) -> int,
}

pub struct Transaction {
    pub barrier: int,
    pub writes: Map<int, Write>,
    pub reads: Seq<Observation>,
}

pub open spec fn write_wf(w: Write, barrier: int) -> bool {
    &&& w.lock <= barrier
    &&& (w.installed is Some ==> barrier < w.installed->Some_0)
    &&& (w.released is Some ==> w.installed is Some
        && w.installed->Some_0 < w.released->Some_0)
}

pub open spec fn held(w: Write, at: int) -> bool {
    w.lock <= at && (w.released is None || at < w.released->Some_0)
}

pub open spec fn installed_before(w: Write, at: int) -> bool {
    w.installed is Some && w.installed->Some_0 < at
}

pub open spec fn disjoint(a: Write, b: Write) -> bool {
    (a.released is Some && a.released->Some_0 <= b.lock)
    || (b.released is Some && b.released->Some_0 <= a.lock)
}

pub open spec fn valid_tx(h: Seq<Transaction>, t: int) -> bool { 0 <= t < h.len() }

pub open spec fn writer(h: Seq<Transaction>, t: int, key: int) -> bool {
    valid_tx(h, t) && h[t].writes.contains_key(key)
}

/// Exact ordinary read contract: latest committed physical version at the
/// observed instant. None denotes the initial version, not a missing tombstone;
/// a deletion has a writer identity whose payload is None.
pub open spec fn read_contract(h: Seq<Transaction>, t: int, o: Observation, key: int) -> bool {
    &&& (o.read_at)(key) < h[t].barrier < (o.validated_at)(key)
    &&& match (o.observed)(key) {
        Some(w) => writer(h, w, key) && w != t
            && installed_before(h[w].writes[key], (o.read_at)(key)),
        None => true,
    }
    &&& forall|w: int| writer(h, w, key) && w != t
        && installed_before(h[w].writes[key], (o.read_at)(key)) ==> {
        &&& (o.observed)(key) is Some
        &&& h[w].writes[key].installed->Some_0 <=
            h[(o.observed)(key)->Some_0].writes[key].installed->Some_0
    }
    // Final validation detects an intervening version and a conflicting lock.
    &&& forall|w: int| writer(h, w, key) && w != t ==> {
        &&& !held(h[w].writes[key], (o.validated_at)(key))
        &&& !(h[w].writes[key].installed is Some
            && (o.read_at)(key) <= h[w].writes[key].installed->Some_0 <= (o.validated_at)(key))
    }
}

/// These are per-effect storage/driver obligations, not the serializability
/// conclusion: exclusive locks, private staged writes, retained locks, and
/// unchanged read/version and predicate certification after the global barrier.
pub open spec fn contract(h: Seq<Transaction>) -> bool {
    &&& forall|t: int, key: int| writer(h, t, key) ==>
        write_wf(#[trigger] h[t].writes[key], h[t].barrier)
    &&& forall|a: int, b: int| valid_tx(h, a) && valid_tx(h, b) && a != b ==>
        #[trigger] h[a].barrier != #[trigger] h[b].barrier
    &&& forall|a: int, b: int, key: int| writer(h, a, key) && writer(h, b, key) && a != b ==>
        disjoint(#[trigger] h[a].writes[key], #[trigger] h[b].writes[key])
    &&& forall|t: int, r: int, key: int| valid_tx(h, t) && 0 <= r < h[t].reads.len()
        && #[trigger] h[t].reads[r].region.contains(key) ==>
        read_contract(h, t, h[t].reads[r], key)
}

pub proof fn earlier_barrier_installed_before_read(
    h: Seq<Transaction>, t: int, r: int, key: int, w: int)
    requires contract(h), valid_tx(h, t), 0 <= r < h[t].reads.len(),
        h[t].reads[r].region.contains(key), writer(h, w, key), w != t,
        h[w].barrier < h[t].barrier,
    ensures installed_before(h[w].writes[key], (h[t].reads[r].read_at)(key)),
{
    let o = h[t].reads[r];
    assert(read_contract(h, t, o, key));
    assert(write_wf(h[w].writes[key], h[w].barrier));
    assert(!held(h[w].writes[key], (o.validated_at)(key)));
    assert(h[w].writes[key].released is Some);
}

pub proof fn installed_before_read_has_earlier_barrier(
    h: Seq<Transaction>, t: int, r: int, key: int, w: int)
    requires contract(h), valid_tx(h, t), 0 <= r < h[t].reads.len(),
        h[t].reads[r].region.contains(key), writer(h, w, key), w != t,
        installed_before(h[w].writes[key], (h[t].reads[r].read_at)(key)),
    ensures h[w].barrier < h[t].barrier,
{
    assert(read_contract(h, t, h[t].reads[r], key));
    assert(write_wf(h[w].writes[key], h[w].barrier));
}

pub proof fn conflicting_writes_follow_barriers(h: Seq<Transaction>, a: int, b: int, key: int)
    requires contract(h), writer(h, a, key), writer(h, b, key),
        h[a].barrier < h[b].barrier,
    ensures h[a].writes[key].installed is Some,
        h[a].writes[key].released is Some,
        h[a].writes[key].released->Some_0 <= h[b].writes[key].lock,
        h[b].writes[key].installed is Some ==>
            h[a].writes[key].installed->Some_0 < h[b].writes[key].installed->Some_0,
{
    assert(write_wf(h[a].writes[key], h[a].barrier));
    assert(write_wf(h[b].writes[key], h[b].barrier));
    assert(disjoint(h[a].writes[key], h[b].writes[key]));
}

pub open spec fn serial_read(h: Seq<Transaction>, t: int, o: Observation, key: int) -> bool {
    &&& match (o.observed)(key) {
        Some(w) => writer(h, w, key) && h[w].barrier < h[t].barrier,
        None => true,
    }
    &&& forall|w: int| writer(h, w, key) && h[w].barrier < h[t].barrier ==> {
        &&& (o.observed)(key) is Some
        &&& h[w].barrier <= h[(o.observed)(key)->Some_0].barrier
    }
}

/// Every external observation, including absence and phantom predicates, sees
/// exactly the last writer preceding this transaction's global lock barrier.
/// In-transaction read-your-writes overlays remain the datatype contract.
pub proof fn observed_version_is_serial(h: Seq<Transaction>, t: int, r: int, key: int)
    requires contract(h), valid_tx(h, t), 0 <= r < h[t].reads.len(),
        h[t].reads[r].region.contains(key),
    ensures serial_read(h, t, h[t].reads[r], key),
{
    let o = h[t].reads[r];
    assert(read_contract(h, t, o, key));
    if let Some(seen) = (o.observed)(key) {
        installed_before_read_has_earlier_barrier(h, t, r, key, seen);
    }
    assert forall|w: int| writer(h, w, key) && h[w].barrier < h[t].barrier implies {
        &&& (o.observed)(key) is Some
        &&& h[w].barrier <= h[(o.observed)(key)->Some_0].barrier
    } by {
        earlier_barrier_installed_before_read(h, t, r, key, w);
        assert((o.observed)(key) is Some);
        let seen = (o.observed)(key)->Some_0;
        if h[seen].barrier < h[w].barrier {
            conflicting_writes_follow_barriers(h, seen, w, key);
            assert(h[w].writes[key].installed->Some_0 <= h[seen].writes[key].installed->Some_0);
        }
    }
}

pub proof fn all_committed_observations_are_serial(h: Seq<Transaction>)
    requires contract(h),
    ensures forall|t: int, r: int, key: int| valid_tx(h, t) && 0 <= r < h[t].reads.len()
        && #[trigger] h[t].reads[r].region.contains(key) ==>
        serial_read(h, t, h[t].reads[r], key),
{
    assert forall|t: int, r: int, key: int| valid_tx(h, t) && 0 <= r < h[t].reads.len()
        && #[trigger] h[t].reads[r].region.contains(key) implies
        serial_read(h, t, h[t].reads[r], key) by {
        observed_version_is_serial(h, t, r, key);
    }
}

// The tie-breaker makes this a total ordering on all integers, including
// out-of-domain values used only by the sorting library's type-wide contract.
pub open spec fn rank(h: Seq<Transaction>, t: int) -> int {
    if valid_tx(h, t) { h[t].barrier } else { 0 }
}

pub open spec fn ordered(h: Seq<Transaction>, a: int, b: int) -> bool {
    rank(h, a) < rank(h, b) || (rank(h, a) == rank(h, b) && a <= b)
}

pub open spec fn serialization(h: Seq<Transaction>, order: Seq<int>) -> bool {
    &&& order.len() == h.len()
    &&& order.no_duplicates()
    &&& forall|i: int| 0 <= i < order.len() ==> valid_tx(h, #[trigger] order[i])
    &&& forall|t: int| valid_tx(h, t) ==> #[trigger] order.contains(t)
    &&& forall|i: int, j: int| 0 <= i < j < order.len() ==>
        #[trigger] h[order[i]].barrier < #[trigger] h[order[j]].barrier
}

/// Construct a permutation containing every committed transaction exactly once.
/// The order is derived from trace positions, not supplied as an assumed serial
/// witness. Partial physical installation does not remove a decided transaction.
pub proof fn serialization_exists(h: Seq<Transaction>) -> (order: Seq<int>)
    requires contract(h),
    ensures serialization(h, order),
{
    broadcast use vstd::seq_lib::group_to_multiset_ensures;
    let ids = Seq::new(h.len(), |i: int| i);
    let cmp = |a: int, b: int| ordered(h, a, b);
    assert(vstd::relations::total_ordering(cmp));
    ids.lemma_sort_by_ensures(cmp);
    let order = ids.sort_by(cmp);
    assert(ids.to_multiset().len() == ids.len());
    assert(order.to_multiset().len() == order.len());
    assert(order.len() == h.len());
    assert(ids.no_duplicates());
    ids.lemma_multiset_has_no_duplicates();
    order.lemma_multiset_has_no_duplicates_conv();
    assert forall|i: int| 0 <= i < order.len() implies valid_tx(h, #[trigger] order[i]) by {
        assert(order.contains(order[i]));
        assert(ids.contains(order[i]));
        let k = choose|k: int| 0 <= k < ids.len() && ids[k] == order[i];
        assert(ids[k] == k);
    }
    assert forall|t: int| valid_tx(h, t) implies #[trigger] order.contains(t) by {
        assert(ids[t] == t);
        assert(ids.contains(t));
        assert(ids.to_multiset().count(t) > 0);
        assert(order.to_multiset().count(t) > 0);
    }
    assert forall|i: int, j: int| 0 <= i < j < order.len() implies
        #[trigger] h[order[i]].barrier < #[trigger] h[order[j]].barrier by {
        assert(valid_tx(h, order[i]));
        assert(valid_tx(h, order[j]));
        assert(order[i] != order[j]);
        assert(cmp(order[i], order[j]));
        assert(h[order[i]].barrier != h[order[j]].barrier);
    }
    order
}

/// Read results equal executing the same transactions in this single serial
/// order, using the latest preceding writer (or the initial database version).
/// Each write carries its exact value, including deletion as None.
pub proof fn committed_history_is_serializable(h: Seq<Transaction>) -> (order: Seq<int>)
    requires contract(h),
    ensures serialization(h, order),
        forall|t: int, r: int, key: int| valid_tx(h, t) && 0 <= r < h[t].reads.len()
            && #[trigger] h[t].reads[r].region.contains(key) ==>
            serial_read(h, t, h[t].reads[r], key),
{
    all_committed_observations_are_serial(h);
    serialization_exists(h)
}

pub open spec fn observed_value(h: Seq<Transaction>, o: Observation, key: int,
    initial: spec_fn(int) -> Option<Seq<u8>>) -> Option<Seq<u8>> {
    match (o.observed)(key) {
        Some(w) => h[w].writes[key].value,
        None => initial(key),
    }
}

pub proof fn serial_absence_includes_deletions(h: Seq<Transaction>, t: int, r: int, key: int,
    initial: spec_fn(int) -> Option<Seq<u8>>)
    requires contract(h), valid_tx(h, t), 0 <= r < h[t].reads.len(),
        h[t].reads[r].region.contains(key),
    ensures serial_read(h, t, h[t].reads[r], key),
        (observed_value(h, h[t].reads[r], key, initial) is None <==>
            match (h[t].reads[r].observed)(key) {
                Some(w) => h[w].writes[key].value is None,
                None => initial(key) is None,
            }),
{
    observed_version_is_serial(h, t, r, key);
}

/// Non-vacuity: a full-range predicate and an uninstalled, later Commit are
/// compatible. The model does not secretly demand quiescence or ban absence.
pub proof fn partial_completion_is_admissible() -> (h: Seq<Transaction>)
    ensures contract(h), h.len() == 3,
        h[1].reads.len() == 1,
        h[2].writes[1].installed is None,
        forall|key: int| #[trigger] h[1].reads[0].region.contains(key),
{
    let first = Transaction { barrier: 5,
        writes: Map::empty().insert(0, Write { lock: 4, installed: Some(10),
            released: Some(11), value: Some(seq![7u8]) }), reads: Seq::empty() };
    let reader = Transaction { barrier: 14, writes: Map::empty(),
        reads: seq![Observation { region: ISet::full(),
            observed: |key: int| if key == 0 { Some(0int) } else { None },
            read_at: |key: int| 12int, validated_at: |key: int| 15int }] };
    let pending = Transaction { barrier: 20,
        writes: Map::empty().insert(1, Write { lock: 19, installed: None,
            released: None, value: None }), reads: Seq::empty() };
    let h = seq![first, reader, pending];
    assert(contract(h));
    h
}

} // verus!
