//! Executable private-write journal shared by the Rust build and Verus.
//! See sql/verification/journal_bridge.md for the surrounding obligations.
use std::collections::BTreeMap;
use vstd::prelude::*;

verus! {

pub type Entry<K, V> = (K, Option<Option<V>>);

#[derive(Clone, Copy)]
pub struct Usage {
    pub live: usize,
    pub undo: usize,
}

#[derive(Clone, Copy)]
pub struct Mark {
    pub sequence: u64,
    pub offset: usize,
    pub usage: Usage,
}

pub struct Journal<K, V> {
    pub log: Vec<Entry<K, V>>,
    pub marks: Vec<Mark>,
    pub last: u64,
    pub usage: Usage,
}

pub open spec fn ordered(marks: Seq<Mark>, last: u64, n: nat) -> bool {
    &&& forall|i: int| 0 <= i < marks.len() ==> {
        let m = #[trigger] marks[i];
        0 < m.sequence <= last && m.offset <= n
    }
    &&& forall|i: int, j: int| 0 <= i < j < marks.len() ==> {
        let a = #[trigger] marks[i];
        let b = #[trigger] marks[j];
        a.sequence < b.sequence && a.offset <= b.offset
    }
}

pub open spec fn valid<K, V>(s: Journal<K,V>) -> bool {
    &&& ordered(s.marks@, s.last, s.log@.len())
    &&& s.marks@.len() == 0 ==> s.log@.len() == 0 && s.usage.undo == 0
}

pub open spec fn before<K,V>(m: Map<K, Option<V>>, k: K) -> Option<Option<V>> {
    if m.contains_key(k) { Some(m[k]) } else { None }
}

pub open spec fn pop<K,V>(m: Map<K,Option<V>>, e: Entry<K,V>) -> Map<K,Option<V>> {
    match e.1 {
        Some(v) => m.insert(e.0,v),
        None => m.remove(e.0),
    }
}

// Start from the current map, undoing the newest entry first.
pub open spec fn rewind<K,V>(m: Map<K,Option<V>>, log: Seq<Entry<K,V>>, stop: nat) -> Map<K,Option<V>>
    decreases log.len()
{
    if log.len() > stop { rewind(pop(m, log.last()), log.drop_last(), stop) } else { m }
}

pub fn advance(epoch: &mut u64) -> (ok: bool)
    ensures
        ok == (*old(epoch) < u64::MAX),
        *final(epoch) == if ok { *old(epoch) + 1 } else { *old(epoch) as int },
{
    if *epoch == u64::MAX { return false; }
    *epoch += 1;
    true
}

// Poison is sticky. A subsequent error cannot replace the first diagnostic.
pub fn poison<E>(failed: &mut Option<E>, error: E)
    ensures *final(failed) == if *old(failed) is None { Some(error) } else { *old(failed) },
{
    if failed.is_none() { *failed = Some(error); }
}

pub fn new<K, V>() -> (s: Journal<K,V>)
    ensures valid(s), s.last == 0, s.marks@.len() == 0, s.usage.live == 0,
{
    Journal { log: Vec::new(), marks: Vec::new(), last: 0, usage: Usage { live: 0, undo: 0 } }
}

pub enum SaveError { Depth, Exhausted }

pub open spec fn saved<K,V>(s: Journal<K,V>, t: Journal<K,V>, token: u64) -> bool {
    &&& valid(t)
    &&& t.usage == s.usage && t.log@ == s.log@
    &&& t.last == s.last + 1 && token == t.last
    &&& t.marks@ == s.marks@.push(Mark {
        sequence: token, offset: s.log@.len() as usize, usage: s.usage,
    })
    &&& s.log@.len() <= usize::MAX
}

pub fn save<K,V>(s: &mut Journal<K,V>, limit: usize) -> (out: Result<u64, SaveError>)
    requires valid(*old(s))
    ensures
        valid(*final(s)),
        final(s).usage == old(s).usage && final(s).log@ == old(s).log@,
        out is Ok <==> old(s).marks@.len() < limit && old(s).last < u64::MAX,
        match out {
            Ok(token) => saved(*old(s), *final(s), token),
            Err(_) => *final(s) == *old(s),
        },
{
    if s.marks.len() >= limit { return Err(SaveError::Depth); }
    if !advance(&mut s.last) { return Err(SaveError::Exhausted); }
    s.marks.push(Mark { sequence: s.last, offset: s.log.len(), usage: s.usage });
    assert forall|i: int, j: int| 0 <= i < j < s.marks@.len() implies {
        let a = #[trigger] s.marks@[i];
        let b = #[trigger] s.marks@[j];
        a.sequence < b.sequence && a.offset <= b.offset
    } by {
        assert(s.marks@[i] == old(s).marks@[i]);
        if j < old(s).marks@.len() { assert(s.marks@[j] == old(s).marks@[j]); }
    }
    Ok(s.last)
}

pub fn find(marks: &[Mark], ours: bool, sequence: u64) -> (out: Option<usize>)
    ensures
        match out {
            Some(i) => ours && i < marks@.len() <= usize::MAX && marks@[i as int].sequence == sequence,
            None => !ours || forall|j:int| 0 <= j < marks@.len()
                ==> #[trigger] marks@[j].sequence != sequence,
        },
{
    if !ours { return None; }
    let mut i = 0usize;
    while i < marks.len()
        invariant ours, i <= marks@.len(),
            forall|j:int| 0 <= j < i ==> #[trigger] marks@[j].sequence != sequence,
        decreases marks@.len() - i,
    {
        if marks[i].sequence == sequence { return Some(i); }
        i += 1;
    }
    None
}

pub fn release<K,V>(s: &mut Journal<K,V>, index: usize)
    requires valid(*old(s)), index < old(s).marks@.len(),
    ensures
        valid(*final(s)),
        final(s).last == old(s).last,
        final(s).marks@ == old(s).marks@.take(index as int),
        final(s).usage.live == old(s).usage.live,
        index == 0 ==> final(s).log@.len() == 0 && final(s).usage.undo == 0,
        index != 0 ==> final(s).log@ == old(s).log@ && final(s).usage == old(s).usage,
{
    s.marks.truncate(index);
    if index == 0 {
        s.log.clear();
        s.usage.undo = 0;
    }
}

pub fn rollback<K: Ord,V>(s: &mut Journal<K,V>, changes: &mut BTreeMap<K,Option<V>>, index: usize)
    requires valid(*old(s)), index < old(s).marks@.len() <= usize::MAX, vstd::laws_cmp::obeys_cmp::<K>(),
    ensures
        valid(*final(s)),
        final(s).last == old(s).last,
        final(s).marks@ == old(s).marks@.take(index + 1),
        final(s).usage == old(s).marks@[index as int].usage,
        final(s).log@ == old(s).log@.take(old(s).marks@[index as int].offset as int),
        final(changes)@ == rewind(old(changes)@, old(s).log@, old(s).marks@[index as int].offset as nat),
{
    let keep = index + 1;
    let mark = s.marks[index];
    while s.log.len() > mark.offset
        invariant
            vstd::laws_cmp::obeys_cmp::<K>(),
            mark == old(s).marks@[index as int],
            index < old(s).marks@.len(),
            valid(*old(s)),
            s.marks@ == old(s).marks@,
            s.last == old(s).last,
            mark.offset <= s.log@.len() <= old(s).log@.len(),
            s.log@ == old(s).log@.take(s.log@.len() as int),
            rewind(changes@, s.log@, mark.offset as nat)
                == rewind(old(changes)@, old(s).log@, mark.offset as nat),
        decreases s.log@.len(),
    {
        let ghost previous_map = changes@;
        let ghost previous_log = s.log@;
        let (key, previous) = s.log.pop().unwrap();
        match previous {
            Some(value) => { changes.insert(key, value); },
            None => { changes.remove(&key); },
        }
        assert(changes@ == pop(previous_map, previous_log.last()));
        assert(s.log@ =~= old(s).log@.take(s.log@.len() as int));
        assert(rewind(previous_map, previous_log, mark.offset as nat)
               == rewind(changes@, s.log@, mark.offset as nat));
    }
    s.marks.truncate(keep);
    s.usage = mark.usage;
    assert forall|i:int| 0 <= i < s.marks@.len() implies {
        let m = #[trigger] s.marks@[i];
        0 < m.sequence <= s.last && m.offset <= s.log@.len()
    } by {
        assert(s.marks@[i] == old(s).marks@[i]);
        if i < index { assert(old(s).marks@[i].offset <= old(s).marks@[index as int].offset); }
    }
}

pub open spec fn installed<K,V>(
    s: Journal<K,V>, m: Map<K,Option<V>>, key: K, value: Option<V>,
    t: Journal<K,V>, result: Map<K,Option<V>>,
) -> bool {
    &&& valid(t)
    &&& t.marks@ == s.marks@ && t.last == s.last
    &&& result == m.insert(key,value)
    &&& t.log@ == if s.marks@.len() == 0 { s.log@ } else { s.log@.push((key,before(m,key))) }
}

pub fn install<K: Ord,V>(s: &mut Journal<K,V>, changes: &mut BTreeMap<K,Option<V>>, key: K,
                        value: Option<V>, backup: Option<K>, usage: Usage)
    requires
        valid(*old(s)), vstd::laws_cmp::obeys_cmp::<K>(),
        backup == if old(s).marks@.len() == 0 { None } else { Some(key) },
        old(s).marks@.len() == 0 ==> usage.undo == 0,
    ensures
        installed(*old(s), old(changes)@, key, value, *final(s), final(changes)@),
        final(s).usage == usage,
{
    // Move the old value into the journal instead of copying its byte vector.
    let previous = changes.insert(key, value);
    if let Some(saved) = backup {
        s.log.push((saved, previous));
    }
    s.usage = usage;
}

/// Limits on private state, independent of the encoded prepare limit.
/// Byte charges include keys, values and fixed per-entry metadata. They
/// exclude allocator overhead and transient rows returned to the caller.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub keys: usize,
    pub undo_entries: usize,
    pub savepoints: usize,
    pub bytes: usize,
}

