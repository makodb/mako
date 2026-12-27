//! Executable boundary between the Turso logical session and Mako KV.
//! Cargo and the SQL verification gate compile this same module.
use mako_kv::ErrorKind;
use vstd::prelude::*;

verus! {

pub open spec fn common(a: Seq<u8>, b: Seq<u8>, n: int) -> bool {
    0 <= n <= a.len() && n <= b.len() &&
        forall|i: int| 0 <= i < n ==> #[trigger] a[i] == #[trigger] b[i]
}

pub open spec fn starts(key: Seq<u8>, prefix: Seq<u8>) -> bool {
    common(key,prefix,prefix.len() as int)
}

// First differing byte, including a proper prefix on the left.
pub open spec fn less(a: Seq<u8>, b: Seq<u8>) -> bool {
    exists|i: int| #[trigger] common(a,b,i) && i < b.len() && (i == a.len() || a[i] < b[i])
}

pub open spec fn trailing_ff(p: Seq<u8>, n: int) -> bool {
    0 <= n <= p.len() && forall|i: int| n <= i < p.len() ==> #[trigger] p[i] == 255
}

pub open spec fn boundary(p: Seq<u8>, end: Option<Seq<u8>>) -> bool {
    match end {
        Some(e) => {
            let i = e.len() - 1;
            common(e,p,i) && i < p.len() && e[i] == p[i] + 1 && trailing_ff(p,i+1)
        },
        None => trailing_ff(p,0),
    }
}

pub open spec fn in_range(k: Seq<u8>, p: Seq<u8>, end: Option<Seq<u8>>) -> bool {
    !less(k,p) && (end.is_none() || less(k,end.unwrap()))
}

proof fn maximal_suffix(k: Seq<u8>, p: Seq<u8>, n: int)
    requires common(k,p,n), trailing_ff(p,n), !less(k,p),
    ensures starts(k,p),
    decreases p.len() - n,
{
    if n < p.len() {
        assert(n < k.len() && k[n] == p[n]);
        assert(common(k,p,n+1));
        maximal_suffix(k,p,n+1);
    }
}

// Exact isolation, including the empty prefix and an all-0xff namespace.
pub proof fn prefix_isolation(k: Seq<u8>, p: Seq<u8>, end: Option<Seq<u8>>)
    requires boundary(p,end),
    ensures in_range(k,p,end) <==> starts(k,p),
{
    if starts(k,p) {
        if less(k,p) {
            let j = choose|j: int| #[trigger] common(k,p,j) && j < p.len()
                && (j == k.len() || k[j] < p[j]);
            assert(k[j] == p[j]);
        }
        if let Some(e) = end {
            let i = e.len() - 1;
            assert forall|x: int| 0 <= x < i implies #[trigger] k[x] == #[trigger] e[x]
                by { assert(k[x] == p[x]); }
            assert(common(k,e,i));
            assert(k[i] < e[i]);
        }
    } else if in_range(k,p,end) {
        if let Some(e) = end {
            let j = choose|j: int| #[trigger] common(k,e,j) && j < e.len()
                && (j == k.len() || k[j] < e[j]);
            assert forall|x: int| 0 <= x < j implies #[trigger] k[x] == #[trigger] p[x]
                by { assert(k[x] == e[x]); }
            assert(common(k,p,j));
            assert(j < k.len() && k[j] >= p[j]);
            assert(j == e.len()-1);
            assert(k[j] == p[j]);
            assert(common(k,p,j+1));
            maximal_suffix(k,p,j+1);
        } else {
            maximal_suffix(k,p,0);
        }
    }
}

pub open spec fn as_seq(end: Option<Vec<u8>>) -> Option<Seq<u8>> {
    match end { Some(v) => Some(v@), None => None }
}

// The upper endpoint is exclusive. Increment the last non-maximal
// byte and discard the saturated suffix. None denotes unbounded.
pub fn upper_bound(prefix: Vec<u8>) -> (out: Option<Vec<u8>>)
    ensures boundary(prefix@,as_seq(out)),
        forall|k: Seq<u8>| #[trigger] in_range(k,prefix@,as_seq(out)) <==> starts(k,prefix@),
{
    let mut end = prefix;
    loop
        invariant
            common(end@,prefix@,end.len() as int),
            trailing_ff(prefix@,end.len() as int),
        decreases end.len(),
    {
        let Some(last) = end.pop() else {
            proof {
                assert(trailing_ff(prefix@,0));
                assert forall|k: Seq<u8>| #[trigger] in_range(k,prefix@,None)
                    <==> starts(k,prefix@) by { prefix_isolation(k,prefix@,None); }
            }
            return None;
        };
        if last < 255 {
            end.push(last + 1);
            proof {
                assert(boundary(prefix@,Some(end@)));
                assert forall|k: Seq<u8>| #[trigger] in_range(k,prefix@,Some(end@))
                    <==> starts(k,prefix@) by { prefix_isolation(k,prefix@,Some(end@)); }
            }
            return Some(end);
        }
        assert(last == 255);
    }
}

// SQL savepoint IDs, write generations and per-attempt allocation
// counters must fail on exhaustion rather than reusing an older identity.
pub fn advance(counter: &mut u64) -> (out: Option<u64>)
    ensures
        out.is_some() <==> *old(counter) < u64::MAX,
        out.is_some() ==> out.unwrap() == *final(counter)
            && *final(counter) == *old(counter) + 1,
        out.is_none() ==> *final(counter) == *old(counter),
{
    if *counter == u64::MAX { return None; }
    *counter += 1;
    Some(*counter)
}

pub type Mark<T> = (u64,Option<T>);

// The old reader is still live during writer admission. Install the
// replacement tokens as one operation only after all allocations succeed.
pub fn bind_marks<T: Copy>(marks: &mut [Mark<T>], fresh: &[T]) -> (ok: bool)
    ensures
        ok <==> old(marks)@.len() == fresh@.len(),
        final(marks)@.len() == old(marks)@.len(),
        !ok ==> final(marks)@ == old(marks)@,
        ok ==> forall|i: int| 0 <= i < fresh@.len() ==>
            #[trigger] final(marks)@[i] == (old(marks)@[i].0, Some(fresh@[i])),
{
    if marks.len() != fresh.len() { return false; }
    let mut i = 0;
    while i < marks.len()
        invariant
            marks@.len() == old(marks)@.len() == fresh@.len(),
            0 <= i <= marks.len(),
            forall|j: int| 0 <= j < i ==>
                #[trigger] marks@[j] == (old(marks)@[j].0, Some(fresh@[j])),
            forall|j: int| i <= j < marks@.len() ==> #[trigger] marks@[j] == old(marks)@[j],
        decreases marks.len() - i,
    {
        let id = marks[i].0;
        marks[i] = (id,Some(fresh[i]));
        i += 1;
    }
    true
}

pub open spec fn selected<T>(marks: Seq<Mark<T>>, id: u64, rollback: bool,
                              out: Option<(usize,Option<T>)>) -> bool {
    match out {
        None => forall|i: int| 0 <= i < marks.len() ==> #[trigger] marks[i].0 != id,
        Some((cut,token)) => {
            let index = cut as int - (if rollback { 1int } else { 0int });
            &&& 0 <= index < marks.len()
            &&& cut <= marks.len()
            &&& marks[index] == (id,token)
            &&& forall|i: int| 0 <= i < index ==> #[trigger] marks[i].0 != id
        },
    }
}

// Return the provider token and the length to keep AFTER the provider
// succeeds. A lookup itself never mutates the SQL stack.
pub fn select_mark<T: Copy>(marks: &[Mark<T>], id: u64, rollback: bool)
    -> (out: Option<(usize,Option<T>)>)
    ensures selected(marks@,id,rollback,out),
{
    let mut i = 0;
    while i < marks.len()
        invariant
            i <= marks.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] marks@[j].0 != id,
        decreases marks.len() - i,
    {
        let (current, token) = marks[i];
        if current == id {
            let cut = if rollback { i + 1 } else { i };
            return Some((cut, token));
        }
        i += 1;
    }
    None
}

