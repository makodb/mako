//! Connection-level model of the Mako SQLite binding. See connection.md for
//! domains, boundary events supplied by the executor and remaining gaps.
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;

pub open spec const OK: int = 0;
pub open spec const ERROR: int = 1;
pub open spec const BUSY: int = 5;
pub open spec const NOMEM: int = 7;
pub open spec const CANTOPEN: int = 14;
pub open spec const MISUSE: int = 21;
pub open spec const ABORT_ROLLBACK: int = 516;

pub enum Life { Live, Sick, Zombie, Dead }
pub enum Txn { None, Read, Write }

pub struct Slot {
    pub name: Bytes,
    pub file: Option<Bytes>,
    pub readonly: bool,
    pub instantiated: bool,
    pub txn: Txn,
}

pub struct Handles {
    pub statements: nat,
    pub running: nat,
    pub blobs: nat,
    pub backups: nat,
}

pub struct Diagnostic {
    pub code: int,
    pub detail: Option<Bytes>,
    pub offset: int,
    pub malloc_failed: bool,
}

pub struct Callback {
    pub function: nat,
    pub context: nat,
}

pub enum Busy { Off, Timeout(nat), Handler(Callback) }

pub struct Client {
    pub address: nat,
    pub destructor: Option<nat>,
    pub order: nat,
}

pub struct Counts {
    pub direct: nat,
    pub total: nat,
    pub rowid: int,
}

// One connection per value. Names, filenames and diagnostic text are
// immutable byte sequences without their terminal NUL. An owner identifier
// is fresh for each handle, even when libc reuses the same address.
pub struct Connection {
    pub owner: nat,
    pub life: Life,
    pub logical: bool,
    pub refs: Handles,
    pub slots: Map<int, Slot>,
    pub schema_epoch: nat,
    pub error: Diagnostic,
    pub error_epoch: nat,
    pub wide_epoch: nat,
    pub extended: bool,
    pub autocommit: bool,
    pub counts: Counts,
    pub interrupted: bool,
    pub busy: Busy,
    pub progress: Option<(nat, Callback)>,
    pub prepare_epoch: nat,
    pub config: Map<int, bool>,
    pub limits: Map<int, int>,
    pub clients: Map<Bytes, Client>,
    pub next_order: nat,
}

pub open spec fn live(c: Connection) -> bool {
    c.life == Life::Live
}

pub open spec fn inspectable(c: Connection) -> bool {
    live(c) || c.life == Life::Sick
}

pub open spec fn retained(c: Connection) -> bool {
    c.refs.statements + c.refs.blobs + c.refs.backups > 0
}

pub open spec fn hard_limit(id: int) -> int {
    if id == 0 || id == 1 { 1_000_000_000 }
    else if id == 2 { 2000 }
    else if id == 3 || id == 6 || id == 10 { 1000 }
    else if id == 4 { 500 }
    else if id == 5 { 250_000_000 }
    else if id == 7 { 10 }
    else if id == 8 { 50_000 }
    else if id == 9 { 32_766 }
    else if id == 11 { 8 }
    else { -1 }
}

pub open spec fn bool_option(op: int) -> bool {
    op == 1002 || op == 1003 || op == 1010 || op == 1011 || op == 1012
    || op == 1013 || op == 1014 || op == 1015 || op == 1017
}

// An OpenRequest describes the result of decoding the name and flags.
// "access" is the low three bits. Parser errors include illegal URI
// escalations. Provider failures carry the original extended diagnostic.
pub struct OpenRequest {
    pub access: int,
    pub decoded_name: Bytes,
    pub private_db: bool,
    pub uri_readonly: bool,
    pub vfs: bool,
    pub parse_error: Option<int>,
}

pub struct OpenEnv {
    pub owner: nat,
    pub registered: Set<Bytes>,
    pub init_error: Option<int>,
    pub provider_error: Option<Diagnostic>,
    pub config_defaults: Map<int, bool>,
    pub main: Bytes,
    pub temp: Bytes,
}

pub open spec fn diagnostic(code: int) -> Diagnostic {
    Diagnostic { code, detail: None, offset: -1, malloc_failed: code == NOMEM }
}

pub open spec fn open_failure(req: OpenRequest, env: OpenEnv) -> Option<Diagnostic> {
    if req.access != 1 && req.access != 2 && req.access != 6 {
        Some(diagnostic(MISUSE))
    } else if req.parse_error.is_some() {
        Some(diagnostic(req.parse_error.unwrap()))
    } else if req.private_db && req.vfs {
        Some(diagnostic(ERROR))
    } else if !req.private_db && (req.vfs || !env.registered.contains(req.decoded_name)) {
        Some(diagnostic(CANTOPEN))
    } else {
        env.provider_error
    }
}

pub open spec fn initial(req: OpenRequest, env: OpenEnv) -> Connection {
    let fail = open_failure(req, env);
    let main = Slot {
        name: env.main,
        file: Some(if req.private_db { Seq::empty() } else { req.decoded_name }),
        readonly: req.access == 1 || req.uri_readonly, instantiated: true, txn: Txn::None,
    };
    let temp = Slot {
        name: env.temp, file: None, readonly: false, instantiated: false, txn: Txn::None,
    };
    Connection {
        owner: env.owner, logical: !req.private_db,
        life: if fail.is_some() { Life::Sick } else { Life::Live },
        refs: Handles { statements: 0, running: 0, blobs: 0, backups: 0 },
        slots: if fail.is_some() { Map::empty() } else { Map::empty().insert(0int, main).insert(1int, temp) },
        schema_epoch: 0,
        error: if fail.is_some() { fail.unwrap() } else { diagnostic(OK) },
        error_epoch: 0,
        wide_epoch: 0,
        extended: false,
        autocommit: true,
        counts: Counts { direct: 0, total: 0, rowid: 0 },
        interrupted: false, busy: Busy::Off, progress: None,
        prepare_epoch: 0, config: env.config_defaults,
        limits: Map::new(set![0int,1int,2int,3int,4int,5int,6int,7int,8int,9int,10int,11int], |id: int| if id == 11 { 0 } else { hard_limit(id) }),
        clients: Map::empty(), next_order: 0,
    }
}

