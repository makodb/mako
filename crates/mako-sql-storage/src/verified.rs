//! Production algorithms shared by table, index and catalog trees.
//! The frontend supplies fallible comparisons, including prefix queries.
//! The storage adapter supplies the private savepoint operations.
use std::cmp::Ordering;
use vstd::prelude::*;

verus! {

pub trait Compare<T, E> {
    spec fn ordering(&self, item: T) -> Ordering;

    fn compare(&mut self, item: &T) -> (r: Result<Ordering, E>)
        ensures
            r.is_ok() ==> (r->Ok_0) == old(self).ordering(*item),
            forall |other: T| #[trigger] final(self).ordering(other) == old(self).ordering(other);
}

// Upper bounds skip ties. Lower bounds stop before the first tie.
pub open spec fn before(ord: Ordering, upper: bool) -> bool {
    ord == Ordering::Less || (upper && ord == Ordering::Equal)
}

pub open spec fn boundary<T, E, C: Compare<T, E>>(
    items: Seq<T>, compare: C, upper: bool, pos: int,
) -> bool {
    &&& 0 <= pos <= items.len()
    &&& forall |j: int| 0 <= j < pos ==> before(compare.ordering(#[trigger] items[j]), upper)
    &&& pos < items.len() ==> !before(compare.ordering(items[pos]), upper)
}

// Also returns whether the first non-skipped key equals the query. Used
// by exact lookup, insertion, deletion, prefix and directional seeks.
pub fn locate<T, E, C: Compare<T, E>>(
    items: &[T], upper: bool, initial: C,
) -> (out: Result<(usize, bool), E>)
    ensures
        out.is_ok() ==> {
            let pos = (out->Ok_0).0 as int;
            &&& boundary(items@, initial, upper, pos)
            &&& (out->Ok_0).1 == (pos < items.len() && initial.ordering(items@[pos]) == Ordering::Equal)
        },
{
    let mut compare = initial;
    let mut i = 0;
    while i < items.len()
        invariant
            i <= items.len(),
            forall |j: int| 0 <= j < i ==> before(initial.ordering(#[trigger] items@[j]), upper),
            forall |v: T| #[trigger] compare.ordering(v) == initial.ordering(v),
        decreases items.len() - i,
    {
        let order = compare.compare(&items[i])?;
        assert(order == initial.ordering(items@[i as int]));
        match order {
            Ordering::Greater => return Ok((i, false)),
            Ordering::Equal if !upper => return Ok((i, true)),
            _ => i += 1,
        }
    }
    Ok((i, false))
}

pub open spec fn selection(n: int, position: int, reverse: bool) -> Option<usize> {
    if reverse {
        if position == 0 { None } else { Some((position - 1) as usize) }
    } else if position < n { Some(position as usize) } else { None }
}

pub fn select(n: usize, position: usize, reverse: bool) -> (out: Option<usize>)
    requires position <= n,
    ensures
        out == selection(n as int, position as int, reverse),
        out.is_some() ==> out.unwrap() < n,
{
    if reverse {
        if position == 0 { None } else { Some(position - 1) }
    } else if position < n { Some(position) } else { None }
}

pub fn seek_node<T, E, C: Compare<T, E>>(
    items: &[T], reverse: bool, strict: bool, compare: C,
) -> (r: Result<(usize, Option<usize>), E>)
    ensures
        r.is_ok() ==> {
            let pos = (r->Ok_0).0 as int;
            &&& boundary(items@, compare, reverse != strict, pos)
            &&& (r->Ok_0).1 == selection(items.len() as int, pos, reverse)
        },
{
    match locate(items, reverse != strict, compare) {
        Ok((pos, _)) => Ok((pos, select(items.len(), pos, reverse))),
        Err(e) => Err(e),
    }
}

pub enum Edit<T> {
    Insert(T),
    Replace(T),
    Remove,
}

pub open spec fn edited<T>(items: Seq<T>, i: int, action: Edit<T>) -> Seq<T> {
    match action {
        Edit::Insert(item) => items.insert(i, item),
        Edit::Replace(item) => items.update(i, item),
        Edit::Remove => items.remove(i),
    }
}

// These three operations modify leaves and also install the predecessor
// or successor when deleting a record in an internal node.
pub fn edit<T>(items: &mut Vec<T>, i: usize, action: Edit<T>)
    requires
        i <= old(items).len(),
        i == old(items).len() ==> action is Insert,
    ensures final(items)@ == edited(old(items)@, i as int, action),
{
    match action {
        Edit::Insert(item) => items.insert(i, item),
        Edit::Replace(item) => items[i] = item,
        Edit::Remove => { items.remove(i); },
    }
}

pub open spec fn arity<T, C>(items: Seq<T>, children: Seq<C>) -> bool {
    children.len() == 0 || children.len() == items.len() + 1
}

// Promote one median and partition both internal and leaf nodes. Keep
// storage IDs opaque so the same code operates on any decoded entry.
pub fn split<T, C>(items: &mut Vec<T>, children: &mut Vec<C>, degree: usize)
    -> (out: (T, Vec<T>, Vec<C>))
    requires
        degree > 0, old(items).len() == 2 * degree - 1,
        arity(old(items)@, old(children)@),
    ensures
        final(items).len() == degree - 1, out.1.len() == degree - 1,
        old(items)@ == final(items)@.push(out.0) + out.1@,
        old(children)@ == final(children)@ + out.2@,
        arity(final(items)@, final(children)@), arity(out.1@, out.2@),
        final(children).len() == out.2.len(),
{
    let entries = items.split_off(degree);
    let pivot = items.pop().unwrap();
    let branches = if children.is_empty() { Vec::new() } else { children.split_off(degree) };
    assert(old(items)@ =~= items@.push(pivot) + entries@);
    assert(old(children)@ =~= children@ + branches@);
    (pivot, entries, branches)
}

pub fn promote<T, C>(
    items: &mut Vec<T>, children: &mut Vec<C>, position: usize, pivot: T, right: C,
)
    requires
        position <= old(items).len(), old(children).len() == old(items).len() + 1,
    ensures
        final(items)@ == old(items)@.insert(position as int, pivot),
        final(children)@ == old(children)@.insert(position + 1, right),
        final(children).len() == final(items).len() + 1,
        final(children)@[position as int] == old(children)@[position as int],
        final(children)@[position + 1] == right,
{
    items.insert(position, pivot);
    children.insert(position + 1, right);
}

pub fn merge<T, C>(
    items: &mut Vec<T>, children: &mut Vec<C>, pivot: T, mut right: Vec<T>, mut branches: Vec<C>,
)
    requires
        arity(old(items)@, old(children)@), arity(right@, branches@),
        old(children).len() == 0 <==> branches.len() == 0,
    ensures
        final(items)@ == old(items)@.push(pivot) + right@,
        final(children)@ == old(children)@ + branches@,
        arity(final(items)@, final(children)@),
{
    items.push(pivot);
    children.append(&mut branches);
    items.append(&mut right);
}

// Borrow a key across a parent separator. The old parent moves down and
// one donor key moves up. Child pointers follow the same cut.
pub fn rotate<T, C>(
    left: &mut Vec<T>, left_children: &mut Vec<C>, pivot: &mut T,
    right: &mut Vec<T>, right_children: &mut Vec<C>, from_left: bool,
)
    requires
        if from_left { old(left).len() > 0 } else { old(right).len() > 0 },
        arity(old(left)@, old(left_children)@), arity(old(right)@, old(right_children)@),
        old(left_children).len() == 0 <==> old(right_children).len() == 0,
    ensures
        final(left)@.push(*final(pivot)) + final(right)@
            == old(left)@.push(*old(pivot)) + old(right)@,
        final(left_children)@ + final(right_children)@ == old(left_children)@ + old(right_children)@,
        arity(final(left)@, final(left_children)@), arity(final(right)@, final(right_children)@),
        if from_left {
            final(left).len() + 1 == old(left).len() && final(right).len() == old(right).len() + 1
        } else {
            final(right).len() + 1 == old(right).len() && final(left).len() == old(left).len() + 1
        },
{
    if from_left {
        let mut next = left.pop().unwrap();
        std::mem::swap(pivot, &mut next);
        right.insert(0, next);
        if !left_children.is_empty() {
            right_children.insert(0, left_children.pop().unwrap());
        }
    } else {
        let mut next = right.remove(0);
        std::mem::swap(pivot, &mut next);
        left.push(next);
        if !right_children.is_empty() {
            left_children.push(right_children.remove(0));
        }
    }
    assert(left@.push(*pivot) + right@ =~= old(left)@.push(*old(pivot)) + old(right)@);
    assert(left_children@ + right_children@ =~= old(left_children)@ + old(right_children)@);
}

// Preserve the existing on-disk namespace tags. The caller supplies the
// fixed database scope prefix and the root number in big-endian order.
pub enum RootKey { Metadata, Live([u8; 32]), Retired([u8; 32]) }

pub open spec fn encoded(scope: Seq<u8>, id: [u8; 8], form: RootKey) -> Seq<u8> {
    match form {
        RootKey::Metadata => scope.push(1) + id@,
        RootKey::Live(generation) => scope.push(2) + id@ + generation@,
        RootKey::Retired(generation) => scope.push(3) + id@ + generation@,
    }
}

pub fn catalog_key(mut scope: Vec<u8>, id: [u8; 8], form: RootKey) -> (out: Vec<u8>)
    ensures out@ == encoded(scope@, id, form),
{
    let generation = match form {
        RootKey::Metadata => { scope.push(1); None }
        RootKey::Live(g) => { scope.push(2); Some(g) }
        RootKey::Retired(g) => { scope.push(3); Some(g) }
    };
    scope.extend_from_slice(&id);
    if let Some(bytes) = generation { scope.extend_from_slice(&bytes); }
    scope
}

// The catalog owns root 1. New roots are monotone across imports and drops.
// During ordinary creation largest is the identity just allocated.
pub open spec fn allocated_after(current: i64, largest: i64) -> Option<i64> {
    if largest == i64::MAX { None }
    else { Some(if current > largest { current } else { (largest + 1) as i64 }) }
}

pub fn next_root(current: i64, largest: i64) -> (next: Option<i64>)
    requires current >= 2, largest >= 1,
    ensures
        next == allocated_after(current, largest),
        next.is_none() <==> largest == i64::MAX,
        next.is_some() ==> next.unwrap() >= current && next.unwrap() > largest
            && (next.unwrap() == current || next.unwrap() == largest + 1),
{
    if largest == i64::MAX { None }
    else if largest < current { Some(current) }
    else { Some(largest + 1) }
}

#[cfg(verus_keep_ghost)]
pub type Snapshot = Map<Seq<u8>, Seq<u8>>;

// A failed release leaves the mark available for cleanup. Rollback restores
// the private image, preserving the mark until release. The SQL owner fences
// a cleanup error even when the provider cannot report its current image.
pub trait Savepoints<E> {
    type Mark: Copy;

    spec fn image(&self) -> Snapshot;
    spec fn saved(&self, mark: Self::Mark) -> Option<Snapshot>;
    spec fn poisoned(error: E) -> bool;

    fn save(&mut self) -> (r: Result<Self::Mark, E>)
        ensures
            final(self).image() == old(self).image(),
            r.is_ok() ==> final(self).saved(r->Ok_0) == Some(old(self).image());

    fn restore(&mut self, mark: Self::Mark) -> (r: Result<(), E>)
        requires old(self).saved(mark).is_some(),
        ensures
            final(self).saved(mark) == old(self).saved(mark),
            r.is_ok() ==> final(self).image() == old(self).saved(mark).unwrap();

    fn release_mark(&mut self, mark: Self::Mark) -> (r: Result<(), E>)
        requires old(self).saved(mark).is_some(),
        ensures
            final(self).image() == old(self).image(),
            final(self).saved(mark) == if r.is_err() { old(self).saved(mark) } else { None };

    fn combine(operation: E, cleanup: E) -> (out: E)
        ensures Self::poisoned(out);
}

pub trait Attempt<S: Savepoints<E>, T, E>: Sized {
    spec fn effect(&self, before: Snapshot, after: Snapshot, result: T) -> bool;

    fn run(self, store: &mut S) -> (r: Result<T, E>)
        ensures
            forall |m: S::Mark| old(store).saved(m).is_some() ==>
                #[trigger] final(store).saved(m) == old(store).saved(m),
            r.is_ok() ==> self.effect(old(store).image(), final(store).image(), r->Ok_0);
}

pub fn undo<S: Savepoints<E>, E>(store: &mut S, mark: S::Mark, error: E) -> (out: E)
    requires old(store).saved(mark).is_some(),
    ensures
        S::poisoned(out) || (
            out == error && final(store).image() == old(store).saved(mark).unwrap()
            && final(store).saved(mark).is_none()
        ),
{
    let operation = match store.restore(mark) {
        Ok(()) => error,
        Err(e) => S::combine(error, e),
    };
    match store.release_mark(mark) {
        Ok(()) => operation,
        Err(e) => S::combine(operation, e),
    }
}

pub fn atomic<S: Savepoints<E>, T, E, F: Attempt<S, T, E>>(
    store: &mut S, operation: F,
) -> (out: Result<T, E>)
    ensures
        out.is_ok() ==> operation.effect(old(store).image(), final(store).image(), out->Ok_0),
        out.is_err() ==> S::poisoned(out->Err_0) || final(store).image() == old(store).image(),
{
    let mark = store.save()?;
    assert(store.saved(mark) == Some(old(store).image()));
    let result = operation.run(store);
    assert(store.saved(mark) == Some(old(store).image()));
    let error = match result {
        Err(e) => e,
        Ok(value) => match store.release_mark(mark) {
            Ok(()) => return Ok(value),
            Err(e) => e,
        },
    };
    Err(undo(store, mark, error))
}

} // verus!
