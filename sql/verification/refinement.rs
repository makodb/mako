//! Refinement at the transactional KV interface. These are decoded keys
//! after traversal from the current generation's root. A physical garbage
//! record, split node, or chunk is not an additional visible SQL row.
use vstd::prelude::*;
use crate::storage::*;

verus! {
pub enum Key {
    Cookie(Scope),
    Schema(Tree),
    Row(Tree, int),
    Index(Tree, nat, Entry),
}

pub enum Cell {
    Version(u32),
    Definition(Layout),
    Data(Record),
    Member,
}

pub type Base = spec_fn(Key) -> Option<Cell>;
// Outer None: no staged effect. Some(None): delete even if base has data.
pub type Delta = spec_fn(Key) -> Option<Option<Cell>>;

pub open spec fn get(s: Image, q: Key) -> Option<Cell> {
    match q {
        Key::Cookie(db) => if s.cookies.contains_key(db) {
            Some(Cell::Version(s.cookies[db]))
        } else { None },
        Key::Schema(t) => if s.tables.contains_key(t) {
            Some(Cell::Definition(s.tables[t].layout))
        } else { None },
        Key::Row(t,k) => if s.tables.contains_key(t) && s.tables[t].rows.contains_key(k) {
            Some(Cell::Data(s.tables[t].rows[k]))
        } else { None },
        Key::Index(t,i,e) => if s.tables.contains_key(t)
            && s.tables[t].indexes.contains_key(i) && s.tables[t].indexes[i].contains(e) {
            Some(Cell::Member)
        } else { None },
    }
}

pub open spec fn overlay(base: Base, writes: Delta, q: Key) -> Option<Cell> {
    match writes(q) { None => base(q), Some(v) => v }
}

pub open spec fn represents(s: Image, base: Base, writes: Delta) -> bool {
    valid(s) && forall|q: Key| #[trigger] overlay(base,writes,q) == get(s,q)
}

pub open spec fn snapshot(base: Base, s: Image) -> bool {
    valid(s) && forall|q: Key| #[trigger] base(q) == get(s,q)
}

pub open spec fn empty() -> Delta { |q: Key| None }

pub proof fn begin_snapshot(s: Image, base: Base)
    requires snapshot(base,s),
    ensures represents(s,base,empty()),
{
    assert forall|q: Key| #[trigger] overlay(base,empty(),q) == get(s,q) by {
        assert(base(q) == get(s,q));
    }
}

// Point writes target only the changed primary key and its old/new
// projected entries. Tombstones and absent private writes remain distinct.
pub open spec fn delta_row(d: Delta,t: Tree,l: Layout,k: int,old: Option<Record>,
                           new: Option<Record>,q: Key) -> Option<Option<Cell>> {
    match q {
        Key::Row(id,key) if id == t && key == k => Some(match new {
            Some(r) => Some(Cell::Data(r)), None => None,
        }),
        Key::Index(id,i,e) if id == t && e.1 == k && l.indexes.contains_key(i) => {
            let p = l.indexes[i].project;
            if new.is_some() && p(k,new.unwrap()) == Some(e.0) {
                Some(Some(Cell::Member))
            } else if old.is_some() && p(k,old.unwrap()) == Some(e.0) {
                Some(None)
            } else { d(q) }
        },
        _ => d(q),
    }
}

pub open spec fn stage(s: Image,d: Delta,t: Tree,k: int,v: Option<Record>) -> Delta {
    let u = s.tables[t];
    let previous = if u.rows.contains_key(k) { Some(u.rows[k]) } else { None };
    |q: Key| delta_row(d,t,u.layout,k,previous,v,q)
}

pub proof fn row_refines(s: Image,b: Base,d: Delta,t: Tree,k: int,v: Option<Record>)
    requires represents(s,b,d), dml_allowed(s,t,k,v),
    ensures represents(dml(s,t,k,v), b, stage(s,d,t,k,v)),
{
    let u = s.tables[t];
    let after = dml(s,t,k,v);
    dml_preserves(s,t,k,v);
    assert forall|q: Key| #[trigger] overlay(b,stage(s,d,t,k,v),q) == get(after,q) by {
        assert(overlay(b,d,q) == get(s,q));
        match q {
            Key::Index(id,i,e) if id == t && u.indexes.contains_key(i) => {
                assert(u.indexes[i].contains(e) == projects(u.rows,u.layout.indexes[i],e));
                assert(edit(u,k,v).indexes[i].contains(e) == projects(
                    edit(u,k,v).rows,u.layout.indexes[i],e));
                if e.1 != k { assert(edit(u,k,v).indexes[i].contains(e) == u.indexes[i].contains(e)); }
            },
            _ => {},
        }
    }
}

// One catalog-root switch. A DROP cuts off access to the entire old
// generation. Physical deletion may happen later. Other attachments,
// row roots and private changes survive.
pub open spec fn stage_ddl(s: Image,d: Delta,t: Tree,u: Option<Table>) -> Delta {
    |q: Key| match q {
        Key::Cookie(db) if db == t.0 => Some(Some(Cell::Version(
            s.cookies[db].wrapping_add(1)))),
        Key::Schema(id) if id == t => Some(match u {
            Some(table) => Some(Cell::Definition(table.layout)), None => None,
        }),
        Key::Row(id,k) if id == t => if u.is_some() && u.unwrap().rows.contains_key(k) {
            Some(Some(Cell::Data(u.unwrap().rows[k])))
        } else if get(s,q).is_some() { Some(None) } else { d(q) },
        Key::Index(id,i,e) if id == t => if u.is_some() && u.unwrap().indexes.contains_key(i)
            && u.unwrap().indexes[i].contains(e) { Some(Some(Cell::Member)) }
            else if get(s,q).is_some() { Some(None) } else { d(q) },
        _ => d(q),
    }
}

// The prior overlay survives on absent keys. A root change cannot
// manufacture an unbounded set of tombstones for the entire key space.
pub proof fn ddl_frame(s: Image,d: Delta,t: Tree,u: Option<Table>,q: Key)
    requires ddl_allowed(s,t,u), get(s,q).is_none(), get(ddl(s,t,u),q).is_none(),
    ensures stage_ddl(s,d,t,u)(q) == d(q),
{
    match q {
        Key::Cookie(_) => {},
        Key::Schema(_) => {},
        Key::Row(_,_) => {},
        Key::Index(_,_,_) => {},
    }
}

pub proof fn ddl_refines(s: Image,b: Base,d: Delta,t: Tree,u: Option<Table>)
    requires represents(s,b,d), ddl_allowed(s,t,u),
    ensures represents(ddl(s,t,u),b,stage_ddl(s,d,t,u)),
{
    ddl_preserves(s,t,u);
    assert forall|q: Key| #[trigger] overlay(b,stage_ddl(s,d,t,u),q) == get(ddl(s,t,u),q) by {
        assert(overlay(b,d,q) == get(s,q));
        match q {
            Key::Cookie(_) => {},
            Key::Schema(_) => {},
            Key::Row(_,_) => {},
            Key::Index(_,_,_) => {},
        }
    }
}

} // verus!