pub open spec fn sqlite3_open_v2(req: OpenRequest, env: OpenEnv, out_valid: bool)
    -> (int, Option<Connection>)
{
    if !out_valid {
        (MISUSE, None)
    } else if env.init_error.is_some() {
        (env.init_error.unwrap(), None)
    } else {
        let c = initial(req, env);
        (c.error.code % 256, Some(c))
    }
}

pub open spec fn sqlite3_open(name: Bytes, private_db: bool, env: OpenEnv, out_valid: bool)
    -> (int, Option<Connection>)
{
    sqlite3_open_v2(OpenRequest {
        access: 6, decoded_name: name, private_db,
        uri_readonly: false, vfs: false, parse_error: None,
    }, env, out_valid)
}

// Final destruction drops all remaining catalog views. Open transactions
// are abandoned without publishing their writes. A zombie still serves
// outstanding handle operations until the last reference is released.
pub open spec fn retire(c: Connection) -> Connection {
    Connection {
        life: Life::Dead, slots: Map::empty(), autocommit: true,
        progress: None, busy: Busy::Off, ..c
    }
}

// Closing accepts a null input. The map identifies all client-data releases
// on acceptance. Their destructor order is descending Client.order.
// The non-null state is sampled after a close trace callback returns.
pub struct Close {
    pub rc: int,
    pub post: Option<Connection>,
    pub releases: Map<Bytes, Client>,
}

pub open spec fn close(db: Option<Connection>, deferred: bool, recursive: bool) -> Close {
    if db.is_none() {
        Close { rc: OK, post: None, releases: Map::empty() }
    } else {
        let c = db.unwrap();
        if !inspectable(c) {
            Close { rc: MISUSE, post: db, releases: Map::empty() }
        } else if recursive {
            Close { rc: BUSY, post: db, releases: Map::empty() }
        } else if !deferred && retained(c) {
            Close { rc: BUSY, post: Some(Connection {
                error: diagnostic(BUSY), error_epoch: c.error_epoch + 1, ..c
            }), releases: Map::empty() }
        } else {
            let drained = Connection { clients: Map::empty(), ..c };
            let post = if retained(c) {
                Connection { life: Life::Zombie, ..drained }
            } else { retire(drained) };
            Close { rc: OK, post: Some(post), releases: c.clients }
        }
    }
}

pub open spec fn sqlite3_close(db: Option<Connection>, recursive: bool) -> Close {
    close(db, false, recursive)
}

pub open spec fn sqlite3_close_v2(db: Option<Connection>, recursive: bool) -> Close {
    close(db, true, recursive)
}

pub enum Released { Statement(bool), Blob, Backup }

pub open spec fn release_allowed(c: Connection, item: Released) -> bool {
    &&& (live(c) || c.life == Life::Zombie)
    &&& c.refs.running <= c.refs.statements
    &&& match item {
        Released::Statement(active) => if active { c.refs.running > 0 } else { c.refs.statements > c.refs.running },
        Released::Blob => c.refs.blobs > 0,
        Released::Backup => c.refs.backups > 0,
    }
}

pub open spec fn release(c: Connection, item: Released) -> Connection
    recommends release_allowed(c, item)
{
    let h = c.refs;
    let refs = match item {
        Released::Statement(active) => Handles {
            statements: (h.statements - 1) as nat,
            running: if active { (h.running - 1) as nat } else { h.running }, ..h
        },
        Released::Blob => Handles { blobs: (h.blobs - 1) as nat, ..h },
        Released::Backup => Handles { backups: (h.backups - 1) as nat, ..h },
    };
    let post = Connection { refs, ..c };
    if c.life == Life::Zombie && !retained(post) {
        retire(post)
    } else { post }
}

pub proof fn unregistered_catalog_is_only_diagnostic(name: Bytes, env: OpenEnv)
    requires env.init_error.is_none(), !env.registered.contains(name)
    ensures
        sqlite3_open(name, false, env, true).0 == CANTOPEN,
        sqlite3_open(name, false, env, true).1.is_some(),
        sqlite3_open(name, false, env, true).1.unwrap().life == Life::Sick,
        sqlite3_open(name, false, env, true).1.unwrap().slots.dom().is_empty(),
        sqlite3_close(sqlite3_open(name, false, env, true).1, false).rc == OK,
{}

pub proof fn busy_close_keeps_ownership(c: Connection)
    requires live(c), retained(c)
    ensures
        sqlite3_close(Some(c), false).rc == BUSY,
        sqlite3_close(Some(c), false).releases.dom().is_empty(),
        sqlite3_close(Some(c), false).post.unwrap().clients == c.clients,
        live(sqlite3_close(Some(c), false).post.unwrap()),
        sqlite3_close_v2(Some(c), false).rc == OK,
        sqlite3_close_v2(Some(c), false).post.unwrap().life == Life::Zombie,
        sqlite3_close_v2(Some(c), false).post.unwrap().clients.dom().is_empty(),
        sqlite3_close_v2(Some(c), false).releases == c.clients,
        sqlite3_close_v2(sqlite3_close_v2(Some(c), false).post, false).rc == MISUSE,
{}