pub struct Request {
    pub keys: usize,
    pub inherited_keys: usize,
    pub inherited_bytes: usize,
    pub key_len: usize,
    pub previous: Option<usize>, // Some(0) includes a prior tombstone
    pub value_len: usize,
}

pub struct Cost {
    pub keys: u128,
    pub entries: u128,
    pub bytes: u128,
}

pub open spec fn old_size(r: Request) -> int {
    match r.previous {
        Some(n) => 128 + r.key_len + n,
        None => 0,
    }
}

pub open spec fn undo_size(r: Request) -> int {
    if r.previous is Some { old_size(r) } else { 128 + r.key_len }
}

pub open spec fn live_after(u: Usage, r: Request) -> int {
    u.live - old_size(r) + 128 + r.key_len + r.value_len
}

pub open spec fn undo_after<K,V>(s: Journal<K,V>, r: Request) -> int {
    s.usage.undo + if s.marks@.len() > 0 { undo_size(r) } else { 0 }
}

pub open spec fn fits<K,V>(s: Journal<K,V>, r: Request, l: Limits) -> bool {
    &&& old_size(r) <= s.usage.live
    &&& r.keys + r.inherited_keys + (if r.previous is None { 1int } else { 0int }) <= l.keys
    &&& s.log@.len() + (if s.marks@.len() != 0 { 1int } else { 0int }) <= l.undo_entries
    &&& live_after(s.usage,r) + undo_after(s,r) + r.inherited_bytes <= l.bytes
}

