//! Logical tree contract. A primary key is its rank under the frontend's
//! comparison, including WITHOUT ROWID tuple ordering. An index projection
//! supplies a normalized ordering class, null flag and partial-index predicate.
//! These are parameters so the proof does not assume byte order is SQL order.

use vstd::prelude::*;
use vstd::iset::ISet;

verus! {
pub type Record = Seq<u8>;
pub type Rows = Map<int, Record>;

pub struct Class {
    pub rank: int,
    pub has_null: bool,
}

pub struct Projection {
    pub unique: bool,
    // None means the row is excluded by the partial-index predicate.
    pub project: spec_fn(int, Record) -> Option<Class>,
}

pub type Entry = (Class, int);
pub struct Layout {
    pub sql: Record,
    // Logical schema revision, distinct from physical root allocation.
    pub generation: nat,
    pub indexes: Map<nat, Projection>,
}

pub struct Table {
    pub layout: Layout,
    pub rows: Rows,
    pub indexes: Map<nat, ISet<Entry>>,
}

// Physical owner table plus exact 16-byte registered namespace.
pub type Scope = (u64, u128);
pub type Tree = (Scope, nat);
pub struct Image {
    pub cookies: Map<Scope, u32>,
    pub tables: Map<Tree, Table>,
}

pub open spec fn projects(rows: Rows, p: Projection, e: Entry) -> bool {
    rows.contains_key(e.1) && (p.project)(e.1, rows[e.1]) == Some(e.0)
}

// Projections are complete comparator equivalence classes. A composite
// UNIQUE key with any NULL allows a second primary key in the same class.
pub open spec fn legal(rows: Rows, p: Projection) -> bool {
    !p.unique || forall|c: Class, a: int, b: int|
        #[trigger] projects(rows, p, (c, a)) && #[trigger] projects(rows, p, (c, b))
        && !c.has_null ==> a == b
}

pub open spec fn admissible(l: Layout, rows: Rows) -> bool {
    l.generation > 0
    && forall|i: nat| l.indexes.contains_key(i) ==> legal(rows, l.indexes[i])
}

pub open spec fn consistent(t: Table) -> bool {
    admissible(t.layout, t.rows)
    && t.indexes.dom() == t.layout.indexes.dom()
    && forall|i: nat, e: Entry| t.indexes.contains_key(i) ==>
        (#[trigger] t.indexes[i].contains(e) <==> projects(t.rows, t.layout.indexes[i], e))
}

pub open spec fn valid(s: Image) -> bool {
    forall|k: Tree| s.tables.contains_key(k) ==>
        k.1 > 1 && s.cookies.contains_key(k.0) && consistent(s.tables[k])
}

pub open spec fn build(l: Layout, rows: Rows) -> Table {
    Table { layout: l, rows, indexes: Map::new(
        l.indexes.dom(),
        |i: nat| ISet::new(|e: Entry| projects(rows, l.indexes[i], e))) }
}

pub proof fn rebuild_correct(l: Layout, rows: Rows)
    requires admissible(l, rows),
    ensures consistent(build(l, rows)),
{
    assert(build(l, rows).indexes.dom() =~= l.indexes.dom());
}

// One primary mutation. Successful statement batches may compose many such
// operations. The caller chooses the conflict algorithm before publication.
pub open spec fn replacement(r: Rows, k: int, v: Option<Record>) -> Rows {
    match v { Some(row) => r.insert(k, row), None => r.remove(k) }
}

pub open spec fn edit(t: Table, k: int, v: Option<Record>) -> Table {
    let r = replacement(t.rows, k, v);
    Table { layout: t.layout, rows: r, indexes: Map::new(
        t.indexes.dom(),
        |i: nat| ISet::new(|e: Entry|
            if e.1 == k { projects(r, t.layout.indexes[i], e) }
            else { t.indexes[i].contains(e) })) }
}

pub proof fn edit_preserves_indexes(t: Table, k: int, v: Option<Record>)
    requires consistent(t), admissible(t.layout, replacement(t.rows, k, v)),
    ensures consistent(edit(t, k, v)),
        edit(t, k, v).rows.contains_key(k) == v.is_some(),
        v.is_some() ==> edit(t, k, v).rows[k] == v.unwrap(),
{
    let u = edit(t, k, v);
    assert(u.indexes.dom() =~= t.indexes.dom());
    assert forall|i: nat, e: Entry| u.indexes.contains_key(i) implies
        (#[trigger] u.indexes[i].contains(e) <==> projects(u.rows, u.layout.indexes[i], e)) by {
        if e.1 != k {
            assert(t.indexes[i].contains(e) == projects(t.rows, t.layout.indexes[i], e));
            assert(u.rows.contains_key(e.1) == t.rows.contains_key(e.1));
            if t.rows.contains_key(e.1) { assert(u.rows[e.1] == t.rows[e.1]); }
        }
    }
}

pub proof fn duplicate_rejected(t: Table, i: nat, c: Class, k: int, row: Record, other: int)
    requires consistent(t), t.layout.indexes.contains_key(i),
        t.layout.indexes[i].unique, !c.has_null, k != other,
        t.indexes[i].contains((c, other)), (t.layout.indexes[i].project)(k, row) == Some(c),
    ensures !admissible(t.layout, t.rows.insert(k, row)),
{
    let r = t.rows.insert(k, row);
    let p = t.layout.indexes[i];
    assert(projects(t.rows, p, (c, other)));
    assert(projects(r, p, (c, k)));
    assert(projects(r, p, (c, other)));
}

pub open spec fn set_table(s: Image, id: Tree, t: Option<Table>) -> Map<Tree, Table> {
    match t { Some(new) => s.tables.insert(id, new), None => s.tables.remove(id) }
}

// CREATE, DROP and ALTER publish a rebuilt tree and its schema cookie
// together. The SQL compiler supplies the converted records on ALTER.
pub open spec fn ddl(s: Image, id: Tree, t: Option<Table>) -> Image {
    Image { tables: set_table(s, id, t),
        cookies: s.cookies.insert(id.0, s.cookies[id.0].wrapping_add(1)) }
}

pub open spec fn ddl_allowed(s: Image, id: Tree, t: Option<Table>) -> bool {
    id.1 > 1 && s.cookies.contains_key(id.0)
    && match t {
        Some(new) => consistent(new) && (!s.tables.contains_key(id)
            || new.layout.generation != s.tables[id].layout.generation),
        None => s.tables.contains_key(id),
    }
}

pub open spec fn dml(s: Image, id: Tree, k: int, v: Option<Record>) -> Image {
    Image { cookies: s.cookies, tables: s.tables.insert(id, edit(s.tables[id], k, v)) }
}

pub open spec fn dml_allowed(s: Image, id: Tree, k: int, v: Option<Record>) -> bool {
    s.tables.contains_key(id)
    && admissible(s.tables[id].layout, replacement(s.tables[id].rows, k, v))
}

pub proof fn ddl_preserves(s: Image, id: Tree, t: Option<Table>)
    requires valid(s), ddl_allowed(s, id, t),
    ensures valid(ddl(s, id, t)), ddl(s, id, t).cookies[id.0] != s.cookies[id.0],
        ddl(s, id, t).tables.contains_key(id) == t.is_some(),
{
    let out = ddl(s,id,t);
    assert forall|k: Tree| out.tables.contains_key(k) implies
        k.1 > 1 && out.cookies.contains_key(k.0) && consistent(out.tables[k]) by {
        if k != id { assert(s.tables.contains_key(k)); }
    }
}

pub proof fn dml_preserves(s: Image, id: Tree, k: int, v: Option<Record>)
    requires valid(s), dml_allowed(s, id, k, v),
    ensures valid(dml(s,id,k,v)), dml(s,id,k,v).cookies == s.cookies,
{
    edit_preserves_indexes(s.tables[id], k, v);
    let out = dml(s,id,k,v);
    assert forall|q: Tree| out.tables.contains_key(q) implies
        q.1 > 1 && out.cookies.contains_key(q.0) && consistent(out.tables[q]) by {
        if q != id { assert(s.tables.contains_key(q)); }
    }
}

// Indexed cursor contract after the frontend compares a search bound.
// e.1 breaks ties. A seek can return EOF only if the range is empty.
pub open spec fn earlier(a: Entry, b: Entry, reverse: bool) -> bool {
    let (x,y) = if reverse { (b,a) } else { (a,b) };
    x.0.rank < y.0.rank || (x.0.rank == y.0.rank && x.1 < y.1)
}

pub open spec fn seek(entries: ISet<Entry>, in_range: spec_fn(Entry) -> bool,
                      reverse: bool, result: Option<Entry>) -> bool {
    match result {
        None => forall|e: Entry| entries.contains(e) ==> !in_range(e),
        Some(e) => entries.contains(e) && in_range(e)
            && forall|q: Entry| entries.contains(q) && in_range(q) ==> !earlier(q,e,reverse),
    }
}

pub proof fn seek_is_unique(t: Table, i: nat, range: spec_fn(Entry) -> bool,
                            reverse: bool, a: Option<Entry>, b: Option<Entry>)
    requires consistent(t), t.indexes.contains_key(i),
        seek(t.indexes[i], range, reverse, a), seek(t.indexes[i], range, reverse, b),
    ensures a == b, a.is_some() ==> t.rows.contains_key(a.unwrap().1),
{
    if let Some(x) = a {
        assert(projects(t.rows, t.layout.indexes[i], x));
        if let Some(y) = b {
            assert(projects(t.rows, t.layout.indexes[i], y));
            assert(!earlier(x,y,reverse) && !earlier(y,x,reverse));
            assert(x.1 == y.1);
        }
    }
}

// Witness with two primary keys sharing a UNIQUE NULL, followed by a
// delete. Exercises actual index maintenance rather than an empty layout.
pub proof fn null_and_delete() -> (out: Table)
    ensures consistent(out), out.rows.contains_key(2), !out.rows.contains_key(1),
        out.indexes.contains_key(3),
        out.indexes[3].contains((Class {rank: 0, has_null: true}, 2)),
        !out.indexes[3].contains((Class {rank: 0, has_null: true}, 1)),
{
    let c = Class {rank: 0, has_null: true};
    let p = Projection {unique: true, project: |k: int,r: Record| Some(c)};
    let l = Layout {sql: seq![1u8], generation: 1, indexes: Map::empty().insert(3nat, p)};
    let rows = Map::empty().insert(1int, seq![42u8]).insert(2int, seq![43u8]);
    assert(legal(rows,p));
    assert(legal(rows.remove(1),p));
    rebuild_correct(l,rows);
    let t = build(l,rows);
    edit_preserves_indexes(t,1,None);
    let u = edit(t,1,None);
    assert(projects(u.rows, p, (c,2)));
    u
}

} // verus!
