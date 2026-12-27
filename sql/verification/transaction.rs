//! SQL transactions use one attempt and one overlay across all attached
//! catalogs. This model factors private savepoints from durable decisions.
use vstd::prelude::*;
use crate::storage::*;
use crate::refinement::*;

verus! {
pub type Attempt = (u32,u32,u64,u64);
pub type Token = (Attempt,nat);

pub struct Save {
    pub mark: Token,
    pub image: Image,
    pub writes: Delta,
}

pub struct Tx {
    pub id: Attempt,
    pub initial: Image,
    pub base: Base,
    pub image: Image,
    pub writes: Delta,
    pub stack: Seq<Save>,
    pub next: nat,
    pub epoch: nat,
    pub poisoned: bool,
}

pub open spec fn begin(id: Attempt,s: Image,b: Base) -> Tx {
    Tx {id, initial: s, base: b, image: s, writes: empty(),
        stack: Seq::empty(), next: 1, epoch: 0, poisoned: false}
}

pub open spec fn well_formed(tx: Tx) -> bool {
    &&& snapshot(tx.base,tx.initial)
    &&& represents(tx.image,tx.base,tx.writes)
    &&& forall|i: int| 0 <= i < tx.stack.len() ==> {
        let m = #[trigger] tx.stack[i];
        m.mark.0 == tx.id && m.mark.1 < tx.next && represents(m.image,tx.base,m.writes)
    }
    &&& forall|i: int,j: int| 0 <= i < j < tx.stack.len() ==>
        #[trigger] tx.stack[i].mark.1 < #[trigger] tx.stack[j].mark.1
}

pub proof fn begin_valid(id: Attempt,s: Image,b: Base)
    requires snapshot(b,s),
    ensures well_formed(begin(id,s,b)),
{
    begin_snapshot(s,b);
}

pub open spec fn save(tx: Tx) -> Tx {
    let m = Save { mark: (tx.id,tx.next), image: tx.image, writes: tx.writes };
    Tx { stack: tx.stack.push(m), next: tx.next + 1, ..tx }
}

pub open spec fn active(tx: Tx,i: int,m: Token) -> bool {
    0 <= i < tx.stack.len() && tx.stack[i].mark == m
}

pub open spec fn undo(tx: Tx,i: int) -> Tx {
    let m = tx.stack[i];
    Tx { stack: tx.stack.take(i+1), image: m.image, writes: m.writes, epoch: tx.epoch+1, ..tx }
}

pub open spec fn release(tx: Tx,i: int) -> Tx {
    Tx { stack: tx.stack.take(i), ..tx }
}

pub open spec fn change(tx: Tx,t: Tree,k: int,v: Option<Record>) -> Tx {
    Tx { image: dml(tx.image,t,k,v), writes: stage(tx.image,tx.writes,t,k,v),
        epoch: tx.epoch+1, ..tx }
}

pub open spec fn schema(tx: Tx,t: Tree,u: Option<Table>) -> Tx {
    Tx { image: ddl(tx.image,t,u), writes: stage_ddl(tx.image,tx.writes,t,u),
        epoch: tx.epoch+1, ..tx }
}

// Reject is pre-admission, including inactive marks. mutate_target advances
// the cursor generation before validation and budget checks, so even a
// rejected write can invalidate cursors. Cleanup failure forbids commit.
pub enum Command {
    Savepoint,
    RollbackTo(int,Token),
    Release(int,Token),
    Row(Tree,int,Option<Record>),
    Schema(Tree,Option<Table>),
    Reject,
    RejectedWrite,
    Poison,
}

pub open spec fn transition(x: Tx,c: Command,y: Tx) -> bool {
    !x.poisoned && match c {
        Command::Savepoint => y == save(x),
        Command::RollbackTo(i,m) => active(x,i,m) && y == undo(x,i),
        Command::Release(i,m) => active(x,i,m) && y == release(x,i),
        Command::Row(t,k,v) => dml_allowed(x.image,t,k,v) && y == change(x,t,k,v),
        Command::Schema(t,u) => ddl_allowed(x.image,t,u) && y == schema(x,t,u),
        Command::Reject => y == x,
        Command::RejectedWrite => y == Tx { epoch: x.epoch+1, ..x },
        Command::Poison => y == Tx { poisoned: true, ..x },
    }
}

pub proof fn step(x: Tx,c: Command,y: Tx)
    requires well_formed(x), transition(x,c,y),
    ensures well_formed(y), y.id == x.id, y.base == x.base, y.initial == x.initial,
        y.next >= x.next, y.epoch >= x.epoch,
{
    match c {
        Command::Row(t,k,v) => { row_refines(x.image,x.base,x.writes,t,k,v); },
        Command::Schema(t,u) => { ddl_refines(x.image,x.base,x.writes,t,u); },
        Command::Savepoint => {
            assert forall|i: int,j: int| 0 <= i < j < y.stack.len() implies
                #[trigger] y.stack[i].mark.1 < #[trigger] y.stack[j].mark.1 by {
                assert(y.stack[i] == x.stack[i]);
                if j < x.stack.len() { assert(y.stack[j] == x.stack[j]); }
            }
        },
        _ => {},
    }
}

