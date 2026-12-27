//! Lift the executable private journal's postconditions to SQL savepoints.
//! History refers to decoded KV effects at the SQL boundary.
use vstd::prelude::*;
use crate::kv_verified as kv;
use crate::staging as journal;
use crate::transaction::*;
use crate::refinement::*;

verus! {

pub type State = kv::Journal<Key,Cell>;
pub type Effects = journal::Changes<Key,Cell>;

// The actual loop consumes a shrinking vector. The independent specification
// recurses over a fixed log with a decreasing index.
pub proof fn same_rewind<K,V>(
    m: Map<K,Option<V>>, log: Seq<kv::Entry<K,V>>, n: int, stop: nat,
)
    requires stop <= n <= log.len()
    ensures kv::rewind(m, log.take(n), stop) == journal::rewind(m, log, n, stop as int)
    decreases n
{
    if n > stop {
        let prefix = log.take(n);
        assert(prefix.drop_last() =~= log.take(n-1));
        assert(kv::pop(m, prefix.last()) == journal::pop(m, log[n-1]));
        same_rewind(journal::pop(m, log[n-1]), log, n-1, stop);
    }
}

pub proof fn write_records_history<K,V>(
    s: kv::Journal<K,V>, t: kv::Journal<K,V>, maps: Seq<Map<K,Option<V>>>,
    k: K, v: Option<V>, result: Map<K,Option<V>>,
)
    requires
        kv::valid(s), journal::history(maps,s.log@),
        kv::installed(s,maps.last(),k,v,t,result),
    ensures
        result == maps.last().insert(k,v),
        t.marks@ == s.marks@,
        s.marks@.len() > 0 ==> journal::history(maps.push(result),t.log@),
        s.marks@.len() == 0 ==> journal::history(seq![result],t.log@),
{
    if s.marks@.len() > 0 {
        assert(kv::before(maps.last(),k) == journal::before(maps.last(),k));
        journal::push(maps,s.log@,k,v);
    }
}

pub open spec fn matches_tx(s: State, maps: Seq<Effects>, epoch: u64, x: Tx) -> bool {
    &&& kv::valid(s)
    &&& journal::history(maps,s.log@)
    &&& x.next == s.last + 1 && x.epoch == epoch
    &&& x.stack.len() == s.marks@.len()
    &&& forall|k: Key| #[trigger] journal::before(maps.last(),k) == (x.writes)(k)
    &&& forall|i:int| 0 <= i < x.stack.len() ==> {
        let mark = #[trigger] s.marks@[i];
        &&& x.stack[i].mark == (x.id, mark.sequence as nat)
        &&& forall|k:Key| #[trigger] journal::before(maps[mark.offset as int],k) == (x.stack[i].writes)(k)
    }
}

pub proof fn create_savepoint(s: State, t: State, maps: Seq<Effects>, epoch: u64, x: Tx, token: u64)
    requires well_formed(x), !x.poisoned, matches_tx(s,maps,epoch,x), kv::saved(s,t,token)
    ensures
        matches_tx(t,maps,epoch,save(x)),
        active(save(x), x.stack.len() as int, (x.id,token as nat)),
        transition(x, Command::Savepoint, save(x)), well_formed(save(x)),
{
    step(x, Command::Savepoint, save(x));
    let y = save(x);
    assert forall|i: int| 0 <= i < y.stack.len() implies {
        let mark = #[trigger] t.marks@[i];
        &&& y.stack[i].mark == (y.id,mark.sequence as nat)
        &&& forall|k: Key| #[trigger] journal::before(maps[mark.offset as int],k) == (y.stack[i].writes)(k)
    } by {
        if i < x.stack.len() {
            assert(t.marks@[i] == s.marks@[i]);
        } else {
            assert(t.marks@[i].offset == maps.len()-1);
        }
    }
}

pub proof fn trim_history(maps: Seq<Effects>, log: Seq<kv::Entry<Key,Cell>>, stop: nat)
    requires journal::history(maps,log), stop <= log.len(),
    ensures journal::history(maps.take(stop as int + 1), log.take(stop as int))
{
    let p = maps.take(stop as int + 1);
    let l = log.take(stop as int);
    assert forall|j:int| 0 <= j < l.len() implies {
        let e = #[trigger] l[j];
        e.1 == journal::before(p[j],e.0) && p[j+1].contains_key(e.0)
            && p[j+1] == p[j].insert(e.0,p[j+1][e.0])
    } by {
        assert(l[j] == log[j]);
    }
}

pub open spec fn remaining(s: State, maps: Seq<Effects>, i: int, rollback: bool) -> Seq<Effects> {
    if rollback { maps.take(s.marks@[i].offset + 1) }
    else if i == 0 { seq![maps.last()] }
    else { maps }
}

pub proof fn finish_savepoint(
    s: State, t: State, maps: Seq<Effects>, epoch: u64, next: u64, x: Tx,
    result: Effects, i: int, token: u64, rollback: bool, q: Key,
)
    requires
        well_formed(x), !x.poisoned, matches_tx(s,maps,epoch,x),
        0 <= i < s.marks@.len(), s.marks@[i].sequence == token,
        kv::closed(s,maps.last(),epoch,t,result,next,i,rollback),
    ensures ({
        let y = if rollback { undo(x,i) } else { release(x,i) };
        let new_maps = remaining(s,maps,i,rollback);
        let id = (x.id,token as nat);
        let command = if rollback { Command::RollbackTo(i,id) } else { Command::Release(i,id) };
        &&& transition(x,command,y) && well_formed(y)
        &&& matches_tx(t,new_maps,next,y)
        &&& result == new_maps.last()
        &&& overlay(x.base, |k: Key| journal::before(result,k), q) == get(y.image,q)
        &&& active(y,i,id) == rollback
    })
{
    let id = (x.id,token as nat);
    let stop = s.marks@[i].offset as nat;
    let new_maps = remaining(s,maps,i,rollback);
    let y = if rollback { undo(x,i) } else { release(x,i) };
    assert(active(x,i,id));
    if rollback {
        step(x, Command::RollbackTo(i,id), y);
        assert(s.log@.take(s.log@.len() as int) =~= s.log@);
        same_rewind(maps.last(), s.log@, s.log@.len() as int, stop);
        journal::restore(maps,s.log@,s.log@.len() as int,stop as int);
        assert(result == maps[stop as int]);
        trim_history(maps,s.log@,stop);
    } else {
        step(x, Command::Release(i,id), y);
        if i == 0 { assert(t.log@.len() == 0); }
    }
    assert(new_maps.last() == result);
    assert forall|j:int| 0 <= j < y.stack.len() implies {
        let mark = #[trigger] t.marks@[j];
        &&& y.stack[j].mark == (y.id,mark.sequence as nat)
        &&& forall|k: Key| #[trigger] journal::before(new_maps[mark.offset as int],k) == (y.stack[j].writes)(k)
    } by {
        assert(t.marks@[j] == s.marks@[j]);
        if j < i { assert(s.marks@[j].offset <= s.marks@[i].offset); }
        assert(new_maps[t.marks@[j].offset as int] == maps[s.marks@[j].offset as int]);
    }
    assert(journal::before(result,q) == (y.writes)(q));
    assert(overlay(y.base,y.writes,q) == get(y.image,q));
}

// A concrete instance exercises the checked executable functions, including
// the standard library's actual ordered-map interface. No journal or history
// preconditions are supplied by the caller.
pub fn executable_trace(key: u64, value: u64) {
    let mut s = kv::new::<u64,u64>();
    let mut changes = std::collections::BTreeMap::<u64,Option<u64>>::new();
    let mut epoch = 0u64;
    let limits = kv::Limits { keys: 1, undo_entries: 2, bytes: 411, savepoints: 2 };
    let outer = kv::save(&mut s,limits.savepoints).ok().unwrap();
    let request = kv::Request { keys: 0, inherited_keys: 0, inherited_bytes: 0,
        previous: None, key_len: 1, value_len: 0 };
    let cost = kv::budget(&s,request,limits).ok().unwrap();
    assert(cost.live == 129 && cost.undo == 129);
    let ok = kv::advance(&mut epoch);
    assert(ok);
    kv::install(&mut s,&mut changes,key,None,Some(key),cost);
    let inner = kv::save(&mut s,limits.savepoints).ok().unwrap();
    let replace = kv::Request { keys: 1, inherited_keys: 0, inherited_bytes: 0,
        previous: Some(0), key_len: 1, value_len: 8 };
    let cost = kv::budget(&s,replace,limits).ok().unwrap();
    assert(cost.live == 137 && cost.undo == 258);
    let ok = kv::advance(&mut epoch);
    assert(ok);
    kv::install(&mut s,&mut changes,key,Some(value),Some(key),cost);
    assert(changes@[key] == Some(value));
    assert(s.marks@.len() == 2 && s.marks@[0].sequence == outer && s.marks@[1].sequence == inner);
    let i = kv::finish_mark(&mut s,&mut changes,&mut epoch,true,inner,true).ok().unwrap();
    assert(i == 1 && epoch == 3);
    proof {
        reveal_with_fuel(kv::rewind, 2);
        assert(changes@.contains_key(key) && changes@[key] == None);
        assert(s.usage.live == 129 && s.usage.undo == 129);
    }
    assert(s.marks@.len() == 2 && s.marks@[0].sequence == outer && s.marks@[1].sequence == inner);
    let i = kv::finish_mark(&mut s,&mut changes,&mut epoch,true,outer,true).ok().unwrap();
    assert(i == 0 && epoch == 4);
    proof {
        reveal_with_fuel(kv::rewind, 2);
        assert(!changes@.contains_key(key));
        assert(s.usage.live == 0 && s.usage.undo == 0);
    }
    assert(s.marks@.len() == 1 && s.marks@[0].sequence == outer);
    let i = kv::finish_mark(&mut s,&mut changes,&mut epoch,true,outer,false).ok().unwrap();
    assert(i == 0 && epoch == 4 && s.marks@.len() == 0);
    let mut failed = None;
    kv::poison(&mut failed,1u64);
    kv::poison(&mut failed,2u64);
    let gate = kv::healthy(&failed);
    assert(gate is Err && *gate.unwrap_err() == 1);
}

// The staging wrapper advances before validation. When the provider fails
// after that point it also poisons the attempt. A local refusal skips poison.
pub fn refused_write(
    epoch: u64, provider_error: Option<u64>, Ghost(x): Ghost<Tx>,
) -> (out: (u64,Option<u64>))
    requires well_formed(x), x.epoch == epoch, !x.poisoned
    ensures ({
        let y = Tx { epoch: out.0 as nat, ..x };
        &&& if epoch == u64::MAX {
            transition(x,Command::Reject,y) && out.1 is None
        } else {
            &&& transition(x,Command::RejectedWrite,y) && well_formed(y)
            &&& out.1 == provider_error
            &&& if out.1 is Some {
                let z = Tx { poisoned: true, ..y };
                &&& transition(y,Command::Poison,z) && well_formed(z)
                &&& forall|c: Command, r: Tx| !#[trigger] transition(z,c,r)
            } else { !y.poisoned }
        }
    })
{
    let mut after = epoch;
    let mut failure = None;
    if !kv::advance(&mut after) { return (after, failure); }
    let ghost y = Tx { epoch: after as nat, ..x };
    proof { step(x,Command::RejectedWrite,y); }
    if let Some(error) = provider_error {
        kv::poison(&mut failure,error);
        let gate = kv::healthy(&failure);
        assert(gate is Err && *gate.unwrap_err() == error);
        proof { step(y,Command::Poison,Tx { poisoned: true, ..y }); }
    }
    (after, failure)
}

// Construct a provider for arbitrary response codes. Every trait obligation
// must be established by its implementation, including the recorded reply.
pub struct Probe {
    pub validation: Result<(),u64>,
    pub flush: Result<(),u64>,
    pub commit: Result<(),u64>,
    pub rollback: Result<(),u64>,
    pub events: Ghost<Seq<kv::Call<u64>>>,
}

impl kv::Completion<u64> for Probe {
    open spec fn calls(&self) -> Seq<kv::Call<u64>> { self.events@ }

    fn validate_attempt(&mut self) -> Result<(),u64> {
        self.events = Ghost(self.events@.push(kv::Call::Validate(self.validation)));
        self.validation
    }

    fn flush_attempt(&mut self) -> Result<(),u64> {
        self.events = Ghost(self.events@.push(kv::Call::Flush(self.flush)));
        self.flush
    }

    fn commit_attempt(&mut self) -> Result<(),u64> {
        self.events = Ghost(self.events@.push(kv::Call::Commit(self.commit)));
        self.commit
    }

    fn rollback_attempt(&mut self) -> Result<(),u64> {
        self.events = Ghost(self.events@.push(kv::Call::Rollback(self.rollback)));
        self.rollback
    }
}

pub fn ordinary_trace(
    id: Attempt, requested: bool, validation: Result<(),u64>, flush: Result<(),u64>,
    commit: Result<(),u64>, rollback: Result<(),u64>,
) {
    let mut p = Probe { validation, flush, commit, rollback, events: Ghost(Seq::empty()) };
    let out = kv::complete(&mut p,requested,id);
    let ghost calls = p.events@;
    assert(kv::completed(calls,requested,id,out));
    assert(1 <= calls.len() <= 3);
    assert(out is Err ==> out.unwrap_err().1 == id);
    assert forall|i: int| 0 <= i < calls.len() - 1 implies
        !(#[trigger] calls[i] is Commit) && !(calls[i] is Rollback) by {
        if i != 0 { assert(i == 1); }
    }
}

// A lost terminal reply propagates to resolution with the original ID.
pub proof fn terminal_error<E>(
    calls: Seq<kv::Call<E>>, requested: bool, out: Result<(),(E,Attempt)>, id: Attempt,
    err: E, i: int,
)
    requires
        kv::completed(calls,requested,id,out),
        0 <= i < calls.len(),
        calls[i] == kv::Call::Commit(Err(err)) || calls[i] == kv::Call::Rollback(Err(err)),
    ensures i == calls.len() - 1, out == Err((err,id)),
{
    if i != 0 && i != 1 { assert(i == 2); }
}
}
