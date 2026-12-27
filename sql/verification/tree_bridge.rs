//! Connect the executed node algorithms to the SQL image model.
//! The explicit decoding and provider premises are listed in tree_bridge.md.
use crate::tree_verified as node;
use crate::storage::*;
use crate::refinement::*;
use vstd::prelude::*;
use vstd::iset::ISet;

verus! {

pub open spec fn members<T>(s: Seq<T>) -> ISet<T> {
    ISet::new(|x: T| s.contains(x))
}

pub open spec fn selected(s: Seq<Entry>, at: Option<usize>) -> Option<Entry> {
    match at { None => None, Some(i) => Some(s[i as int]) }
}

// A prefix comparison may have many ties. The only ordering premise for
// the query is that skipped entries form a prefix of stored order.
pub proof fn node_seek_refines<E, C: node::Compare<Entry, E>>(
    s: Seq<Entry>, cmp: C, upper: bool, reverse: bool, pos: int,
)
    requires
        s.len() <= usize::MAX,
        node::boundary(s, cmp, upper, pos),
        forall |i: int, j: int| 0 <= i < j < s.len() ==>
            !earlier(#[trigger] s[j], #[trigger] s[i], false),
        forall |i: int, j: int| 0 <= i < j < s.len() &&
            node::before(cmp.ordering(#[trigger] s[j]), upper) ==>
                node::before(cmp.ordering(#[trigger] s[i]), upper),
    ensures
        seek(members(s), |e: Entry| node::before(cmp.ordering(e), upper) == reverse, reverse,
            selected(s, node::selection(s.len() as int, pos, reverse))),
{
    let at = node::selection(s.len() as int, pos, reverse);
    let range = |e: Entry| node::before(cmp.ordering(e), upper) == reverse;
    assert forall |i: int| 0 <= i < s.len() implies
        node::before(cmp.ordering(#[trigger] s[i]), upper) == (i < pos) by {
        if i > pos { assert(!node::before(cmp.ordering(s[pos]), upper)); }
    }
    if let Some(k) = at {
        assert(0 <= k < s.len());
        let chosen = s[k as int];
        assert(s.contains(chosen));
        assert(range(chosen));
        assert forall |q: Entry| members(s).contains(q) && range(q) implies
            !earlier(q, chosen, reverse) by {
            let i = choose |i: int| 0 <= i < s.len() && s[i] == q;
            if i == k { assert(q == chosen); }
            else if reverse { assert(i < k); }
            else { assert(k < i); }
        }
    } else {
        assert forall |q: Entry| members(s).contains(q) implies !range(q) by {
            let i = choose |i: int| 0 <= i < s.len() && s[i] == q;
            assert(node::before(cmp.ordering(s[i]), upper) == (i < pos));
        }
    }
}

// Expand an in-order sequence around a single edited slot. Prefix and
// suffix include unchanged ancestor entries and sibling subtrees.
pub open spec fn around<T>(left: Seq<T>, slot: Option<T>, right: Seq<T>) -> Seq<T> {
    match slot { None => left + right, Some(x) => left.push(x) + right }
}

pub open spec fn splice<T>(l: Seq<T>, prev: Option<T>, r: Seq<T>, next: Option<T>) -> Seq<T> {
    let items = around(l, prev, r);
    let i = l.len() as int;
    match (prev, next) {
        (None, None) => items,
        (Some(_), None) => node::edited(items, i, node::Edit::Remove),
        (None, Some(x)) => node::edited(items, i, node::Edit::Insert(x)),
        (Some(_), Some(x)) => node::edited(items, i, node::Edit::Replace(x)),
    }
}

pub proof fn splice_preserves_frame<T>(l: Seq<T>, p: Option<T>, r: Seq<T>, n: Option<T>)
    ensures splice(l,p,r,n) == around(l,n,r),
{
    let i = l.len() as int;
    assert forall |j: int| 0 <= j < around(l,n,r).len() implies
        #[trigger] splice(l,p,r,n)[j] == around(l,n,r)[j] by {
        if j < i { assert(around(l,p,r)[j] == l[j]); }
        else if n.is_none() || j > i {
            let offset = j - i - if n.is_some() { 1int } else { 0int };
            let source = i + offset + if p.is_some() { 1int } else { 0int };
            assert(around(l,p,r)[source] == r[offset]);
        }
    }
    assert(splice(l,p,r,n) =~= around(l,n,r));
}

pub proof fn around_members<T>(l: Seq<T>, p: Option<T>, r: Seq<T>, q: T)
    ensures around(l,p,r).contains(q) == (l.contains(q) || p == Some(q) || r.contains(q)),
{
    let items = around(l,p,r);
    let right_start = l.len() as int + if p.is_some() { 1int } else { 0int };
    if items.contains(q) {
        let j = choose |j: int| 0 <= j < items.len() && items[j] == q;
        if j < l.len() { assert(l[j] == q); }
        else if j >= right_start { assert(r[j-right_start] == q); }
    }
    if l.contains(q) {
        let j = choose |j: int| 0 <= j < l.len() && l[j] == q;
        assert(items[j] == q);
    } else if r.contains(q) {
        let j = choose |j: int| 0 <= j < r.len() && r[j] == q;
        assert(items[right_start+j] == q);
    } else if p == Some(q) { assert(items[l.len() as int] == q); }
}

pub type Row = (int, Record);

pub open spec fn row_slot(k: int, value: Option<Record>) -> Option<Row> {
    match value { None => None, Some(v) => Some((k,v)) }
}

pub open spec fn rows_decode(s: Seq<Row>, rows: Rows) -> bool {
    forall |q: Row| #[trigger] s.contains(q) <==>
        rows.contains_key(q.0) && rows[q.0] == q.1
}

pub proof fn primary_splice_refines(
    s: Image, b: Base, d: Delta, t: Tree, k: int, p: Option<Record>, n: Option<Record>,
    l: Seq<Row>, r: Seq<Row>,
)
    requires
        represents(s,b,d), dml_allowed(s,t,k,n),
        rows_decode(around(l,row_slot(k,p),r), s.tables[t].rows),
        forall |v: Record| !l.contains((k,v)) && !r.contains((k,v)),
    ensures
        rows_decode(splice(l,row_slot(k,p),r,row_slot(k,n)), dml(s,t,k,n).tables[t].rows),
        represents(dml(s,t,k,n), b, stage(s,d,t,k,n)),
{
    row_refines(s,b,d,t,k,n);
    let after = splice(l,row_slot(k,p),r,row_slot(k,n));
    splice_preserves_frame(l,row_slot(k,p),r,row_slot(k,n));
    let rows = dml(s,t,k,n).tables[t].rows;
    assert forall |q: Row| #[trigger] after.contains(q) <==>
        rows.contains_key(q.0) && rows[q.0] == q.1 by {
        around_members(l,row_slot(k,p),r,q);
        around_members(l,row_slot(k,n),r,q);
        if q.0 == k { assert(!l.contains((k,q.1)) && !r.contains((k,q.1))); }
    }
}

// Index keys may move. Remove the old entry first, then insert into the
// new comparator slot. A partial-index predicate can suppress either step.
pub proof fn secondary_splices_refine(
    t: Table, id: nat, k: int, n: Option<Record>, prior: Option<Entry>, next: Option<Entry>,
    left: Seq<Entry>, right: Seq<Entry>, prefix: Seq<Entry>, suffix: Seq<Entry>,
)
    requires
        consistent(t), t.layout.indexes.contains_key(id),
        admissible(t.layout,replacement(t.rows,k,n)),
        members(around(left,prior,right)) == t.indexes[id],
        prior.is_some() ==> prior.unwrap().1 == k,
        forall |c: Class| !left.contains((c,k)) && !right.contains((c,k)),
        splice(left,prior,right,None) == prefix + suffix,
        forall |e: Entry| next == Some(e) <==> e.1 == k &&
            #[trigger] projects(replacement(t.rows,k,n), t.layout.indexes[id], e),
    ensures members(splice(prefix,None,suffix,next)) == edit(t,k,n).indexes[id],
{
    edit_preserves_indexes(t,k,n);
    splice_preserves_frame(left,prior,right,None);
    splice_preserves_frame(prefix,None,suffix,next);
    let result = splice(prefix,None,suffix,next);
    assert forall |e: Entry| #[trigger] result.contains(e) <==> edit(t,k,n).indexes[id].contains(e) by {
        around_members(left,prior,right,e);
        around_members(left,None,right,e);
        around_members(prefix,None,suffix,e);
        around_members(prefix,next,suffix,e);
        assert(t.indexes[id].contains(e) == around(left,prior,right).contains(e));
        assert((next == Some(e)) == (e.1 == k &&
            projects(replacement(t.rows,k,n), t.layout.indexes[id], e)));
        if e.1 == k { assert(!left.contains((e.0,k)) && !right.contains((e.0,k))); }
    }
    assert(members(result) =~= edit(t,k,n).indexes[id]);
}

// The tag and both fixed-width fields delimit metadata, live objects and
// retirement work even when records have identical user keys.
pub proof fn catalog_key_unambiguous(
    a: Seq<u8>, b: Seq<u8>, x: [u8;8], y: [u8;8], u: node::RootKey, v: node::RootKey,
)
    requires a.len() == b.len(), node::encoded(a,x,u) == node::encoded(b,y,v),
    ensures a == b, x == y, u == v,
{
    let first = node::encoded(a,x,u);
    let second = node::encoded(b,y,v);
    let start = a.len() as int;
    assert(first.take(start) =~= a);
    assert(second.take(start) =~= b);
    assert(first[start] == second[start]);
    assert(first.subrange(start+1,start+9) =~= x@);
    assert(second.subrange(start+1,start+9) =~= y@);
    assert(x =~= y);
    match (u,v) {
        (node::RootKey::Live(p),node::RootKey::Live(q)) |
        (node::RootKey::Retired(p),node::RootKey::Retired(q)) => {
            assert(first.skip(start+9) =~= p@);
            assert(second.skip(start+9) =~= q@);
            assert(p =~= q);
        },
        _ => {}
    }
}

// next_root(id,id) supplies the allocator postcondition on creation.
// Only the surrounding SQL statement supplies a complete new table and
// its incremented schema cookie. Both share a single KV delta.
pub proof fn create_advances_catalog(
    s: Image, b: Base, d: Delta, scope: Scope, id: i64, next: i64, table: Table,
)
    requires
        represents(s,b,d), s.cookies.contains_key(scope),
        2 <= id, node::allocated_after(id,id) == Some(next), consistent(table),
        forall |k: nat| #[trigger] s.tables.contains_key((scope,k)) ==> k < id,
    ensures
        next == id + 1,
        !s.tables.contains_key((scope,id as nat)),
        represents(ddl(s,(scope,id as nat),Some(table)),b,
            stage_ddl(s,d,(scope,id as nat),Some(table))),
        forall |k: nat| #[trigger] ddl(s,(scope,id as nat),Some(table)).tables.contains_key((scope,k))
            ==> k < next,
{
    let t = (scope,id as nat);
    assert(!s.tables.contains_key(t));
    ddl_refines(s,b,d,t,Some(table));
    assert forall |k: nat| #[trigger] ddl(s,t,Some(table)).tables.contains_key((scope,k)) implies k < next by {
        if k != id { assert(s.tables.contains_key((scope,k))); }
    }
}

} // verus!