pub proof fn rejected_write_invalidates_cursor(x: Tx,y: Tx,q: Key)
    requires well_formed(x), transition(x,Command::RejectedWrite,y),
    ensures y.epoch > x.epoch, y.stack == x.stack, y.image == x.image,
        overlay(y.base,y.writes,q) == get(x.image,q),
{
    assert(overlay(x.base,x.writes,q) == get(x.image,q));
}

pub open spec fn run(states: Seq<Tx>, commands: Seq<Command>) -> bool {
    states.len() == commands.len()+1 && well_formed(states[0])
    && forall|i: int| 0 <= i < commands.len() ==>
        transition(states[i], #[trigger] commands[i], states[i+1])
}

pub proof fn reachable(states: Seq<Tx>, commands: Seq<Command>, i: int)
    requires run(states,commands), 0 <= i < states.len(),
    ensures well_formed(states[i]), states[i].initial == states[0].initial,
        states[i].id == states[0].id, states[i].base == states[0].base,
    decreases i,
{
    if i > 0 {
        reachable(states,commands,i-1);
        step(states[i-1],commands[i-1],states[i]);
    }
}

pub proof fn rollback_disables_inner_handles(x: Tx, i: int, m: Token, j: int, q: Key)
    requires well_formed(x), active(x,i,m), i < j < x.stack.len(),
    ensures
        active(undo(x,i),i,m),
        overlay(x.base,undo(x,i).writes,q) == get(x.stack[i].image,q),
        undo(x,i).epoch > x.epoch,
        forall|k: int| !active(save(undo(x,i)),k,x.stack[j].mark),
        forall|k: int| !active(release(x,i),k,m),
{
    let y = undo(x,i);
    assert(overlay(x.base,x.stack[i].writes,q) == get(x.stack[i].image,q));
    assert forall|k: int| !active(save(y),k,x.stack[j].mark) by {
        if 0 <= k <= i {
            assert(x.stack[k].mark.1 < x.stack[j].mark.1);
        }
    }
    assert forall|k: int| !active(release(x,i),k,m) by {
        if 0 <= k < i { assert(x.stack[k].mark.1 < x.stack[i].mark.1); }
    }
}

// Statement ABORT rolls back the private mark then releases it. FAIL
// retains prior successful changes. ROLLBACK discards the whole attempt.
pub enum Policy { Abort, Fail, Rollback }
pub open spec fn failed(x: Tx,i: int,policy: Policy) -> Option<Tx> {
    match policy {
        Policy::Abort => Some(release(undo(x,i),i)),
        Policy::Fail => Some(release(x,i)),
        Policy::Rollback => None,
    }
}

pub proof fn statement_failure(x: Tx,i: int,m: Token,q: Key)
    requires well_formed(x), !x.poisoned, active(x,i,m),
    ensures
        well_formed(failed(x,i,Policy::Abort).unwrap()),
        well_formed(failed(x,i,Policy::Fail).unwrap()),
        overlay(x.base,failed(x,i,Policy::Abort).unwrap().writes,q) == get(x.stack[i].image,q),
        overlay(x.base,failed(x,i,Policy::Fail).unwrap().writes,q) == get(x.image,q),
        failed(x,i,Policy::Rollback).is_none(),
{
    step(x,Command::RollbackTo(i,m),undo(x,i));
    step(undo(x,i),Command::Release(i,m),release(undo(x,i),i));
    step(x,Command::Release(i,m),release(x,i));
}
} // verus!