pub proof fn deferred_destruction(c: Connection, item: Released)
    requires release_allowed(c, item), c.life == Life::Zombie
    ensures
        release(c, item).refs.running <= release(c, item).refs.statements,
        (release(c, item).life == Life::Dead)
            == (c.refs.statements + c.refs.blobs + c.refs.backups == 1),
        (release(c, item).life == Life::Dead ==> release(c, item).slots.dom().is_empty()),
        (release(c, item).life == Life::Zombie ==> release(c, item).slots == c.slots),
        release(c, item).clients == c.clients,
{
    match item {
        Released::Statement(_) => {},
        Released::Blob => {},
        Released::Backup => {},
    }
}


// Database names use ASCII folding. None means the caller supplied NULL.
pub open spec fn fold(name: Bytes) -> Bytes {
    Seq::new(name.len(), |i: int| {
        let b = name[i];
        if 65 <= b <= 90 { (b + 32) as u8 } else { b }
    })
}

pub open spec fn matches_slot(c: Connection, name: Bytes, i: int) -> bool {
    c.slots.contains_key(i) && fold(c.slots[i].name) == fold(name)
}

pub open spec fn lookup(c: Connection, name: Option<Bytes>) -> Option<int> {
    match name {
        None => Some(0int),
        Some(s) => if exists|i: int| #[trigger] matches_slot(c, s, i) {
            Some(choose|i: int| #[trigger] matches_slot(c, s, i))
        } else { None },
    }
}

pub struct Borrowed {
    pub owner: nat,
    pub epoch: nat,
    pub contents: Bytes,
}

pub open spec fn catalog_borrow(c: Connection, bytes: Bytes) -> Borrowed {
    Borrowed { owner: c.owner, epoch: c.schema_epoch, contents: bytes }
}

pub open spec fn readable(c: Connection, b: Borrowed) -> bool {
    live(c) && b.owner == c.owner && b.epoch == c.schema_epoch
}

pub open spec fn sqlite3_db_name(c: Connection, slot: int) -> Option<Borrowed>
    recommends live(c)
{
    if slot >= 0 && c.slots.contains_key(slot) {
        Some(catalog_borrow(c, c.slots[slot].name))
    } else { None }
}

pub open spec fn sqlite3_db_filename(c: Connection, name: Option<Bytes>) -> Option<Borrowed>
    recommends live(c)
{
    match lookup(c, name) {
        Some(i) if c.slots.contains_key(i) => match c.slots[i].file {
            Some(bytes) => Some(catalog_borrow(c, bytes)),
            None => None,
        },
        _ => None,
    }
}

pub open spec fn sqlite3_db_readonly(c: Connection, name: Option<Bytes>) -> int
    recommends live(c)
{
    match lookup(c, name) {
        Some(i) if c.slots.contains_key(i) && c.slots[i].instantiated =>
            if c.slots[i].readonly { 1 } else { 0 },
        _ => -1,
    }
}

pub proof fn successful_open_has_main(name: Bytes, env: OpenEnv)
    requires
        env.init_error.is_none(),
        env.registered.contains(name),
        env.provider_error.is_none(),
    ensures
        sqlite3_open(name, false, env, true).0 == OK,
        live(sqlite3_open(name, false, env, true).1.unwrap()),
        sqlite3_db_readonly(sqlite3_open(name, false, env, true).1.unwrap(), None) == 0,
        sqlite3_db_filename(sqlite3_open(name, false, env, true).1.unwrap(), None).unwrap().contents == name,
        sqlite3_db_name(sqlite3_open(name, false, env, true).1.unwrap(), 1).unwrap().contents == env.temp,
{}

pub proof fn catalog_borrows_expire(c: Connection, i: int)
    requires live(c), i >= 0, c.slots.contains_key(i)
    ensures
        readable(c, sqlite3_db_name(c, i).unwrap()),
        !readable(Connection { schema_epoch: c.schema_epoch + 1, ..c }, sqlite3_db_name(c, i).unwrap()),
        !readable(sqlite3_close_v2(Some(c), false).post.unwrap(), sqlite3_db_name(c, i).unwrap()),
{}

// Error observers run after API admission synchronizes pending reprepare
// diagnostics. The low byte is the primary result code.
pub open spec fn sqlite3_extended_errcode(c: Connection) -> int
    recommends inspectable(c)
{
    if c.error.malloc_failed { NOMEM } else { c.error.code }
}

pub open spec fn sqlite3_errcode(c: Connection) -> int
    recommends inspectable(c)
{
    let n = sqlite3_extended_errcode(c);
    if c.extended { n } else { n % 256 }
}

pub open spec fn sqlite3_extended_result_codes(c: Connection, enabled: int) -> (Connection, int)
    recommends inspectable(c)
{
    (Connection { extended: enabled != 0, ..c }, OK)
}

pub open spec fn sqlite3_error_offset(c: Connection) -> int
    recommends inspectable(c)
{
    if c.error.code == OK { -1 } else { c.error.offset }
}

// Standard identifies a static UTF-8 entry in sqlite3_errstr_impl.
// Individual diagnostics may supply an owned description instead.
pub enum Message { Standard(int), Unknown, Detail(Bytes) }

pub open spec fn sqlite3_errstr(rc: int) -> Message {
    let primary = rc % 256;
    if rc == 100 || rc == 101 || rc == ABORT_ROLLBACK { Message::Standard(rc) }
    else if primary > 28 || primary == 2 || primary == 16 || primary == 22 || primary == 24 {
        Message::Unknown
    } else { Message::Standard(primary) }
}

// Payload denotes the same logical message in either output encoding.
// Absence of wide_generation denotes the UTF-8 encoding.
pub struct ErrorView {
    pub owner: nat,
    pub epoch: nat,
    pub wide_generation: Option<nat>,
    pub payload: Message,
}