// Use a wider type throughout the admission check. Saturation at usize::MAX
// could otherwise admit a wrapped plan with an unlimited byte budget.
pub fn budget<K,V>(s: &Journal<K,V>, r: Request, l: Limits) -> (out: Result<Usage,Cost>)
    ensures
        out is Ok <==> fits(*s,r,l),
        match out {
            Ok(u) => {
                &&& u.live == live_after(s.usage,r)
                &&& u.undo == undo_after(*s,r)
                &&& u.live + u.undo + r.inherited_bytes <= l.bytes
                &&& valid(*s) && s.marks@.len() == 0 ==> u.undo == 0
            },
            Err(_) => true,
        },
{
    let base = 128u128 + r.key_len as u128;
    let (old, logged, new_key) = match r.previous {
        None => (0u128, base, 1u128),
        Some(n) => (base + n as u128, base + n as u128, 0u128),
    };
    let save = !s.marks.is_empty();
    let keys = r.keys as u128 + r.inherited_keys as u128 + new_key;
    let entries = s.log.len() as u128 + if save { 1 } else { 0 };
    let undo = s.usage.undo as u128 + if save { logged } else { 0 };
    let gross = s.usage.live as u128 + base + r.value_len as u128;
    if old > s.usage.live as u128 { return Err(Cost { keys, entries, bytes: gross }); }
    let live = gross - old;
    let bytes = live + undo + r.inherited_bytes as u128;
    if keys > l.keys as u128 || entries > l.undo_entries as u128 || bytes > l.bytes as u128 {
        return Err(Cost { keys, entries, bytes });
    }
    Ok(Usage { live: live as usize, undo: undo as usize })
}

