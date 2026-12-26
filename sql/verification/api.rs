//! Cross-layer obligations for a DML statement in an explicit transaction.
//! Compilation, the chosen conflict policy and callback results are inputs.
use vstd::prelude::*;
use crate::connection as db;
use crate::transfer as io;
use crate::statements as stmt;
use crate::storage::*;
use crate::refinement::*;
use crate::transaction::*;
use crate::protocol::*;
use crate::two_phase::Decision;

verus! {

// The dispatcher supplies the statement's decoded role, owner and active
// storage attempt. DONE alone does not identify a COMMIT instruction.
pub enum Operation { DmlAbort, Commit, Abandon }
pub struct Dispatch {
    pub owner: nat,
    pub stmt: nat,
    pub id: Attempt,
    pub op: Operation,
}

pub open spec fn dispatched(e: Dispatch,c: db::Connection,s: stmt::Stmt,tx: Tx,op: Operation) -> bool {
    e.owner == c.owner && s.db == c.owner && e.stmt == s.id && e.id == tx.id && e.op == op
}

// ABORT (as distinct from FAIL or a whole transaction ROLLBACK) consumes
// the private statement mark. The explicit transaction and bindings survive.
pub proof fn failed_statement(
    e: Dispatch,c: db::Connection,s: stmt::Stmt,p: stmt::Plan,rebuilt: bool,code: int,callback: bool,
    after: stmt::Stmt,rc: int,x: Tx,i: int,m: Token,q: Key)
    requires db::live(c), !c.autocommit, s.db == c.owner,
        dispatched(e,c,s,x,Operation::DmlAbort),
        stmt::sqlite3_step(s,p,rebuilt,stmt::Outcome::Failed { code,callback },c.extended,after,rc),
        well_formed(x), !x.poisoned, active(x,i,m),
    ensures ({
        let y = failed(x,i,Policy::Abort).unwrap();
        &&& stmt::failure(rc) && after.error == code && after.db == c.owner
        &&& stmt::sqlite3_data_count(Some(after)) == 0
        &&& stmt::sqlite3_reset(Some(after),0,c.extended,Some(stmt::rewind(after)),
            if c.extended { code } else { code % 256 })
        &&& stmt::rewind(after).bindings == s.bindings
        &&& db::sqlite3_get_autocommit(c) == 0
        &&& well_formed(y) && y.id == x.id && y.stack.len() == i
        &&& overlay(y.base,y.writes,q) == get(x.stack[i].image,q)
    }),
{
    stmt::step_invariant(s,p,rebuilt,stmt::Outcome::Failed { code,callback },c.extended,after,rc);
    statement_failure(x,i,m,q);
}

// A successful COMMIT statement with one retained reader. All participating
// schemas publish the same attempt, even though the reader can remain open.
pub proof fn commit_with_reader(
    e: Dispatch,c: db::Connection,s: stmt::Stmt,p: stmt::Plan,rebuilt: bool,after: stmt::Stmt,rc: int,
    states: Seq<Tx>,commands: Seq<Command>,reader: int,q: Key,co: Bound)
    requires db::live(c), !c.autocommit, s.db == c.owner, c.slots.contains_key(reader),
        stmt::sqlite3_step(s,p,rebuilt,stmt::Outcome::Done,c.extended,after,rc),
        run(states,commands), dispatched(e,c,s,states.last(),Operation::Commit),
        co.wf(), co.owner_id() == e.owner, co.tx() == states.last(), co.decision() == Decision::Commit,
    ensures ({
        let tx = states.last();
        let next = db::finish_transaction(c,set![reader]);
        &&& rc == 101 && after.db == c.owner && after.phase == stmt::Phase::Exhausted
        &&& db::sqlite3_get_autocommit(next) == 1
        &&& db::sqlite3_txn_state(next,None) == 1
        &&& tx.id == states[0].id && tx.id == e.id && !tx.poisoned
        &&& publication(tx,co.decision()).is_some()
        &&& (publication(tx,co.decision()).unwrap())(q) == get(tx.image,q)
    }),
{
    stmt::step_invariant(s,p,rebuilt,stmt::Outcome::Done,c.extended,after,rc);
    db::retained_cursor_after_commit(c,reader);
    reachable(states,commands,states.len()-1);
    co.view();
}

// Explicit uncommitted writes are abandoned on final destruction, including
// when finalize reports a saved error. No client destructor is repeated.
pub proof fn last_statement(
    e: Dispatch,c: db::Connection,s: stmt::Stmt,late: int,released: Seq<nat>,rc: int,tx: Tx,q: Key)
    requires db::live(c), !c.autocommit, s.db == c.owner,
        dispatched(e,c,s,tx,Operation::Abandon),
        c.refs.statements == 1, c.refs.blobs == 0, c.refs.backups == 0,
        c.refs.running == (if stmt::sqlite3_stmt_busy(Some(s)) { 1nat } else { 0nat }),
        stmt::sqlite3_finalize(Some(s),late,c.extended,None,released,rc), well_formed(tx),
    ensures ({
        let close = db::sqlite3_close_v2(Some(c),false);
        let zombie = close.post.unwrap();
        let item = db::Released::Statement(stmt::sqlite3_stmt_busy(Some(s)));
        let dead = db::release(zombie,item);
        &&& close.rc == 0 && close.releases == c.clients
        &&& db::release_allowed(zombie,item) && dead.life == db::Life::Dead
        &&& dead.clients.dom().is_empty() && dead.slots.dom().is_empty()
        &&& released == stmt::release_all(s.bindings)
        &&& (publication(tx,Decision::Abort).unwrap())(q) == get(tx.initial,q)
    }),
{
    db::busy_close_keeps_ownership(c);
    atomic_decision(tx,Decision::Abort);
    assert((tx.base)(q) == get(tx.initial,q));
}

// The target result-table contract must keep the two inputs in probe.c
// distinct even when their display strings would be identical.
pub proof fn null_cell_witness() -> (result: stmt::ResultTable)
    ensures result.cells.len() == 4,
        result.cells[2].is_none(), result.cells[3] == Some(seq![78u8,85u8,76u8,76u8]),
{
    let word = seq![78u8,85u8,76u8,76u8];
    let frame = stmt::Frame { names: seq![seq![97u8],seq![98u8]], fields: seq![None,Some(word)] };
    let b = stmt::Batch { rows: seq![frame], terminal: 0 };
    let t = stmt::ResultTable { rows: 1, width: 2,
        cells: seq![Some(seq![97u8]),Some(seq![98u8]),None,Some(word)] };
    assert forall|i: int| 0 <= i < t.width implies #[trigger] t.cells[i] == Some(frame.names[i]) by {
        if i == 0 {} else { assert(i == 1); }
    }
    assert forall|i: int,j: int| 0 <= i < t.rows && 0 <= j < t.width implies
        t.cells[(i+1)*t.width+j] == #[trigger] b.rows[i].fields[j] by {
        assert(i == 0);
        if j == 0 {} else { assert(j == 1); }
    }
    assert(stmt::sqlite3_get_table(b,false,Map::empty(),Some(1nat),Map::empty().insert(1nat,t),0));
    t
}