pub open spec fn sqlite3_errmsg(c: Connection) -> ErrorView
    recommends inspectable(c)
{
    let payload = if c.error.malloc_failed { sqlite3_errstr(NOMEM) }
    else if c.error.code != OK && c.error.detail.is_some() { Message::Detail(c.error.detail.unwrap()) }
    else { sqlite3_errstr(c.error.code) };
    ErrorView { owner: c.owner, epoch: c.error_epoch, wide_generation: None, payload }
}

pub open spec fn sqlite3_errmsg16(c: Connection, allocation_fails: bool)
    -> (Connection, Option<ErrorView>)
    recommends inspectable(c)
{
    if !c.error.malloc_failed && allocation_fails { (c, None) }
    else {
        let next = c.wide_epoch + 1;
        (Connection { wide_epoch: next, ..c },
         Some(ErrorView { wide_generation: Some(next), ..sqlite3_errmsg(c) }))
    }
}

pub open spec fn valid_error_view(c: Connection, v: ErrorView) -> bool {
    inspectable(c) && v.owner == c.owner && v.epoch == c.error_epoch
        && (v.wide_generation.is_none() || v.wide_generation == Some(c.wide_epoch))
}

pub open spec fn publish(c: Connection, d: Diagnostic) -> Connection {
    Connection { error_epoch: c.error_epoch + 1, error: d, ..c }
}

pub proof fn masks_do_not_erase_diagnostics(c: Connection)
    requires inspectable(c)
    ensures
        sqlite3_errcode(sqlite3_extended_result_codes(c, 0).0) == sqlite3_extended_errcode(c) % 256,
        sqlite3_errcode(sqlite3_extended_result_codes(c, 1).0) == sqlite3_extended_errcode(c),
        sqlite3_error_offset(sqlite3_extended_result_codes(c, 1).0) == sqlite3_error_offset(c),
        sqlite3_errmsg(sqlite3_extended_result_codes(c, 0).0) == sqlite3_errmsg(c),
{}

pub proof fn wide_error_lifetime(c: Connection, next: Diagnostic)
    requires inspectable(c)
    ensures
        sqlite3_errmsg16(c, false).1.is_some(),
        sqlite3_errmsg16(c, false).1.unwrap().payload == sqlite3_errmsg(c).payload,
        valid_error_view(sqlite3_errmsg16(c, false).0, sqlite3_errmsg16(c, false).1.unwrap()),
        !valid_error_view(sqlite3_errmsg16(sqlite3_errmsg16(c, false).0, false).0,
                          sqlite3_errmsg16(c, false).1.unwrap()),
        !valid_error_view(publish(c, next), sqlite3_errmsg(c)),
{}

pub proof fn constraint_example()
    ensures sqlite3_errstr(2067) == sqlite3_errstr(19), sqlite3_errstr(516) != sqlite3_errstr(4)
{}


pub open spec fn configurable(c: Connection, op: int) -> bool {
    bool_option(op) && (op != 1011 || c.logical)
}

// The third return component is a store through pOut, when one occurs.
pub open spec fn sqlite3_db_config(c: Connection, op: int, value: int, out: bool)
    -> (Connection, int, Option<bool>)
    recommends live(c), configurable(c, op) ==> c.config.contains_key(op)
{
    if !configurable(c, op) { (c, ERROR, None) }
    else {
        let old = c.config[op];
        let target = if value < 0 { old } else { value != 0 };
        let next = if target == old { c }
        else { Connection {
            config: c.config.insert(op, target), prepare_epoch: c.prepare_epoch + 1, ..c
        }};
        (next, OK, if out { Some(target) } else { None })
    }
}

// Access to the schema table requires both of these flags. It remains
// subject to other checks such as read-only mode and catalog ownership.
pub open spec fn schema_write_enabled(c: Connection) -> bool
    recommends c.config.contains_key(1010), c.config.contains_key(1011)
{
    c.logical && !c.config[1010] && c.config[1011]
}

pub proof fn defensive_dominates_writable(c: Connection)
    requires live(c), c.config.contains_key(1010), c.config.contains_key(1011)
    ensures
        !schema_write_enabled(sqlite3_db_config(sqlite3_db_config(c, 1010, 1, false).0, 1011, 1, false).0),
        !schema_write_enabled(sqlite3_db_config(sqlite3_db_config(c, 1011, 1, false).0, 1010, 1, false).0),
{}

pub proof fn config_roundtrip(c: Connection, op: int, n: int)
    requires live(c), configurable(c, op), c.config.contains_key(op), n >= 0
    ensures ({
        let post = sqlite3_db_config(c, op, n, false).0;
        &&& sqlite3_db_config(post, op, -1, true) == (post, OK, Some(n != 0))
        &&& (post.prepare_epoch > c.prepare_epoch) == (c.config[op] != (n != 0))
        &&& sqlite3_db_config(post, op, n, false).0 == post
    })
{}

pub open spec fn sqlite3_limit(c: Connection, id: int, value: int) -> (Connection, int)
    recommends live(c), 0 <= id < 12 ==> c.limits.contains_key(id)
{
    if !(0 <= id < 12) { (c, -1) }
    else if value < 0 { (c, c.limits[id]) }
    else {
        let limit = if value > hard_limit(id) { hard_limit(id) }
            else if id == 0 && value < 30 { 30 }
            else { value };
        (Connection { limits: c.limits.insert(id, limit), ..c }, c.limits[id])
    }
}

pub proof fn private_writable_schema_is_refused(c: Connection, n: int)
    requires live(c), !c.logical
    ensures sqlite3_db_config(c, 1011, n, true) == (c, ERROR, None)
{}

pub proof fn limit_preserves_bounds(c: Connection, id: int, n: int)
    requires live(c), 0 <= id < 12, c.limits.contains_key(id), n >= 0
    ensures ({
        let (post, old) = sqlite3_limit(c, id, n);
        &&& old == c.limits[id]
        &&& 0 <= post.limits[id] <= hard_limit(id)
        &&& id == 0 ==> post.limits[id] >= 30
        &&& sqlite3_limit(post, id, -1) == (post, post.limits[id])
    })
{}