pub fn healthy<E>(failed: &Option<E>) -> (out: Result<(), &E>)
    ensures match out {
        Ok(_) => *failed is None,
        Err(e) => *failed == Some(*e),
    }
{
    match failed {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub enum MarkError { Inactive, Exhausted }

pub open spec fn closed<K,V>(
    s: Journal<K,V>, m: Map<K,Option<V>>, epoch: u64,
    t: Journal<K,V>, result: Map<K,Option<V>>, next: u64,
    i: int, rollback_to: bool,
) -> bool {
    let mark = s.marks@[i];
    &&& valid(t)
    &&& t.last == s.last
    &&& if rollback_to {
        &&& next == epoch + 1
        &&& t.marks@ == s.marks@.take(i + 1)
        &&& t.log@ == s.log@.take(mark.offset as int)
        &&& t.usage == mark.usage
        &&& result == rewind(m, s.log@, mark.offset as nat)
    } else {
        &&& next == epoch
        &&& t.marks@ == s.marks@.take(i)
        &&& t.usage.live == s.usage.live
        &&& i != 0 ==> t.log@ == s.log@ && t.usage == s.usage
        &&& result == m
    }
}

pub fn finish_mark<K: Ord,V>(
    s: &mut Journal<K,V>, changes: &mut BTreeMap<K,Option<V>>, epoch: &mut u64,
    ours: bool, sequence: u64, rollback_to: bool,
) -> (out: Result<usize,MarkError>)
    requires valid(*old(s)), vstd::laws_cmp::obeys_cmp::<K>(),
    ensures
        match out {
            Ok(i) => {
                &&& ours && i < old(s).marks@.len() && old(s).marks@[i as int].sequence == sequence
                &&& closed(*old(s), old(changes)@, *old(epoch), *final(s), final(changes)@,
                           *final(epoch), i as int, rollback_to)
            },
            Err(e) => {
                &&& *final(s) == *old(s) && final(changes)@ == old(changes)@ && *final(epoch) == *old(epoch)
                &&& match e {
                    MarkError::Inactive => !ours || forall|i:int| 0 <= i < old(s).marks@.len()
                        ==> #[trigger] old(s).marks@[i].sequence != sequence,
                    MarkError::Exhausted => rollback_to && *old(epoch) == u64::MAX,
                }
            },
        },
{
    let index = match find(s.marks.as_slice(), ours, sequence) {
        None => return Err(MarkError::Inactive),
        Some(i) => i,
    };
    if rollback_to {
        if !advance(epoch) { return Err(MarkError::Exhausted); }
        rollback(s, changes, index);
    } else {
        release(s, index);
    }
    Ok(index)
}

// Provider contract for ordinary staged sessions. Each call appends its
// actual reply to a ghost trace. No successful outcome is required.
#[cfg(verus_keep_ghost)]
pub ghost enum Call<E> {
    Validate(Result<(),E>),
    Flush(Result<(),E>),
    Commit(Result<(),E>),
    Rollback(Result<(),E>),
}

pub trait Completion<E> {
    spec fn calls(&self) -> Seq<Call<E>>;

    fn validate_attempt(&mut self) -> (out: Result<(),E>)
        requires old(self).calls().len() == 0,
        ensures final(self).calls() == old(self).calls().push(Call::Validate(out));

    fn flush_attempt(&mut self) -> (out: Result<(),E>)
        requires old(self).calls().len() == 1, validated(old(self).calls()[0]),
        ensures final(self).calls() == old(self).calls().push(Call::Flush(out));

    fn commit_attempt(&mut self) -> (out: Result<(),E>)
        requires old(self).calls().len() == 2, validated(old(self).calls()[0]),
            match old(self).calls()[1] { Call::Flush(Ok(_)) => true, _ => false },
        ensures final(self).calls() == old(self).calls().push(Call::Commit(out));

    fn rollback_attempt(&mut self) -> (out: Result<(),E>)
        requires
            old(self).calls().len() == 0 || failed_prefix(old(self).calls()),
        ensures final(self).calls() == old(self).calls().push(Call::Rollback(out));
}

pub open spec fn validated<E>(e: Call<E>) -> bool {
    match e { Call::Validate(Ok(_)) => true, _ => false }
}

pub open spec fn failed_prefix<E>(log: Seq<Call<E>>) -> bool {
    (log.len() == 1 && match log[0] { Call::Validate(Err(_)) => true, _ => false })
    || (log.len() == 2 && validated(log[0])
        && match log[1] { Call::Flush(Err(_)) => true, _ => false })
}

pub open spec fn tagged<E,I>(result: Result<(),E>, id: I) -> Result<(),(E,I)> {
    match result { Ok(()) => Ok(()), Err(e) => Err((e,id)) }
}

pub open spec fn abort_result<E,I>(call: Call<E>, prior: E, id: I, out: Result<(),(E,I)>) -> bool {
    match call {
        Call::Rollback(Ok(())) => out == Err((prior,id)),
        Call::Rollback(Err(cleanup)) => out == Err((cleanup,id)),
        _ => false,
    }
}

// Covers every reply, including UnknownCommit. A terminal error cannot
// manufacture another provider operation, change its identity or be hidden.
pub open spec fn completed<E,I>(log: Seq<Call<E>>, commit: bool, id: I, out: Result<(),(E,I)>) -> bool {
    if !commit {
        log.len() == 1 && match log[0] {
            Call::Rollback(result) => out == tagged(result,id),
            _ => false,
        }
    } else {
        log.len() >= 2 && match log[0] {
            Call::Validate(Err(e)) => log.len() == 2 && abort_result(log[1],e,id,out),
            Call::Validate(Ok(())) => log.len() == 3 && match log[1] {
                Call::Flush(Err(e)) => abort_result(log[2],e,id,out),
                Call::Flush(Ok(())) => match log[2] {
                    Call::Commit(result) => out == tagged(result,id),
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        }
    }
}

pub fn complete<P: Completion<E>, E, I>(provider: &mut P, commit: bool, id: I)
    -> (out: Result<(),(E,I)>)
    requires old(provider).calls().len() == 0,
    ensures completed(final(provider).calls(),commit,id,out),
{
    let result = if commit {
        let validation = provider.validate_attempt();
        let staged = match validation {
            Ok(()) => provider.flush_attempt(),
            Err(e) => Err(e),
        };
        match staged {
            Ok(()) => provider.commit_attempt(),
            Err(operation) => match provider.rollback_attempt() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(cleanup),
            },
        }
    } else {
        provider.rollback_attempt()
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err((error,id)),
    }
}
}