// Resolve the pin in the same attempt. The codec replaces just the chosen
// field in a fixed surrounding record. No acknowledgement is implied by
// successful local BLOB writes.
pub proof fn blob_overlay(
    tx: Tx,owner: Attempt,resolve: spec_fn(nat) -> Tree,b: io::Blob,post: io::Blob,
    off: i32,n: i32,buf: Record,left: Record,right: Record,t: Tree,k: int)
    requires well_formed(tx), !tx.poisoned, owner == tx.id,
        resolve(b.target.table) == t, b.target.row as int == k,
        get(tx.image,Key::Row(t,k)) == Some(Cell::Data(left+b.data+right)),
        io::sqlite3_blob_write(b,off,n,buf,io::Code::Ok,post,io::Code::Ok),
        dml_allowed(tx.image,t,k,Some(left+post.data+right)),
    ensures ({
        let y = change(tx,t,k,Some(left+post.data+right));
        &&& well_formed(y) && y.id == owner && post.data.len() == b.data.len()
        &&& overlay(y.base,y.writes,Key::Row(t,k)) == Some(Cell::Data(left+post.data+right))
        &&& publication(y,Decision::Abort) == publication(tx,Decision::Abort)
        &&& (publication(y,Decision::Commit).unwrap())(Key::Row(t,k))
            == Some(Cell::Data(left+post.data+right))
    }),
{
    io::write_frames_untouched_bytes(b,off,n,buf,io::Code::Ok,post,io::Code::Ok);
    let v = Some(left+post.data+right);
    let y = change(tx,t,k,v);
    step(tx,Command::Row(t,k,v),y);
    atomic_decision(y,Decision::Commit);
    assert(overlay(y.base,y.writes,Key::Row(t,k)) == get(y.image,Key::Row(t,k)));
}

// Construct a concrete legal, changing history. Empty or inconsistent
// preconditions must not make the atomicity and restoration theorems pass.
pub proof fn create_insert_undo(id: Attempt,row: Record) -> (changed: Tx)
    ensures well_formed(changed), !changed.poisoned, changed.id == id,
        ({
            let q = Key::Row(((1u64,2u128),3nat),4);
            &&& (publication(changed,Decision::Abort).unwrap())(q).is_none()
            &&& (publication(changed,Decision::Commit).unwrap())(q) == Some(Cell::Data(row))
            &&& active(changed,0,(id,1nat))
            &&& (get(undo(changed,0).image,q)).is_none()
            &&& undo(changed,0).image.tables.contains_key(((1u64,2u128),3nat))
        }),
{
    let db = (1u64,2u128);
    let t = (db,3nat);
    let s = Image { cookies: Map::empty().insert(db,0u32), tables: Map::empty() };
    let b = |q: Key| get(s,q);
    let layout = Layout { sql: seq![1u8], generation: 1, indexes: Map::empty() };
    let rows = Map::empty();
    rebuild_correct(layout,rows);
    let u = build(layout,rows);
    begin_valid(id,s,b);
    let x = begin(id,s,b);
    let y = schema(x,t,Some(u));
    step(x,Command::Schema(t,Some(u)),y);
    step(y,Command::Savepoint,save(y));
    let z = change(save(y),t,4,Some(row));
    step(save(y),Command::Row(t,4,Some(row)),z);
    step(z,Command::RollbackTo(0,(id,1nat)),undo(z,0));
    atomic_decision(z,Decision::Commit);
    atomic_decision(z,Decision::Abort);
    let q = Key::Row(t,4);
    assert(overlay(z.base,z.writes,q) == get(z.image,q));
    z
}
} // verus!