pub open spec fn sqlite3_busy_handler(c: Connection, hook: Option<Callback>) -> (Connection, int)
    recommends live(c)
{
    let busy = match hook { None => Busy::Off, Some(h) => Busy::Handler(h) };
    (Connection { busy, ..c }, OK)
}

pub open spec fn sqlite3_busy_timeout(c: Connection, ms: int) -> (Connection, int)
    recommends live(c)
{
    let busy = if ms <= 0 { Busy::Off } else { Busy::Timeout(ms as nat) };
    (Connection { busy, ..c }, OK)
}

pub open spec fn sqlite3_progress_handler(c: Connection, n: int, hook: Option<Callback>)
    -> Connection
    recommends live(c)
{
    let progress = if n > 0 && hook.is_some() { Some((n as nat, hook.unwrap())) } else { None };
    Connection { progress, ..c }
}

// A busy callback sees the prior invocation count for this lock event.
// A return of zero ends retries. Contention may also bypass the handler
// altogether, e.g. to avoid a deadlock. No callback may reenter the same
// connection to prepare, step, close, or modify its settings.
pub enum Contention {
    ReportBusy,
    Ask(Callback, nat),
    WaitUpTo(nat),
}

pub open spec fn contention(c: Connection, count: nat, slept_ms: nat, may_retry: bool)
    -> Contention
{
    if !may_retry { Contention::ReportBusy }
    else {
        match c.busy {
            Busy::Off => Contention::ReportBusy,
            Busy::Handler(cb) => Contention::Ask(cb, count),
            Busy::Timeout(ms) => if ms > slept_ms { Contention::WaitUpTo((ms - slept_ms) as nat) }
                else { Contention::ReportBusy },
        }
    }
}

pub enum CallbackResult { Retry(nat), GiveUp, Continue, Cancel }

pub open spec fn busy_return(count: nat, rc: int) -> CallbackResult {
    if rc == 0 { CallbackResult::GiveUp } else { CallbackResult::Retry(count + 1) }
}

pub open spec fn progress_return(rc: int) -> CallbackResult {
    if rc == 0 { CallbackResult::Continue } else { CallbackResult::Cancel }
}

// Explicit C-binding gap. The current implementation rejects even a
// request to clear the authorizer. Never infer installation from export.
pub open spec fn sqlite3_set_authorizer(c: Connection, hook: Option<Callback>)
    -> (Connection, int)
    recommends live(c)
{
    (c, ERROR)
}

// Separate target semantics for a future prepare-time authorization hook.
// A READ action can substitute NULL, DELETE must disable truncate, and a
// denied action prevents compilation. This is not a current implementation.
pub enum Authorization { Allow, Deny, NullColumn, RowDelete, Ignore, Invalid }

pub open spec fn authorization_decision(action: int, callback_code: int) -> Authorization {
    if callback_code == 0 { Authorization::Allow }
    else if callback_code == 1 { Authorization::Deny }
    else if callback_code != 2 { Authorization::Invalid }
    else if action == 20 { Authorization::NullColumn }
    else if action == 9 { Authorization::RowDelete }
    else { Authorization::Ignore }
}

pub proof fn settings_replace_callbacks(c: Connection, cb: Callback, count: nat, ms: nat)
    requires live(c), ms > 0
    ensures
        contention(sqlite3_busy_handler(sqlite3_busy_timeout(c, ms as int).0, Some(cb)).0,
            count, 0, true) == Contention::Ask(cb, count),
        contention(sqlite3_busy_timeout(sqlite3_busy_handler(c, Some(cb)).0, ms as int).0,
            count, ms, true) == Contention::ReportBusy,
        sqlite3_progress_handler(sqlite3_progress_handler(c, 1, Some(cb)), 0, Some(cb)).progress == None,
        sqlite3_set_authorizer(c, Some(cb)) == (c, ERROR),
        authorization_decision(20, 2) == Authorization::NullColumn,
        authorization_decision(9, 2) == Authorization::RowDelete,
{}

// Interrupt queries can run during callbacks. This operation signals the
// executor; it cannot reverse a durable decision or mutate the change counts.
pub open spec fn sqlite3_interrupt(c: Connection) -> Connection
    recommends live(c)
{
    Connection { interrupted: true, ..c }
}

pub open spec fn sqlite3_is_interrupted(c: Connection) -> int
    recommends live(c)
{
    if c.interrupted { 1 } else { 0 }
}

pub open spec fn enter_root_step(c: Connection) -> Connection {
    if c.refs.running == 0 { Connection { interrupted: false, ..c } } else { c }
}

pub proof fn interrupt_scope(c: Connection)
    requires live(c)
    ensures
        sqlite3_is_interrupted(sqlite3_interrupt(c)) == 1,
        sqlite3_interrupt(c).slots == c.slots,
        sqlite3_interrupt(c).counts == c.counts,
        sqlite3_interrupt(c).autocommit == c.autocommit,
        (sqlite3_is_interrupted(enter_root_step(sqlite3_interrupt(c))) == 1)
            == (c.refs.running > 0),
{}


// Client-data keys compare by byte content. The accessor returns the
// original pointer, including while the old destructor is running during
// replacement. A value of zero stands for the C null pointer.
pub open spec fn sqlite3_get_clientdata(c: Connection, name: Bytes) -> nat
    recommends inspectable(c)
{
    if c.clients.contains_key(name) { c.clients[name].address } else { 0 }
}

pub struct ClientStep {
    pub post: Connection,
    pub notify: Option<Callback>,
    // None means run notify, then resume the same operation on the updated
    // state after all nested callbacks. Some(rc) completes the operation.
    pub result: Option<int>,
}

