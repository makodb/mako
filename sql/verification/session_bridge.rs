//! Refinement at the logical session boundary. A provider's result still
//! has to describe its own attempt, reader and durable decision faithfully.
use crate::sql_verified as exec_sql;
use crate::transaction::*;
use crate::refinement::*;
use crate::protocol::*;
use crate::two_phase::Decision;
use mako_kv::ErrorKind;
use vstd::prelude::*;

verus! {

pub type ProviderToken = (Attempt,u64);
pub type Binding = exec_sql::Mark<ProviderToken>;

pub open spec fn bound(tx: Tx, marks: Seq<Binding>) -> bool {
    &&& marks.len() == tx.stack.len()
    &&& forall|i: int| 0 <= i < marks.len() ==> {
        let m = #[trigger] marks[i];
        &&& m.1.is_some() && m.1.unwrap().0 == tx.id
        &&& tx.stack[i].mark == (tx.id,m.1.unwrap().1 as nat)
    }
    &&& forall|i: int,j: int| 0 <= i < j < marks.len() ==>
        #[trigger] marks[i].0 < #[trigger] marks[j].0
}

// A SQL ID chooses precisely the live provider token. On provider success,
// truncation agrees with the model for every key, including tombstones.
pub fn lookup(marks: &[Binding], id: u64, rollback: bool, Ghost(tx): Ghost<Tx>, Ghost(q): Ghost<Key>)
    -> (r: Option<(usize,Option<ProviderToken>)>)
    requires well_formed(tx), !tx.poisoned, bound(tx,marks@),
    ensures
        r.is_none() <==> forall|i: int| 0 <= i < marks@.len() ==> #[trigger] marks@[i].0 != id,
        r.is_some() ==> {
            let (cut,t) = r.unwrap();
            let i = cut as int - if rollback { 1int } else { 0int };
            let y = if rollback { undo(tx,i) } else { release(tx,i) };
            &&& t.is_some() && t.unwrap().0 == tx.id && marks@[i] == (id,t)
            &&& active(tx,i,(tx.id,t.unwrap().1 as nat))
            &&& y.stack.len() == cut && well_formed(y)
            &&& bound(y,marks@.take(cut as int))
            &&& overlay(y.base,y.writes,q) ==
                get(if rollback { tx.stack[i].image } else { tx.image },q)
        },
{
    let r = exec_sql::select_mark(marks,id,rollback);
    proof {
        if let Some((cut,token)) = r {
            let i = cut as int - if rollback { 1int } else { 0int };
            let m = tx.stack[i].mark;
            assert(marks@[i] == (id,token));
            assert(marks@[i].0 == id);
            assert(!(forall|j: int| 0 <= j < marks@.len() ==> #[trigger] marks@[j].0 != id));
            if rollback {
                step(tx,Command::RollbackTo(i,m),undo(tx,i));
                assert(overlay(tx.base,tx.stack[i].writes,q) == get(tx.stack[i].image,q));
            } else {
                step(tx,Command::Release(i,m),release(tx,i));
                assert(overlay(tx.base,tx.writes,q) == get(tx.image,q));
            }
        }
    }
    r
}

// Replacing a retained reader requires one fresh provider token per SQL
// mark. Failed allocation preserves every old binding, including aliases.
pub fn upgrade(marks: &mut [Binding], fresh: &[ProviderToken], Ghost(tx): Ghost<Tx>) -> (ok: bool)
    requires well_formed(tx), tx.stack.len() == fresh@.len(),
        forall|i: int| 0 <= i < fresh@.len() ==> #[trigger] fresh@[i].0 == tx.id
            && tx.stack[i].mark == (tx.id,fresh@[i].1 as nat),
        forall|i: int,j: int| 0 <= i < j < old(marks)@.len() ==>
            #[trigger] old(marks)@[i].0 < #[trigger] old(marks)@[j].0,
    ensures ok ==> bound(tx,final(marks)@),
        !ok ==> final(marks)@ == old(marks)@ && old(marks)@.len() != tx.stack.len(),
{
    exec_sql::bind_marks(marks,fresh)
}

// Drive the actual four-way Mako completion dispatch and its SQL bookkeeping.
// Only an admitted writer can enter this path. The provider's response
// relation is a premise at the trait implementation boundary.
pub fn finish_writer<W: exec_sql::Writer<R,E>,R,E>(
    w: W,commit: bool,keep: bool,exclusion: bool,wrote: bool,
) -> (out: (exec_sql::Source<W,R>, Result<(),E>, exec_sql::Effects))
    requires !(exclusion && !wrote && keep),
    ensures
        !(out.0 is Active),
        !keep ==> out.0 is Empty,
        w.completed(commit && (!exclusion || wrote),keep,exec_sql::reader(out.0),out.1),
        out.2.published <==> commit && (!exclusion || wrote) && out.1.is_ok(),
        out.2.begun <==> out.0 is Retained,
{
    let plan = exec_sql::finish_plan(commit,keep,exclusion,wrote);
    let (next,rc) = exec_sql::finish_source(exec_sql::Source::Active(w),plan);
    let effects = exec_sql::effects(plan,commit,rc.is_ok(),matches!(&next,exec_sql::Source::Empty));
    (next,rc,effects)
}

// Cleanup following an uncertain operation cannot change the original
// identity or authorize the abort view. A committed failure selects the
// commit view even though no local publication can be acknowledged.
pub fn protect_original(id: Attempt,cleanup: Attempt,uncertain: bool,Ghost(tx): Ghost<Tx>)
    -> (out: Option<Attempt>)
    requires well_formed(tx), tx.id == id, !tx.poisoned,
    ensures out == Some(tx.id),
        uncertain ==> publication(tx,knowledge(Reply::UnknownCommit)).is_none(),
        !uncertain ==> atomic_view(tx,knowledge(Reply::CommittedFailure)),
{
    let mut last = None;
    let mut blocked = false;
    let kind = if uncertain { ErrorKind::UnknownCommit } else { ErrorKind::CommittedFailure };
    exec_sql::diagnose(&mut last,&mut blocked,id,kind);
    exec_sql::diagnose(&mut last,&mut blocked,cleanup,ErrorKind::UnknownCommit);
    proof { atomic_decision(tx,Decision::Commit); }
    last
}

// The same ErrorKind drives the KV continuation, connection fence, C
// diagnostic and permission to resolve. Only uncertainty admits a lookup.
pub fn classify(kind: ErrorKind, id: Attempt) -> (out: (Option<bool>, bool, i32, Option<Attempt>))
    ensures
        out.0.is_none() <==> out.2 == 9,
        out.3.is_some() <==> out.0.is_none(),
        out.3.is_some() ==> out.3.unwrap() == id,
        out.0 == Some(true) <==> out.2 == 10,
        out.1 <==> out.2 == 9 || out.2 == 10,
        out.0 == Some(false) <==> !out.1,
{
    let decision = crate::error_kind::terminal(true,Some(kind));
    let code = crate::capi_verified::error_code(Some(kind));
    let mut last = None;
    let mut blocked = false;
    exec_sql::diagnose(&mut last,&mut blocked,id,kind);
    let resolve = match crate::capi_verified::original(code,last,Some(())) {
        Ok((who,_)) => Some(who),
        Err(_) => None,
    };
    (decision,blocked,code,resolve)
}

} // verus!
