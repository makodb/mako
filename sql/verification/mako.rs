//! Ownership and diagnostics at the Mako-specific C boundary.
//! See mako.md for the meaning of the adapter inputs.
use vstd::prelude::*;
use crate::capi_verified as exec;

verus! {

pub type Bytes = Seq<u8>;
pub type Handle = nat;
pub type Thread = nat;
pub type Id = (u32, u32, u64, u64);

pub struct Diagnostic {
    pub code: i32,
    pub message: Bytes,
    pub kind: i32,
    pub id: Option<Id>,
    pub authority: Option<Handle>,
}

pub struct Scope {
    pub backend: Handle,
    pub table: u64,
    pub namespace: u128,
}

pub struct Catalog {
    pub owner: Handle,
    pub main: Scope,
    pub attachments: Map<Bytes, Scope>,
}

// The opaque registration holds both the exact name and owning identity.
pub struct Registration {
    pub name: Bytes,
    pub owner: Handle,
}

pub struct Connection {
    pub snapshot: Option<Catalog>,
    pub storage: Option<Diagnostic>,
}

// Allocation tokens are never reused, even at a recycled C address.
// References to backends in captured scopes and diagnostics are strong.
pub struct State {
    pub next: Handle,
    pub runtimes: Map<Handle, Set<u64>>,
    pub registry: Map<Bytes, Catalog>,
    pub connections: Map<Handle, Connection>,
    pub tls: Map<Thread, Diagnostic>,
    pub errors: Map<Handle, Diagnostic>,
}

pub struct Reply {
    pub post: State,
    pub code: i32,
    pub handle: Option<Handle>,
    pub error: Option<Handle>,
}

pub open spec fn status(s: State, code: i32) -> Reply {
    Reply { post: s, code, handle: None, error: None }
}

pub open spec fn success(s: State) -> Reply {
    Reply { post: State { next: s.next + 1, ..s }, code: 0, handle: Some(s.next), error: None }
}

pub open spec fn own(s: State, d: Diagnostic) -> State {
    State { errors: s.errors.insert(s.next,d), next: s.next + 1, ..s }
}

pub open spec fn failure(s: State, want: bool, d: Diagnostic) -> Reply {
    if want { Reply { post: own(s,d), code: d.code, handle: None, error: Some(s.next) } }
    else { status(s,d.code) }
}

pub open spec fn local(code: i32, kind: i32) -> Diagnostic {
    Diagnostic { code, kind, message: Seq::empty(), id: None, authority: None }
}

pub open spec fn registered(s: State, r: Registration) -> bool {
    s.registry.contains_key(r.name) && s.registry[r.name].owner == r.owner
}

// The provider supplies the parsed SQL-owned table set or a failure.
// A malformed JSON string and a NULL string are both local misuse.
pub open spec fn mako_sql_runtime_open(s: State, out: bool, want: bool, config_valid: bool,
                                      result: Result<Set<u64>,Diagnostic>) -> Reply {
    if !out { status(s,21) }
    else if !config_valid { failure(s,want,local(21,0)) }
    else { match result {
        Err(d) => failure(s,want,Diagnostic { authority: None, ..d }),
        Ok(tables) => success(State { runtimes: s.runtimes.insert(s.next,tables), ..s }),
    }}
}

pub open spec fn mako_sql_runtime_wait_ready(s: State, runtime: Option<Handle>, ms: u64,
    want: bool, wait: spec_fn(Handle,u64) -> Option<Diagnostic>) -> Reply {
    match runtime {
        Some(h) if s.runtimes.contains_key(h) => match wait(h,ms) {
            None => status(s,0),
            Some(d) => failure(s,want,Diagnostic { authority: None, ..d }),
        },
        _ => status(s,21),
    }
}

pub open spec fn mako_sql_runtime_close(s: State, runtime: Option<Handle>) -> State
    recommends runtime.is_some() ==> s.runtimes.contains_key(runtime.unwrap())
{
    match runtime {
        None => s,
        Some(h) => State { runtimes: s.runtimes.remove(h), ..s },
    }
}

pub struct Request {
    pub runtime: Option<Handle>,
    pub name: Option<Bytes>,
    pub table: u64,
    pub namespace: Option<u128>,
    pub provider_installed: bool,
}

pub open spec fn mako_sql_catalog_register(s: State, r: Request, out: bool, want: bool) -> Reply {
    if !out || r.runtime.is_none() || r.namespace.is_none()
        || !s.runtimes.contains_key(r.runtime.unwrap()) { status(s,21) }
    else if r.name.is_none() || !s.runtimes[r.runtime.unwrap()].contains(r.table) {
        failure(s,want,local(21,0))
    } else {
        let name = r.name.unwrap();
        if exec::reserved_bytes(name) || !r.provider_installed || s.registry.contains_key(name) {
            failure(s,want,local(1,3))
        } else {
            let main = Scope { backend: r.runtime.unwrap(), table: r.table, namespace: r.namespace.unwrap() };
            let catalog = Catalog { main, owner: s.next, attachments: Map::empty() };
            success(State { registry: s.registry.insert(name,catalog), ..s })
        }
    }
}

pub open spec fn mako_sql_catalog_initialize(s: State, catalog: Option<Registration>,
    want: bool, initialize: spec_fn(Scope) -> Option<Diagnostic>) -> Reply {
    match catalog {
        Some(r) if registered(s,r) => {
            let scope = s.registry[r.name].main;
            match initialize(scope) {
                None => status(s,0),
                Some(d) => failure(s,want,Diagnostic { authority: Some(scope.backend), ..d }),
            }
        },
        _ => status(s,21),
    }
}

pub open spec fn mako_sql_catalog_unregister(s: State, catalog: Option<Registration>) -> State {
    match catalog {
        Some(r) if registered(s,r) => State { registry: s.registry.remove(r.name), ..s },
        _ => s,
    }
}

// None includes an invalid UTF-8 attachment name. A decoded name contains
// no NUL. Unlike a registration, an attachment can have a file: prefix.
pub open spec fn mako_sql_catalog_configure_attachment(s: State, catalog: Option<Registration>,
    name: Option<Bytes>, target: Option<Registration>, want: bool) -> Reply {
    if catalog.is_none() || target.is_none() || name.is_none() ||
        !registered(s,catalog.unwrap()) || !registered(s,target.unwrap()) {
        failure(s,want,local(21,0))
    } else {
        let key = catalog.unwrap().name;
        let old = s.registry[key];
        let scope = s.registry[target.unwrap().name].main;
        let a = name.unwrap();
        if a.len() == 0 || a == seq![58u8,109,101,109,111,114,121,58]
            || old.main.backend != scope.backend
            || (old.attachments.contains_key(a) && old.attachments[a] != scope) {
            failure(s,want,local(1,0))
        } else {
            let new = Catalog { attachments: old.attachments.insert(a,scope), ..old };
            status(State { registry: s.registry.insert(key,new), ..s },0)
        }
    }
}

pub open spec fn retrieve(s: State, d: Diagnostic) -> Reply {
    Reply { post: own(s,d), code: 0, handle: None, error: Some(s.next) }
}

pub open spec fn mako_sql_last_open_error(s: State, thread: Thread, out: bool) -> Reply {
    if !out { status(s,21) }
    else if !s.tls.contains_key(thread) { status(s,12) }
    else { retrieve(State { tls: s.tls.remove(thread), ..s },s.tls[thread]) }
}

pub open spec fn mako_sql_storage_error(s: State, db: Option<Handle>, out: bool) -> Reply {
    if !out || db.is_none() || !s.connections.contains_key(db.unwrap()) { status(s,21) }
    else { match s.connections[db.unwrap()].storage {
        None => status(s,12),
        Some(d) => retrieve(s,Diagnostic { code: exec::storage_code(d.kind), ..d }),
    }}
}

pub open spec fn mako_sql_error_free(s: State, error: Option<Handle>) -> State
    recommends error.is_some() ==> s.errors.contains_key(error.unwrap())
{
    match error {
        None => s,
        Some(h) => State { errors: s.errors.remove(h), ..s },
    }
}

pub open spec fn live_error(s: State, error: Option<Handle>) -> bool {
    error.is_some() && s.errors.contains_key(error.unwrap())
}

pub open spec fn mako_sql_error_kind(s: State, error: Option<Handle>) -> i32
    recommends error.is_none() || live_error(s,error)
{
    if error.is_none() { 0 } else { s.errors[error.unwrap()].kind }
}

pub open spec fn mako_sql_error_message(s: State, error: Option<Handle>) -> (Option<Handle>,Bytes)
    recommends error.is_none() || live_error(s,error)
{
    match error {
        None => (None, Seq::empty()),
        Some(h) => (Some(h),exec::escaped(s.errors[h].message)),
    }
}

pub open spec fn mako_sql_error_transaction(s: State, error: Option<Handle>, out: bool)
    -> (i32, Option<Id>)
    recommends error.is_none() || live_error(s,error)
{
    if !out { (21,None) }
    else if error.is_none() || s.errors[error.unwrap()].id.is_none() { (12,None) }
    else { (0,s.errors[error.unwrap()].id) }
}

pub type Resolution = spec_fn(Handle,Id) -> Result<bool,Diagnostic>;

pub open spec fn route(s: State, e: Option<Handle>) -> Option<(Id,Handle)> {
    if !live_error(s,e) { None }
    else {
        let d = s.errors[e.unwrap()];
        if d.kind == 9 && d.id.is_some() && d.authority.is_some() {
            Some((d.id.unwrap(),d.authority.unwrap()))
        } else { None }
    }
}

// The optional integer denotes a write through outcome. Failure leaves
// caller storage unchanged, including when a fresh diagnostic is returned.
pub open spec fn mako_sql_error_resolve(s: State, e: Option<Handle>, out: bool, want: bool,
    resolve: Resolution) -> (Reply, Option<i32>) {
    if !out || route(s,e).is_none() { (status(s,21),None) }
    else {
        let (id,backend) = route(s,e).unwrap();
        match resolve(backend,id) {
            Ok(commit) => (status(s,0),Some(if commit { 1 } else { 2 })),
            Err(d) => (failure(s,want,Diagnostic {
                authority: Some(backend), code: exec::storage_code(d.kind), ..d
            }),None),
        }
    }
}

// C adapter refinement harnesses call the very functions compiled by
// mako-sql-capi. Tokens stand for the identity of opaque owned resources.
pub open spec fn backend_of(d: Option<u64>) -> Option<Handle> {
    match d { None => None, Some(k) => Some(k as nat) }
}

pub fn select_original(kind: i32, id: Option<Id>, backend: Option<u64>,
    Ghost(s): Ghost<State>, Ghost(h): Ghost<Handle>) -> (r: Result<(Id,u64), exec::Refusal>)
    requires s.errors.contains_key(h),
        s.errors[h].kind == kind, s.errors[h].id == id,
        s.errors[h].authority == backend_of(backend),
    ensures
        r.is_ok() == route(s,Some(h)).is_some(),
        r.is_ok() ==> route(s,Some(h)) == Some((r.unwrap().0,r.unwrap().1 as nat)),
        kind == 10 ==> r.is_err(),
{
    exec::original(kind,id,backend)
}

pub fn copy_id(id: Option<Id>, writable: bool, Ghost(s): Ghost<State>, Ghost(h): Ghost<Handle>)
    -> (r: (i32, Option<exec::SqlTransactionId>))
    requires s.errors.contains_key(h), s.errors[h].id == id,
    ensures ({
        let query = mako_sql_error_transaction(s,Some(h),writable);
        &&& query.0 == r.0
        &&& r.1.is_some() == query.1.is_some()
        &&& r.1.is_some() ==> {
            let v = r.1.unwrap();
            query.1 == Some((v.coordinator,v.worker,v.incarnation,v.attempt))
        }
    }),
{
    let mut local = id;
    let (code, value) = exec::take_slot(&mut local,writable);
    match value {
        Some((a,b,c,d)) => (code,Some(exec::identity(a,b,c,d))),
        None => (code,None),
    }
}

pub fn transfer_once<T>(slot: &mut Option<T>, writable: bool,
    Ghost(s): Ghost<State>, Ghost(thread): Ghost<Thread>) -> (result: (i32,Option<T>))
    requires old(slot).is_some() == s.tls.contains_key(thread),
    ensures ({
        let r = mako_sql_last_open_error(s,thread,writable);
        &&& result.0 == r.code
        &&& result.1.is_some() == r.error.is_some()
        &&& result.1.is_some() ==> result.1 == *old(slot)
        &&& final(slot).is_some() == r.post.tls.contains_key(thread)
        &&& !writable ==> *final(slot) == *old(slot)
    }),
{
    exec::take_slot(slot,writable)
}

pub fn finish_resolution<E>(answer: Result<bool,(i32,E)>, want: bool)
    -> (r: exec::Output<i32,E>)
    ensures
        r.value.is_some() == answer.is_ok(),
        r.value == Some(1) <==> answer == Ok(true),
        r.value == Some(2) <==> answer == Ok(false),
        r.error.is_some() == (want && answer.is_err()),
        match answer {
            Ok(_) => r.code == 0,
            Err((kind,e)) => r.code == exec::storage_code(kind) && r.code != 0
                && (!want || r.error == Some(e)),
        },
{
    let result = match answer {
        Ok(commit) => Ok(exec::outcome(commit)),
        Err((kind,e)) => Err((exec::primary(kind),e)),
    };
    exec::complete(result,want)
}

pub fn copy_message(raw: &[u8], Ghost(s): Ghost<State>, Ghost(h): Ghost<Handle>)
    -> (v: Vec<u8>)
    requires s.errors.contains_key(h), s.errors[h].message == raw@,
    ensures mako_sql_error_message(s,Some(h)) == (Some(h),v@),
        forall|i: int| 0 <= i < v.len() ==> v[i] != 0,
{
    exec::escape(raw)
}

pub proof fn no_table_escalation(s: State, tables: Set<u64>, table: u64,
    name: Bytes, prefix: u128)
    requires !tables.contains(table)
    ensures ({
        let opened = mako_sql_runtime_open(s,true,true,true,Ok(tables));
        let r = Request { runtime: opened.handle, table, name: Some(name),
                           namespace: Some(prefix), provider_installed: true };
        let refused = mako_sql_catalog_register(opened.post,r,true,true);
        &&& opened.code == 0 && refused.code == 21
        &&& refused.error.is_some() && refused.handle.is_none()
        &&& refused.post.registry == s.registry
        &&& refused.post.runtimes == opened.post.runtimes
    })
{}

pub proof fn registration_roundtrip(s: State, h: Handle, name: Bytes, table: u64, prefix: u128)
    requires s.runtimes.contains_key(h), s.runtimes[h].contains(table),
        !s.registry.contains_key(name), !exec::reserved_bytes(name),
    ensures ({
        let request = Request { runtime: Some(h), table, name: Some(name),
                                namespace: Some(prefix), provider_installed: true };
        let a = mako_sql_catalog_register(s,request,true,true);
        let r = Registration { name, owner: s.next };
        let duplicate = mako_sql_catalog_register(a.post,request,true,false);
        let closed = mako_sql_runtime_close(a.post,Some(h));
        &&& a.code == 0 && a.handle == Some(s.next) && a.error.is_none()
        &&& registered(closed,r)
        &&& closed.registry[name].main == (Scope {backend:h, table, namespace:prefix})
        &&& duplicate.code == 1 && duplicate.post == a.post
        &&& mako_sql_catalog_unregister(closed,Some(r)).registry == s.registry
    })
{
    assert(s.registry.insert(name,Catalog { owner:s.next, main:Scope {
        backend:h, table, namespace:prefix }, attachments:Map::empty() }).remove(name) =~= s.registry);
}

pub proof fn configure_preserves_readers(s: State, r: Registration, t: Registration, name: Bytes)
    requires registered(s,r), registered(s,t)
    ensures ({
        let a = mako_sql_catalog_configure_attachment(s,Some(r),Some(name),Some(t),false);
        &&& a.post.connections == s.connections
        &&& a.code != 0 ==> a.post == s
        &&& a.code == 0 ==> {
            &&& s.registry[r.name].main.backend == s.registry[t.name].main.backend
            &&& a.post.registry[r.name].attachments[name] == s.registry[t.name].main
            &&& mako_sql_catalog_configure_attachment(
                a.post,Some(r),Some(name),Some(t),false) == a
        }
    })
{
    let a = mako_sql_catalog_configure_attachment(s,Some(r),Some(name),Some(t),false);
    if a.code == 0 {
        let c = a.post.registry[r.name];
        assert(c.attachments.insert(name,c.attachments[name]) =~= c.attachments);
        assert(a.post.registry.insert(r.name,c) =~= a.post.registry);
    }
}

pub proof fn wait_does_not_destroy(s: State, h: Handle, ms: u64,
    wait: spec_fn(Handle,u64) -> Option<Diagnostic>)
    requires s.runtimes.contains_key(h)
    ensures ({
        let r = mako_sql_runtime_wait_ready(s,Some(h),ms,true,wait);
        &&& r.error.is_some() == wait(h,ms).is_some()
        &&& r.post.runtimes == s.runtimes
        &&& r.post.registry == s.registry
        &&& r.error.is_some() ==> route(r.post,r.error).is_none()
    })
{}

pub proof fn tls_transfer_only_once(s: State, thread: Thread, other: Thread)
    requires s.tls.contains_key(thread), s.tls.contains_key(other), other != thread
    ensures ({
        let a = mako_sql_last_open_error(s,thread,true);
        &&& mako_sql_last_open_error(s,thread,false).post == s
        &&& a.code == 0 && a.error == Some(s.next)
        &&& a.post.errors[s.next] == s.tls[thread]
        &&& mako_sql_last_open_error(a.post,thread,true) == status(a.post,12)
        &&& a.post.tls[other] == s.tls[other]
    })
{}

pub proof fn independent_copies(s: State, h: Handle)
    requires s.connections.contains_key(h), s.connections[h].storage.is_some()
    ensures ({
        let a = mako_sql_storage_error(s,Some(h),true);
        let b = mako_sql_storage_error(a.post,Some(h),true);
        let freed = mako_sql_error_free(b.post,a.error);
        &&& a.error != b.error && b.post.connections == s.connections
        &&& !live_error(freed,a.error) && live_error(freed,b.error)
        &&& route(freed,b.error) == route(a.post,a.error)
        &&& mako_sql_error_kind(freed,b.error) == s.connections[h].storage.unwrap().kind
        &&& mako_sql_error_message(freed,b.error).1 == mako_sql_error_message(a.post,a.error).1
    })
{}

pub proof fn uncertain_initialization_outlives_runtime(
    s: State, r: Registration, init: spec_fn(Scope) -> Option<Diagnostic>,
    d: Diagnostic, id: Id, resolve: Resolution, decision: bool,
)
    requires registered(s,r), s.runtimes.contains_key(s.registry[r.name].main.backend),
        init(s.registry[r.name].main) == Some(d), d.kind == 9, d.id == Some(id),
        resolve(s.registry[r.name].main.backend,id) == Ok(decision),
    ensures ({
        let failure = mako_sql_catalog_initialize(s,Some(r),true,init);
        let h = s.registry[r.name].main.backend;
        let after = mako_sql_runtime_close(mako_sql_catalog_unregister(failure.post,Some(r)),Some(h));
        let terminal = mako_sql_error_resolve(after,failure.error,true,true,resolve);
        &&& !registered(after,r) && !after.runtimes.contains_key(h)
        &&& route(after,failure.error) == Some((id,h))
        &&& terminal.0 == status(after,0)
        &&& terminal.1 == Some(if decision { 1i32 } else { 2i32 })
    })
{}

pub proof fn failed_resolution_cannot_reactivate(
    s: State, h: Handle, backend: Handle, id: Id, resolve: Resolution, d: Diagnostic,
)
    requires route(s,Some(h)) == Some((id,backend)), h < s.next, resolve(backend,id) == Err(d)
    ensures ({
        let (r,out) = mako_sql_error_resolve(s,Some(h),true,true,resolve);
        &&& r.code != 0 && out.is_none()
        &&& r.post.connections == s.connections
        &&& route(r.post,Some(h)) == Some((id,backend))
        &&& r.error == Some(s.next) && r.post.errors[s.next].authority == Some(backend)
        &&& mako_sql_error_resolve(s,Some(h),true,false,resolve).0.post == s
    })
{}

pub proof fn committed_failure_never_resolves(
    s: State, h: Handle, resolve: Resolution,
)
    requires s.errors.contains_key(h), s.errors[h].kind == 10
    ensures mako_sql_error_resolve(s,Some(h),true,true,resolve) == (status(s,21),None)
{}

// Concrete instantiation of the ordered map and all callback contracts.
// Positive numbers model live allocation identities and zero models an
// expired weak pointer. No map, identity or closure laws are hypotheses.
pub fn token_live(token: &u64) -> (yes: bool)
    ensures yes == (*token != 0)
{
    *token != 0
}

pub fn weak_token(owner: &u64) -> (weak: u64)
    ensures weak == *owner
{
    *owner
}

pub fn token_matches(current: &u64, owner: &u64) -> (yes: bool)
    ensures yes == (*current == *owner)
{
    *current == *owner
}

pub fn registry_history(key: u64, old_id: u64, new_id: u64)
    -> (map: std::collections::BTreeMap<u64,u64>)
    requires old_id != 0, new_id != 0, old_id != new_id,
    ensures map@ == Map::<u64,u64>::empty(),
{
    let mut bindings = std::collections::BTreeMap::new();
    bindings.insert(key,0u64);
    let first = exec::claim(&mut bindings,key,&old_id,token_live,weak_token);
    assert(first && bindings@[key] == old_id);
    let duplicate = exec::claim(&mut bindings,key,&new_id,token_live,weak_token);
    assert(!duplicate && bindings@[key] == old_id);
    let stale = exec::withdraw(&mut bindings,&key,&new_id,token_matches);
    assert(!stale && bindings@[key] == old_id);
    let dropped = exec::withdraw(&mut bindings,&key,&old_id,token_matches);
    assert(dropped && !bindings@.contains_key(key));
    assert(bindings@ =~= Map::<u64,u64>::empty());
    bindings
}

pub fn switch_binding(old_id: u64, new_id: u64) -> (pair: (u64,u64))
    requires old_id != new_id
    ensures pair == (new_id,new_id)
{
    let mut owner = old_id;
    let mut binding = old_id;
    let changed = exec::replace_binding(&mut binding,&mut owner,new_id,token_matches,weak_token);
    assert(changed && binding == owner && owner == new_id);
    let mut stale_owner = old_id;
    let stale = exec::replace_binding(&mut binding,&mut stale_owner,old_id,token_matches,weak_token);
    assert(!stale && stale_owner == old_id);
    (binding,owner)
}

} // verus!