pub open spec fn notify(destructor: Option<nat>, address: nat) -> Option<Callback> {
    match destructor {
        None => None,
        Some(function) => Some(Callback { function, context: address }),
    }
}

pub open spec fn sqlite3_set_clientdata(
    c: Connection, name: Bytes, value: nat, destructor: Option<nat>, allocation_fails: bool,
) -> ClientStep
    recommends inspectable(c)
{
    let exists = c.clients.contains_key(name);
    if exists && c.clients[name].destructor.is_some() {
        let old = c.clients[name];
        let pending = Client { destructor: None, ..old };
        ClientStep {
            post: Connection { clients: c.clients.insert(name, pending), ..c },
            notify: notify(old.destructor, old.address),
            result: None,
        }
    } else if value == 0 {
        ClientStep {
            post: Connection { clients: c.clients.remove(name), ..c },
            notify: None, result: Some(OK),
        }
    } else if !exists && allocation_fails {
        ClientStep { post: c, notify: notify(destructor, value), result: Some(NOMEM) }
    } else {
        let entry = Client { address: value, destructor, order: if exists {
            c.clients[name].order
        } else { c.next_order } };
        ClientStep {
            post: Connection {
                clients: c.clients.insert(name, entry),
                next_order: if exists { c.next_order } else { c.next_order + 1 },
                ..c
            },
            notify: None, result: Some(OK),
        }
    }
}

// During accepted-close cleanup, pop the newest remaining entry before
// invoking its callback. The resulting state is used for nested lookups.
pub open spec fn can_pop(c: Connection, key: Bytes) -> bool {
    &&& inspectable(c)
    &&& c.clients.contains_key(key)
    &&& forall|k: Bytes| #[trigger] c.clients.contains_key(k) && k != key
        ==> c.clients[k].order < c.clients[key].order
}

pub open spec fn pop_client(c: Connection, key: Bytes) -> (Connection, Option<Callback>)
    recommends can_pop(c, key)
{
    let old = c.clients[key];
    (Connection { clients: c.clients.remove(key), ..c }, notify(old.destructor, old.address))
}

pub proof fn replacement_notifies_once(c: Connection, key: Bytes, f: nat, value: nat)
    requires
        live(c), c.clients.contains_key(key),
        c.clients[key].destructor == Some(f),
    ensures ({
        let first = sqlite3_set_clientdata(c, key, value, None, false);
        let second = sqlite3_set_clientdata(first.post, key, value, None, false);
        &&& first.result.is_none()
        &&& first.notify == Some(Callback { function: f, context: c.clients[key].address })
        &&& sqlite3_get_clientdata(first.post, key) == c.clients[key].address
        &&& sqlite3_close_v2(Some(first.post), true).rc == BUSY
        &&& second.notify.is_none()
        &&& second.result == Some(OK)
        &&& sqlite3_get_clientdata(second.post, key) == value
        &&& (value == 0 ==> !second.post.clients.contains_key(key))
    })
{}

pub proof fn replacement_preserves_nested_writes(
    c: Connection, key: Bytes, other: Bytes, nested: nat, value: nat,
)
    requires
        live(c), c.clients.contains_key(key), c.clients[key].destructor.is_some(),
        key != other, !c.clients.contains_key(other), nested > 0,
    ensures ({
        let first = sqlite3_set_clientdata(c, key, value, None, false);
        let inner = sqlite3_set_clientdata(first.post, other, nested, None, false);
        let resume = sqlite3_set_clientdata(inner.post, key, value, None, false);
        &&& inner.result == Some(OK)
        &&& resume.result == Some(OK)
        &&& sqlite3_get_clientdata(resume.post, other) == nested
        &&& sqlite3_get_clientdata(resume.post, key) == value
    })
{}

pub proof fn registration_oom_returns_ownership(c: Connection, key: Bytes, f: nat, p: nat)
    requires live(c), !c.clients.contains_key(key), p > 0
    ensures ({
        let r = sqlite3_set_clientdata(c, key, p, Some(f), true);
        &&& r.post == c
        &&& r.notify == Some(Callback { function: f, context: p })
        &&& r.result == Some(NOMEM)
    })
{}

pub proof fn close_callback_observes_removed_key(c: Connection, name: Bytes)
    requires can_pop(c, name)
    ensures
        sqlite3_get_clientdata(pop_client(c, name).0, name) == 0,
        !can_pop(pop_client(c, name).0, name),
        pop_client(c, name).1 == notify(c.clients[name].destructor, c.clients[name].address),
{}

// The executor reports a slot transaction independently of BEGIN/COMMIT.
// A retained cursor may still own a read view after COMMIT.
pub open spec fn has_txn(c: Connection, i: int, t: Txn) -> bool {
    c.slots.contains_key(i) && c.slots[i].txn == t
}

pub open spec fn sqlite3_get_autocommit(c: Connection) -> int
    recommends live(c)
{
    if c.autocommit { 1 } else { 0 }
}

pub open spec fn sqlite3_txn_state(c: Connection, schema: Option<Bytes>) -> int
    recommends live(c)
{
    if schema.is_none() {
        if exists|i: int| #[trigger] has_txn(c, i, Txn::Write) { 2 }
        else if exists|i: int| #[trigger] has_txn(c, i, Txn::Read) { 1 }
        else { 0 }
    } else {
        match lookup(c, schema) {
            Some(i) if c.slots.contains_key(i) => match c.slots[i].txn {
                Txn::None => 0, Txn::Read => 1, Txn::Write => 2,
            },
            _ => -1,
        }
    }
}

pub open spec fn finish_transaction(c: Connection, readers: Set<int>) -> Connection
    recommends live(c), readers.subset_of(c.slots.dom())
{
    Connection {
        autocommit: true,
        slots: Map::new(c.slots.dom(), |i: int| Slot {
            txn: if readers.contains(i) { Txn::Read } else { Txn::None },
            ..c.slots[i]
        }),
        ..c
    }
}

