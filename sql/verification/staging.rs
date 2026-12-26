//! Finite-map journal refinement for mako-kv/src/staged.rs. While a
//! savepoint is live, every successful stage logs the previous private
//! value before overwriting the changes map. Byte budgets are separate.
use vstd::prelude::*;
use crate::transaction::*;
use crate::refinement::*;

verus! {
pub type Changes<K,V> = Map<K,Option<V>>;
pub type Undo<K,V> = (K,Option<Option<V>>);

pub open spec fn before<K,V>(m: Changes<K,V>, k: K) -> Option<Option<V>> {
    if m.contains_key(k) { Some(m[k]) } else { None }
}

pub open spec fn pop<K,V>(m: Changes<K,V>, entry: Undo<K,V>) -> Changes<K,V> {
    match entry.1 {
        Some(value) => m.insert(entry.0,value),
        None => m.remove(entry.0),
    }
}

pub proof fn undo_one<K,V>(m: Changes<K,V>,k: K,v: Option<V>)
    ensures pop(m.insert(k,v),(k,before(m,k))) == m,
{
    assert(pop(m.insert(k,v),(k,before(m,k))) =~= m);
}

// m[n] is the private map after n logged writes. This permits arbitrary
// repeated keys, deletes, and nested marks at equal journal lengths.
pub open spec fn history<K,V>(m: Seq<Changes<K,V>>,log: Seq<Undo<K,V>>) -> bool {
    m.len() == log.len()+1 && forall|i: int| 0 <= i < log.len() ==> {
        let e = #[trigger] log[i];
        e.1 == before(m[i],e.0) && m[i+1].contains_key(e.0)
            && m[i+1] == m[i].insert(e.0,m[i+1][e.0])
    }
}

pub proof fn push<K,V>(m: Seq<Changes<K,V>>,log: Seq<Undo<K,V>>,k: K,v: Option<V>)
    requires history(m,log),
    ensures history(m.push(m.last().insert(k,v)),log.push((k,before(m.last(),k)))),
{
    let next = log.push((k,before(m.last(),k)));
    let maps = m.push(m.last().insert(k,v));
    assert forall|i: int| 0 <= i < next.len() implies {
        let e = #[trigger] next[i];
        e.1 == before(maps[i],e.0) && maps[i+1].contains_key(e.0)
            && maps[i+1] == maps[i].insert(e.0,maps[i+1][e.0])
    } by {
        if i < log.len() { assert(next[i] == log[i]); }
    }
}

pub open spec fn rewind<K,V>(m: Changes<K,V>,log: Seq<Undo<K,V>>,n: int,mark: int) -> Changes<K,V>
    recommends 0 <= mark <= n <= log.len(),
    decreases n,
{
    if n > mark && n > 0 { rewind(pop(m,log[n-1]),log,n-1,mark) } else { m }
}

pub proof fn restore<K,V>(m: Seq<Changes<K,V>>,log: Seq<Undo<K,V>>,n: int,mark: int)
    requires history(m,log), 0 <= mark <= n <= log.len(),
    ensures rewind(m[n],log,n,mark) == m[mark],
    decreases n,
{
    if n > mark {
        let k = log[n-1].0;
        undo_one(m[n-1],k,m[n][k]);
        assert(pop(m[n],log[n-1]) == m[n-1]);
        restore(m,log,n-1,mark);
    }
}

pub proof fn journal_implements_mark(tx: Tx,i: int,token: Token,mark: int,q: Key,
        m: Seq<Changes<Key,Cell>>,log: Seq<Undo<Key,Cell>>)
    requires well_formed(tx), active(tx,i,token), history(m,log), 0 <= mark <= log.len(),
        forall|k: Key| #[trigger] before(m[mark],k) == (tx.stack[i].writes)(k),
        forall|k: Key| #[trigger] before(m.last(),k) == (tx.writes)(k),
    ensures ({
        let after = rewind(m.last(),log,log.len() as int,mark);
        let restored = |k: Key| before(after,k);
        &&& overlay(tx.base,restored,q) == get(undo(tx,i).image,q)
        &&& restored(q) == (undo(tx,i).writes)(q)
    }),
{
    restore(m,log,log.len() as int,mark);
    assert(before(m[mark],q) == (tx.stack[i].writes)(q));
    assert(overlay(tx.base,tx.stack[i].writes,q) == get(tx.stack[i].image,q));
}
} // verus!