pub fn earliest<T: Copy>(marks: &[Mark<T>]) -> (out: Option<T>)
    ensures match out {
        Some(t) => exists|i: int| 0 <= i < marks.len() && #[trigger] marks@[i].1 == Some(t)
            && forall|j: int| 0 <= j < i ==> #[trigger] marks@[j].1.is_none(),
        None => forall|i: int| 0 <= i < marks.len() ==> #[trigger] marks@[i].1.is_none(),
    },
{
    let mut i = 0;
    while i < marks.len()
        invariant
            i <= marks.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] marks@[j].1.is_none(),
        decreases marks.len() - i,
    {
        if let Some(token) = marks[i].1 {
            return Some(token);
        }
        i += 1;
    }
    None
}

// A deferred read-only lock owner must stay active until its last reader
// exits. It has no user changes to publish on that last close.
#[derive(Clone,Copy)]
pub struct Finish {
    pub hold: bool,
    pub publish: bool,
    pub keep: bool,
}

pub fn finish_plan(commit: bool, keep: bool, exclusion: bool, wrote: bool) -> (p: Finish)
    ensures
        p.keep == keep,
        p.hold <==> exclusion && !wrote && keep,
        p.publish <==> commit && (!exclusion || wrote),
        p.hold ==> !p.publish && p.keep,
{
    let pending_reader = exclusion && !wrote;
    Finish { hold: pending_reader && keep, publish: commit && !pending_reader, keep }
}