pub proof fn txn_maximum_includes_named_schema(c: Connection, name: Bytes)
    requires live(c)
    ensures
        -1 <= sqlite3_txn_state(c, Some(name)) <= sqlite3_txn_state(c, None) <= 2,
        sqlite3_txn_state(c, Some(name)) == -1 <==> lookup(c, Some(name)).is_none(),
{
    if let Some(i) = lookup(c, Some(name)) {
        assert(matches_slot(c, name, i));
        assert(has_txn(c, i, c.slots[i].txn));
    }
}

pub proof fn retained_cursor_after_commit(c: Connection, i: int)
    requires live(c), c.slots.contains_key(i)
    ensures
        sqlite3_get_autocommit(finish_transaction(c, set![i])) == 1,
        sqlite3_txn_state(finish_transaction(c, set![i]), None) == 1,
{
    let after = finish_transaction(c, set![i]);
    assert(has_txn(after, i, Txn::Read));
    assert forall|j: int| !(#[trigger] has_txn(after, j, Txn::Write)) by {}
}

pub proof fn deferred_begin_before_access(c: Connection)
    requires live(c), c.autocommit, sqlite3_txn_state(c, None) == 0
    ensures
        sqlite3_get_autocommit(Connection { autocommit: false, ..c }) == 0,
        sqlite3_txn_state(Connection { autocommit: false, ..c }, None) == 0,
{
    let begun = Connection { autocommit: false, ..c };
    assert forall|i: int| !(#[trigger] has_txn(begun, i, Txn::Write)) by {
        assert(!has_txn(c, i, Txn::Write));
    }
    assert forall|i: int| !(#[trigger] has_txn(begun, i, Txn::Read)) by {
        assert(!has_txn(c, i, Txn::Read));
    }
}

pub open spec const MAX32: int = 2147483647;
pub open spec const MAX64: int = 9223372036854775807;

pub open spec fn sqlite3_changes64(c: Connection) -> int
    recommends live(c), c.counts.direct <= MAX64
{
    c.counts.direct as int
}

pub open spec fn sqlite3_changes(c: Connection) -> int
    recommends live(c), c.counts.direct <= MAX32
{
    sqlite3_changes64(c)
}

pub open spec fn sqlite3_total_changes64(c: Connection) -> int
    recommends live(c), c.counts.total <= MAX64
{
    c.counts.total as int
}

pub open spec fn sqlite3_total_changes(c: Connection) -> int
    recommends live(c), c.counts.total <= MAX32
{
    sqlite3_total_changes64(c)
}

pub open spec fn sqlite3_last_insert_rowid(c: Connection) -> int
    recommends live(c), -MAX64 - 1 <= c.counts.rowid <= MAX64
{
    c.counts.rowid
}

pub open spec fn sqlite3_set_last_insert_rowid(c: Connection, n: int) -> Connection
    recommends live(c), -MAX64 - 1 <= n <= MAX64
{
    Connection { counts: Counts { rowid: n, ..c.counts }, ..c }
}

// One completed DML event. Auxiliary changes include trigger and foreign
// key effects exactly once. A REPLACE victim contributes to neither count.
pub struct Dml {
    pub direct: nat,
    pub auxiliary: nat,
    pub last_rowid_insert: Option<int>,
}

pub open spec fn apply_dml(c: Connection, event: Dml) -> Connection
    recommends live(c)
{
    Connection {
        counts: Counts {
            direct: event.direct,
            total: c.counts.total + event.direct + event.auxiliary,
            rowid: match event.last_rowid_insert {
                None => c.counts.rowid,
                Some(n) => n,
            },
        },
        ..c
    }
}

// Alternative fine-grained event when the executor reports a trigger
// separately. Its already counted rows are excluded from later events.
pub open spec fn leave_trigger(saved: Counts, inner: Connection) -> Connection
    recommends live(inner)
{
    Connection { counts: Counts { total: inner.counts.total, ..saved }, ..inner }
}

pub proof fn trigger_restores_caller_state(c: Connection, event: Dml)
    requires
        live(c), c.counts.direct <= MAX32,
        -MAX64 - 1 <= c.counts.rowid <= MAX64,
        c.counts.total + event.direct + event.auxiliary <= MAX32,
    ensures
        sqlite3_last_insert_rowid(leave_trigger(c.counts, apply_dml(c, event)))
            == sqlite3_last_insert_rowid(c),
        sqlite3_changes(leave_trigger(c.counts, apply_dml(c, event))) == sqlite3_changes(c),
        sqlite3_total_changes(leave_trigger(c.counts, apply_dml(c, event)))
            == sqlite3_total_changes(c) + event.direct + event.auxiliary,
{}

pub proof fn rollback_keeps_insert_observations(c: Connection, event: Dml, n: int)
    requires
        live(c), !c.autocommit, event.last_rowid_insert == Some(n),
        -MAX64 - 1 <= n <= MAX64, c.counts.total + event.direct + event.auxiliary <= MAX64,
    ensures ({
        let after = finish_transaction(apply_dml(c, event), Set::empty());
        &&& sqlite3_get_autocommit(after) == 1
        &&& sqlite3_txn_state(after, None) == 0
        &&& sqlite3_last_insert_rowid(after) == n
        &&& sqlite3_changes64(after) == event.direct
        &&& sqlite3_total_changes64(after) == sqlite3_total_changes64(c)
            + event.direct + event.auxiliary
    }),
{
    let after = finish_transaction(apply_dml(c, event), Set::empty());
    assert forall|j: int| !(#[trigger] has_txn(after, j, Txn::Write)) by {}
    assert forall|j: int| !(#[trigger] has_txn(after, j, Txn::Read)) by {}
}

pub proof fn set_rowid_survives_non_insert(c: Connection, event: Dml, n: int)
    requires
        live(c), -MAX64 - 1 <= n <= MAX64, event.last_rowid_insert.is_none(),
        c.counts.total + event.direct + event.auxiliary <= MAX32,
    ensures ({
        let after = apply_dml(sqlite3_set_last_insert_rowid(c, n), event);
        &&& sqlite3_last_insert_rowid(after) == n
        &&& sqlite3_changes(after) == event.direct
        &&& sqlite3_total_changes(after) == sqlite3_total_changes(c)
            + event.direct + event.auxiliary
        &&& after == sqlite3_set_last_insert_rowid(apply_dml(c, event), n)
    }),
{}

// Execution boundaries at which a logical statement can consume the flag.
// The executor supplies the original outcome once Halt has started. A
// rollback failure leaves the cleanup outcome uncertain for the caller.
pub enum InterruptPoint { ReaderStep, WriterStep, HaltStarted }
pub enum InterruptAction {
    Unchanged,
    PreserveTransaction,
    Rollback,
    RollbackFailed(int),
    PreserveHalt,
}

pub open spec fn observe_interrupt(
    c: Connection, at: InterruptPoint, cleanup_error: Option<int>, readers: Set<int>,
) -> (Connection, InterruptAction)
    recommends live(c), c.logical, readers.subset_of(c.slots.dom())
{
    if sqlite3_is_interrupted(c) == 0 { (c, InterruptAction::Unchanged) }
    else {
        match at {
            InterruptPoint::ReaderStep => (c, InterruptAction::PreserveTransaction),
            InterruptPoint::HaltStarted => (c, InterruptAction::PreserveHalt),
            InterruptPoint::WriterStep => match cleanup_error {
                None => (finish_transaction(c, readers), InterruptAction::Rollback),
                Some(rc) => (c, InterruptAction::RollbackFailed(rc)),
            }
        }
    }
}

pub proof fn interrupt_cannot_reverse_halt(c: Connection, error: Option<int>)
    requires live(c), c.logical
    ensures
        observe_interrupt(sqlite3_interrupt(c), InterruptPoint::HaltStarted, error, Set::empty())
            == (sqlite3_interrupt(c), InterruptAction::PreserveHalt),
        observe_interrupt(sqlite3_interrupt(c), InterruptPoint::ReaderStep, error, Set::empty())
            == (sqlite3_interrupt(c), InterruptAction::PreserveTransaction),
{}

pub proof fn interrupted_writer_needs_successful_cleanup(c: Connection, rc: int)
    requires live(c), c.logical, !c.autocommit
    ensures ({
        let signaled = sqlite3_interrupt(c);
        let fail = observe_interrupt(signaled, InterruptPoint::WriterStep, Some(rc), Set::empty());
        let ok = observe_interrupt(signaled, InterruptPoint::WriterStep, None, Set::empty());
        &&& fail.1 == InterruptAction::RollbackFailed(rc)
        &&& sqlite3_is_interrupted(fail.0) == 1
        &&& ok.1 == InterruptAction::Rollback
        &&& sqlite3_get_autocommit(ok.0) == 1
        &&& sqlite3_txn_state(ok.0, None) == 0
        &&& ok.0.counts == c.counts
    })
{
    let ok = observe_interrupt(sqlite3_interrupt(c), InterruptPoint::WriterStep, None, Set::empty());
    assert forall|i: int| !(#[trigger] has_txn(ok.0, i, Txn::Write)) by {}
    assert forall|i: int| !(#[trigger] has_txn(ok.0, i, Txn::Read)) by {}
}

// Callback protocol for calls targeting the *same* connection. Denied
// operations are outside the contract. A close attempt from a client-data
// replacement or during closing instead has defined SQLITE_BUSY behavior.
pub enum Frame { Busy, Progress, Replacing, Closing }
pub enum NestedCall { ObserveInterrupt, SignalInterrupt, GetClient, SetClient, Close, Mutate }
pub enum Permission { Allowed, Forbidden, ReturnBusy }

pub open spec fn reentry(frame: Frame, call: NestedCall) -> Permission {
    match call {
        NestedCall::SignalInterrupt | NestedCall::ObserveInterrupt => Permission::Allowed,
        NestedCall::Mutate => Permission::Forbidden,
        _ => if frame == Frame::Busy || frame == Frame::Progress { Permission::Forbidden }
             else if call == NestedCall::Close { Permission::ReturnBusy }
             else { Permission::Allowed },
    }
}

pub proof fn recursive_close_preserves_owner(c: Connection, frame: Frame)
    requires inspectable(c), reentry(frame, NestedCall::Close) == Permission::ReturnBusy
    ensures
        frame == Frame::Replacing || frame == Frame::Closing,
        sqlite3_close(Some(c), true).post == Some(c),
        sqlite3_close_v2(Some(c), true).post == Some(c),
        sqlite3_close(Some(c), true).rc == BUSY,
        sqlite3_close_v2(Some(c), true).rc == BUSY,
        reentry(frame, NestedCall::GetClient) == Permission::Allowed,
{}

pub proof fn busy_and_progress_return_polarity(count: nat, rc: int, frame: Frame)
    requires frame == Frame::Busy || frame == Frame::Progress
    ensures
        (busy_return(count, rc) == CallbackResult::Retry(count + 1))
            == (progress_return(rc) == CallbackResult::Cancel),
        (busy_return(count, rc) == CallbackResult::GiveUp) == (rc == 0),
        reentry(frame, NestedCall::SetClient) == Permission::Forbidden,
        reentry(frame, NestedCall::Close) == Permission::Forbidden,
        reentry(frame, NestedCall::SignalInterrupt) == Permission::Allowed,
{}

} // verus!
