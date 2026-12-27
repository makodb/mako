//! Executable decisions shared by the C binding and the Verus proof target.
//! Raw pointer validation, allocation and backend calls stay in the adapters.
use mako_kv::ErrorKind;
use vstd::prelude::*;
use std::collections::BTreeMap;

verus! {

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SqlTransactionId {
    pub coordinator: u32,
    pub worker: u32,
    pub incarnation: u64,
    pub attempt: u64,
}

pub fn identity(coordinator: u32, worker: u32, incarnation: u64, attempt: u64)
    -> (id: SqlTransactionId)
    ensures
        id.coordinator == coordinator, id.worker == worker,
        id.incarnation == incarnation, id.attempt == attempt,
{
    SqlTransactionId { coordinator, worker, incarnation, attempt }
}

pub open spec fn reserved_bytes(s: Seq<u8>) -> bool {
    s.len() == 0
        || s == seq![58u8,109,101,109,111,114,121,58]
        || (s.len() >= 5 && s.take(5) == seq![102u8,105,108,101,58])
}

pub fn reserved(name: &[u8]) -> (yes: bool)
    ensures yes == reserved_bytes(name@),
{
    let memory = name.len() == 8 && name[0] == 58u8 && name[1] == 109u8
        && name[2] == 101u8 && name[3] == 109u8 && name[4] == 111u8
        && name[5] == 114u8 && name[6] == 121u8 && name[7] == 58u8;
    let uri = name.len() >= 5 && name[0] == 102u8 && name[1] == 105u8
        && name[2] == 108u8 && name[3] == 101u8 && name[4] == 58u8;
    proof {
        if memory { assert(name@ =~= seq![58u8,109,101,109,111,114,121,58]); }
        if uri { assert(name@.take(5) =~= seq![102u8,105,108,101,58]); }
    }
    name.is_empty() || memory || uri
}

// Move a thread-local diagnostic only when the caller supplies an output.
// An absent diagnostic and a rejected request have distinct SQLite codes.
pub fn take_slot<T>(slot: &mut Option<T>, writable: bool) -> (r: (i32, Option<T>))
    ensures
        writable ==> r.1 == *old(slot) && final(slot).is_none(),
        !writable ==> r == (21i32, None) && *final(slot) == *old(slot),
        (r.0 == 0) == (writable && old(slot).is_some()),
        (r.0 == 12) == (writable && old(slot).is_none()),
{
    if !writable { return (21, None); }
    match slot.take() {
        Some(value) => (0, Some(value)),
        None => (12, None),
    }
}

pub struct Output<T,E> {
    pub code: i32,
    pub value: Option<T>,
    pub error: Option<E>,
}

// Consumes the provider's result. An unrequested failure is dropped here.
// No path transfers both an owned result and a new owned error.
pub fn complete<T,E>(result: Result<T,(i32,E)>, requested: bool) -> (out: Output<T,E>)
    ensures
        out.value.is_some() == result.is_ok(),
        out.error.is_some() == (requested && result.is_err()),
        match result {
            Ok(t) => out.value == Some(t) && out.code == 0,
            Err((code,e)) => out.code == code && (requested ==> out.error == Some(e)),
        },
{
    match result {
        Ok(value) => Output { code: 0, value: Some(value), error: None },
        Err((code,e)) => Output { code, value: None, error: if requested { Some(e) } else { None } },
    }
}

// Numeric values are the public mako_sql_error_kind ABI from mako_sql.h.
pub fn error_code(failure: Option<ErrorKind>) -> (code: i32)
    ensures
        (code == 0 <==> failure.is_none()),
        (code == 1 <==> failure == Some(ErrorKind::Busy)),
        (code == 2 <==> failure == Some(ErrorKind::TryAgain)),
        (code == 3 <==> failure == Some(ErrorKind::InvalidArgument)),
        (code == 4 <==> failure == Some(ErrorKind::NotSupported)),
        (code == 5 <==> failure == Some(ErrorKind::IOError)),
        (code == 6 <==> failure == Some(ErrorKind::Corruption)),
        (code == 7 <==> failure == Some(ErrorKind::Aborted)),
        (code == 8 <==> failure == Some(ErrorKind::Incomplete)),
        (code == 9 <==> failure == Some(ErrorKind::UnknownCommit)),
        (code == 10 <==> failure == Some(ErrorKind::CommittedFailure)),
{
    match failure {
        None => 0,
        Some(ErrorKind::Busy) => 1,
        Some(ErrorKind::TryAgain) => 2,
        Some(ErrorKind::InvalidArgument) => 3,
        Some(ErrorKind::NotSupported) => 4,
        Some(ErrorKind::IOError) => 5,
        Some(ErrorKind::Corruption) => 6,
        Some(ErrorKind::Aborted) => 7,
        Some(ErrorKind::Incomplete) => 8,
        Some(ErrorKind::UnknownCommit) => 9,
        Some(ErrorKind::CommittedFailure) => 10,
    }
}

pub open spec fn storage_code(kind: i32) -> i32 {
    if kind == 1 || kind == 2 { 5 }
    else if kind == 3 || kind == 4 { 1 }
    else if kind == 6 { 11 }
    else { 10 }
}

pub fn primary(kind: i32) -> (code: i32)
    ensures code == storage_code(kind), code != 0,
{
    match kind {
        1 | 2 => 5,
        3 | 4 => 1,
        6 => 11,
        _ => 10,
    }
}

#[derive(Debug)]
pub enum Refusal { NotUncertain, NoIdentity, NoAuthority }

// Both fields come from one diagnostic, never the registry. The authority
// is borrowed, and the exact backend ID is moved, with no reconstruction.
pub fn original<I,D>(kind: i32, id: Option<I>, authority: Option<D>)
    -> (r: Result<(I,D),Refusal>)
    ensures
        r.is_ok() == (kind == 9 && id.is_some() && authority.is_some()),
        r.is_ok() ==> r.unwrap() == (id.unwrap(),authority.unwrap()),
        kind != 9 ==> r == Err(Refusal::NotUncertain),
        kind == 9 && id.is_none() ==> r == Err(Refusal::NoIdentity),
        kind == 9 && id.is_some() && authority.is_none() ==> r == Err(Refusal::NoAuthority),
{
    if kind != 9 { return Err(Refusal::NotUncertain); }
    match (id, authority) {
        (None, _) => Err(Refusal::NoIdentity),
        (Some(_), None) => Err(Refusal::NoAuthority),
        (Some(i), Some(d)) => Ok((i,d)),
    }
}

pub fn outcome(commit: bool) -> (code: i32)
    ensures (code == 1) == commit, (code == 2) == !commit,
{
    if commit { 1 } else { 2 }
}

pub open spec fn escaped(bytes: Seq<u8>) -> Seq<u8>
    decreases bytes.len(),
{
    if bytes.len() == 0 { Seq::empty() }
    else if bytes.last() == 0 { escaped(bytes.drop_last()).push(92u8).push(48u8) }
    else { escaped(bytes.drop_last()).push(bytes.last()) }
}

// Preserve every non-NUL byte and spell embedded NUL as two bytes "\0".
pub fn escape(bytes: &[u8]) -> (out: Vec<u8>)
    ensures
        out@ == escaped(bytes@),
        forall|i: int| 0 <= i < out.len() ==> out[i] != 0,
{
    let mut v = Vec::new();
    let mut n = 0usize;
    while n < bytes.len()
        invariant
            0 <= n <= bytes.len(),
            v@ == escaped(bytes@.take(n as int)),
            forall|i: int| 0 <= i < v.len() ==> v[i] != 0,
        decreases bytes.len() - n,
    {
        proof {
            let prefix = bytes@.take(n as int + 1);
            assert(prefix.drop_last() =~= bytes@.take(n as int));
            assert(prefix.last() == bytes@[n as int]);
        }
        if bytes[n] == 0 {
            v.push(92u8);
            v.push(48u8);
        } else {
            v.push(bytes[n]);
        }
        n += 1;
    }
    assert(bytes@.take(n as int) =~= bytes@);
    v
}


// The vstd comparison requirement is the standard ordered-map contract.
// The adapter supplies the Weak operations. A live duplicate cannot replace
// a binding, and a successful insert publishes the supplied owner's Weak.
pub fn claim<K: Ord,V,S,L: Fn(&V) -> bool,D: Fn(&S) -> V>(
    map: &mut BTreeMap<K,V>, key: K, owner: &S, live: L, downgrade: D,
) -> (ok: bool)
    requires
        vstd::laws_cmp::obeys_cmp::<K>(),
        forall|v: &V| live.requires((v,)),
        downgrade.requires((owner,)),
    ensures
        !old(map)@.contains_key(key) ==> ok,
        old(map)@.contains_key(key) ==> live.ensures((&old(map)@[key],),!ok),
        ok ==> final(map)@.contains_key(key)
            && final(map)@ == old(map)@.insert(key,final(map)@[key])
            && downgrade.ensures((owner,),final(map)@[key]),
        !ok ==> final(map)@ == old(map)@,
{
    if let Some(previous) = map.get(&key) {
        if live(previous) { return false; }
    }
    map.insert(key,downgrade(owner));
    true
}

// The adapter supplies a total identity comparison between a Weak and its
// Arc. The key lookup, comparison and optional removal use the same map.
pub fn withdraw<K: Ord,V,S,F: Fn(&V,&S) -> bool>(
    map: &mut BTreeMap<K,V>, key: &K, owner: &S, same: F,
) -> (removed: bool)
    requires
        vstd::laws_cmp::obeys_cmp::<K>(),
        forall|v: &V| same.requires((v,owner)),
    ensures
        !old(map)@.contains_key(*key) ==> !removed,
        old(map)@.contains_key(*key) ==> same.ensures((&old(map)@[*key],owner),removed),
        removed ==> final(map)@ == old(map)@.remove(*key),
        !removed ==> final(map)@ == old(map)@,
{
    if let Some(current) = map.get(key) {
        if same(current,owner) {
            map.remove(key);
            return true;
        }
    }
    false
}

// Only the current owner can publish its validated replacement. Downgrade
// happens before either assignment, while the old owner is still live.
pub fn replace_binding<W,S,F: Fn(&W,&S) -> bool,D: Fn(&S) -> W>(
    binding: &mut W, owner: &mut S, new_owner: S, same: F, downgrade: D,
) -> (changed: bool)
    requires
        same.requires((&*old(binding),&*old(owner))),
        downgrade.requires((&new_owner,)),
    ensures
        same.ensures((&*old(binding),&*old(owner)),changed),
        changed ==> downgrade.ensures((&new_owner,),*final(binding)) && *final(owner) == new_owner,
        !changed ==> *final(binding) == *old(binding) && *final(owner) == *old(owner),
{
    if !same(binding,owner) { return false; }
    *binding = downgrade(&new_owner);
    *owner = new_owner;
    true
}

#[cfg(any(feature = "native", verus_keep_ghost))]
pub fn authorized_table(tables: &std::collections::BTreeSet<u64>, table: u64) -> (ok: bool)
    ensures ok == tables@.contains(table),
{
    tables.contains(&table)
}

pub enum Access { ReadOnly, MainReadOnly, ReadWrite }

// The request-level restriction covers attached catalogs as well. URI
// mode=ro on an otherwise writable open restricts only the main catalog.
pub fn access(readonly: bool, effective_readonly: bool) -> (kind: Access)
    ensures
        (kind == Access::ReadOnly) == readonly,
        (kind == Access::MainReadOnly) == (!readonly && effective_readonly),
        (kind == Access::ReadWrite) == (!readonly && !effective_readonly),
{
    if readonly { Access::ReadOnly }
    else if effective_readonly { Access::MainReadOnly }
    else { Access::ReadWrite }
}

} // verus!