#[derive(Default)]
pub enum Source<W,R> {
    #[default]
    Empty,
    Active(W),
    Retained(R),
}

// The four provider calls consume the original writer. The completion
// predicate relates that writer, the operation, retained lease and result.
// The concrete provider must establish this relation even on error.
pub trait Writer<R,E>: Sized {
    spec fn completed(self, publish: bool, keep: bool, reader: Option<R>, result: Result<(),E>) -> bool;

    fn commit(self) -> (res: Result<(),E>)
        ensures self.completed(true,false,None,res);
    fn rollback(self) -> (res: Result<(),E>)
        ensures self.completed(false,false,None,res);
    fn commit_retaining(self) -> (res: (Option<R>,Result<(),E>))
        ensures self.completed(true,true,res.0,res.1);
    fn rollback_retaining(self) -> (res: (Option<R>,Result<(),E>))
        ensures self.completed(false,true,res.0,res.1);
}

pub open spec fn reader<W,R>(s: Source<W,R>) -> Option<R> {
    match s { Source::Retained(r) => Some(r), _ => None }
}

pub open spec fn completion<W: Writer<R,E>,R,E>(s: Source<W,R>, p: Finish,
            next: Source<W,R>, result: Result<(),E>) -> bool {
    &&& !(next is Active)
    &&& !p.keep ==> next is Empty
    &&& match s {
        Source::Empty => next is Empty && result == Ok(()),
        Source::Retained(r) => result == Ok(())
            && (p.keep ==> next == Source::<W,R>::Retained(r)),
        Source::Active(w) => w.completed(p.publish,p.keep,reader(next),result),
    }
}

pub fn finish_source<W: Writer<R,E>,R,E>(s: Source<W,R>, p: Finish)
    -> (out: (Source<W,R>,Result<(),E>))
    requires !p.hold,
    ensures completion(s,p,out.0,out.1),
{
    match s {
        Source::Empty => (Source::Empty, Ok(())),
        Source::Retained(r) => (if p.keep { Source::Retained(r) } else { Source::Empty }, Ok(())),
        Source::Active(w) if p.keep => {
            let (lease,result) = if p.publish { w.commit_retaining() } else { w.rollback_retaining() };
            let next = match lease { Some(r) => Source::Retained(r), None => Source::Empty };
            (next,result)
        },
        Source::Active(w) => {
            let result = if p.publish { w.commit() } else { w.rollback() };
            (Source::Empty,result)
        },
    }
}

// These effects concern the local cache, not the durable outcome. A lost
// reply cannot authorize a publication or reuse of the old session.
pub struct Effects {
    pub published: bool,
    pub begun: bool,
    pub observed: bool,
}

pub fn effects(p: Finish, commit: bool, success: bool, empty: bool) -> (out: Effects)
    ensures
        out.published == (p.publish && success),
        out.begun == (p.keep && !empty),
        out.observed == (commit && success),
{
    Effects { published: p.publish && success, begun: p.keep && !empty, observed: commit && success }
}

// Keep the first terminal authority even when a subsequent cleanup fails.
pub fn diagnose<E>(last: &mut Option<E>, blocked: &mut bool, e: E,
                    kind: ErrorKind)
    requires *old(blocked) ==> old(last).is_some(),
    ensures
        *final(blocked) == (*old(blocked) || kind == ErrorKind::UnknownCommit
            || kind == ErrorKind::CommittedFailure),
        *final(last) == (if *old(blocked) { *old(last) } else { Some(e) }),
        *final(blocked) ==> final(last).is_some(),
{
    if !*blocked {
        *last = Some(e);
        *blocked = matches!(kind, ErrorKind::UnknownCommit | ErrorKind::CommittedFailure);
    }
}

} // verus!
