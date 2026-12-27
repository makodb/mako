//! SQLite connection-local statement protocol, abstracting compilation,
//! expression semantics, VM scheduling and codecs. See statements.md for
//! the model boundary and the obligations at each imported observation.
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;
pub type Text = Option<Bytes>;

pub enum Value {
    Null,
    Integer(i64),
    Real(u64), // IEEE 754 bits, excluding NaN
    Utf8(Bytes),
    Blob(Bytes),
}

pub struct Column {
    pub name: Bytes,
    pub declared: Text,
    pub database: Text,
    pub table: Text,
    pub origin: Text,
}

pub struct Plan {
    pub sql: Bytes,
    pub names: Seq<Text>, // holes and anonymous slots both have None
    pub columns: Seq<Column>,
    pub readonly: bool,
    pub explain: int,
}

pub enum Owner {
    Copy,
    Static(nat),
    Destroy(nat), // fresh obligation for one destructor invocation
}

pub struct Binding {
    pub value: Value,
    pub owner: Owner,
}

pub enum Phase {
    Ready,
    AtRow,
    Waiting, // retryable lock contention
    Exhausted,
    Failed,
}

pub struct Stmt {
    pub db: nat,
    pub id: nat,
    pub plan: Plan,
    pub flags: u32,
    pub legacy: bool,
    pub visible: bool,
    pub expired: bool,
    pub bindings: Seq<Binding>,
    pub phase: Phase,
    pub error: int, // detailed result retained until reset or finalize
    pub row: Seq<Value>,
    pub row_epoch: nat,
    pub plan_epoch: nat,
}

pub open spec fn failure(rc: int) -> bool {
    rc > 0 && 1 <= rc % 256 <= 28
}

pub open spec fn valid(s: Stmt) -> bool {
    &&& s.bindings.len() == s.plan.names.len()
    &&& 0 <= s.plan.explain <= 2
    &&& if s.phase == Phase::AtRow { 0 < s.row.len() == s.plan.columns.len() }
        else { s.row.len() == 0 }
    &&& if s.phase == Phase::Failed { failure(s.error) }
        else if s.phase == Phase::Waiting { s.error > 0 && s.error % 256 == 5 }
        else { s.error == 0 }
}

pub open spec fn copy(v: Value) -> Binding {
    Binding { value: v, owner: Owner::Copy }
}

pub open spec fn empty_slots(n: nat) -> Seq<Binding> {
    Seq::new(n, |i: int| copy(Value::Null))
}

// The lexer supplies a token sequence after skipping whitespace and comments.
// Semicolons in quoted strings, comments etc. are never Semi tokens.
pub enum Token { Semi, Explain, Create, Temp, Trigger, End, Other }
pub enum Scan { Empty, Complete, Normal, Explain, Create, Trigger, BodyEnd, End }

pub open spec fn scan_step(s: Scan, t: Token) -> Scan {
    match s {
        Scan::Trigger => if t == Token::Semi { Scan::BodyEnd } else { Scan::Trigger },
        Scan::BodyEnd => if t == Token::End { Scan::End }
                        else if t == Token::Semi { Scan::BodyEnd } else { Scan::Trigger },
        Scan::End => if t == Token::Semi { Scan::Complete } else { Scan::Trigger },
        _ => if t == Token::Semi { Scan::Complete }
             else if s == Scan::Create && t == Token::Temp { Scan::Create }
             else if s == Scan::Create && t == Token::Trigger { Scan::Trigger }
             else if s == Scan::Explain && t == Token::Other { Scan::Explain }
             else if s != Scan::Normal && s != Scan::Create && t == Token::Create { Scan::Create }
             else if (s == Scan::Complete || s == Scan::Empty) && t == Token::Explain {
                 Scan::Explain
             } else { Scan::Normal },
    }
}

pub open spec fn scan(ts: Seq<Token>) -> Scan
    decreases ts.len()
{
    if ts.len() == 0 { Scan::Empty }
    else { scan_step(scan(ts.drop_last()), ts.last()) }
}

pub open spec fn sqlite3_complete(tokens: Seq<Token>, lexer_finished: bool) -> int {
    if lexer_finished && scan(tokens) == Scan::Complete { 1 } else { 0 }
}

pub open spec fn sqlite3_complete16(tokens: Seq<Token>, lexer_finished: bool, oom: bool) -> int {
    if oom { 7 } else { sqlite3_complete(tokens, lexer_finished) }
}

// A parse observation is for the bounded input prefix and the given flags.
// `tail` is relative to the source buffer, even when the VM uses UTF-8.
pub struct Input {
    pub db: nat,
    pub fresh: nat,
    pub bytes: Bytes,
    pub nbyte: i32,
    pub first_nul: nat, // offset, or bytes.len() for bounded unterminated input
    pub retain_sql: bool,
}

pub struct Parse {
    pub tail: nat,
    pub rc: int,
    pub plan: Option<Plan>,
}

pub struct Prepared {
    pub tail: nat,
    pub rc: int,
    pub handle: Option<Stmt>,
}

pub open spec fn input_limit(q: Input) -> nat {
    if q.nbyte < 0 || q.first_nul <= q.nbyte { q.first_nul } else { q.nbyte as nat }
}

pub open spec fn initial(q: Input, p: Plan, legacy: bool, flags: u32) -> Stmt {
    Stmt {
        db: q.db, id: q.fresh, plan: p, flags, legacy, visible: q.retain_sql,
        expired: false, bindings: empty_slots(p.names.len()), phase: Phase::Ready,
        error: 0, row: Seq::empty(), row_epoch: 0, plan_epoch: 0,
    }
}

pub type Compiler = spec_fn(nat, Bytes, bool, u32) -> Parse;

pub open spec fn prepare(q: Input, compile: Compiler, wide: bool, legacy: bool, flags: u32,
                         r: Prepared) -> bool {
    let n = input_limit(q);
    let parse = compile(q.db, q.bytes.take(n as int), wide, flags);
    &&& n <= q.bytes.len()
    &&& (wide ==> q.first_nul % 2 == 0 || q.first_nul == q.bytes.len())
    &&& q.first_nul <= q.bytes.len()
    &&& (q.nbyte < 0 ==> q.first_nul + (if wide { 2nat } else { 1nat }) <= q.bytes.len())
    &&& parse.tail <= n
    &&& (wide ==> parse.tail % 2 == 0)
    &&& (parse.rc == 0 || failure(parse.rc))
    &&& (n == 0 ==> parse.rc == 0 && parse.plan is None)
    &&& (parse.rc != 0 ==> parse.plan is None)
    &&& r.rc == parse.rc && r.tail == parse.tail
    &&& match parse.plan {
        None => r.handle is None,
        Some(p) => {
            &&& parse.tail > 0
            &&& 0 <= p.explain <= 2
            &&& r.handle == Some(initial(q, p, legacy, flags))
        },
    }
}

pub open spec fn sqlite3_prepare(q: Input, c: Compiler, r: Prepared) -> bool {
    prepare(q, c, false, true, 0, r)
}

pub open spec fn sqlite3_prepare_v2(q: Input, c: Compiler, r: Prepared) -> bool {
    prepare(q, c, false, false, 0, r)
}

pub open spec fn sqlite3_prepare_v3(q: Input, c: Compiler, flags: u32, r: Prepared) -> bool {
    prepare(q, c, false, false, flags, r)
}

pub open spec fn sqlite3_prepare16(q: Input, c: Compiler, r: Prepared) -> bool {
    prepare(q, c, true, true, 0, r)
}

pub open spec fn sqlite3_prepare16_v2(q: Input, c: Compiler, r: Prepared) -> bool {
    prepare(q, c, true, false, 0, r)
}

pub open spec fn sqlite3_prepare16_v3(q: Input, c: Compiler, flags: u32, r: Prepared) -> bool {
    prepare(q, c, true, false, flags, r)
}

pub open spec fn sqlite3_db_handle(s: Stmt) -> nat { s.db }

pub open spec fn sqlite3_next_stmt(db: nat, list: Seq<Stmt>, after: Option<nat>, id: Option<nat>) -> bool {
    &&& forall|i: int| 0 <= i < list.len() ==> #[trigger] list[i].db == db
    &&& forall|i: int, j: int| 0 <= i < j < list.len() ==> #[trigger] list[i].id != #[trigger] list[j].id
    &&& exists|k: int| {
        &&& 0 <= k <= list.len()
        &&& if k == 0 { after is None } else { after == Some(list[k - 1].id) }
        &&& if k == list.len() { id is None } else { id == Some(#[trigger] list[k].id) }
    }
}

pub open spec fn sqlite3_sql(s: Stmt) -> Text {
    if s.visible { Some(s.plan.sql) } else { None }
}

pub open spec fn sqlite3_expanded_sql(s: Stmt, expand: spec_fn(Bytes, Seq<Value>, bool) -> Bytes,
                                     nested: bool, limit: nat, oom: bool) -> Text {
    let args = Seq::new(s.bindings.len(), |i: int| s.bindings[i].value);
    let text = expand(s.plan.sql, args, nested);
    if !s.visible || oom || text.len() > limit { None } else { Some(text) }
}

pub open spec fn sqlite3_stmt_busy(s: Option<Stmt>) -> bool {
    match s {
        Some(t) => t.phase == Phase::AtRow || t.phase == Phase::Waiting
            || (t.phase == Phase::Exhausted && t.plan.explain != 0),
        None => false,
    }
}

pub open spec fn sqlite3_stmt_isexplain(s: Option<Stmt>) -> int {
    match s { Some(t) => t.plan.explain, None => 0 }
}

pub open spec fn sqlite3_stmt_readonly(s: Option<Stmt>) -> bool {
    match s { Some(t) => t.plan.readonly, None => true }
}

pub open spec fn sqlite3_expired(s: Option<Stmt>) -> bool {
    match s { Some(t) => t.expired, None => true }
}

pub open spec fn same_source(a: Plan, b: Plan) -> bool {
    a.sql == b.sql && a.names == b.names
}

pub open spec fn sqlite3_stmt_explain(s: Stmt, mode: int, p: Plan, compile_rc: int,
                                     t: Stmt, rc: int) -> bool {
    &&& valid(s)
    &&& if mode == s.plan.explain {
        t == s && rc == 0
    } else if s.legacy || !s.visible || mode < 0 || mode > 2 {
        t == s && rc == 1
    } else if s.phase != Phase::Ready {
        t == s && rc == 5
    } else if compile_rc != 0 {
        failure(compile_rc) && rc == compile_rc && t == s
    } else {
        &&& same_source(p, s.plan) && p.explain == mode
        &&& t == Stmt { plan: p, plan_epoch: s.plan_epoch + 1, expired: mode == 0, ..s }
        &&& rc == 0
    }
}

pub open spec fn sqlite3_bind_parameter_count(s: Stmt) -> nat { s.plan.names.len() }

pub open spec fn sqlite3_bind_parameter_name(s: Stmt, i: int) -> Text {
    if 1 <= i <= s.plan.names.len() { s.plan.names[i - 1] } else { None }
}

pub open spec fn sqlite3_bind_parameter_index(s: Stmt, name: Bytes, i: int) -> bool {
    &&& 0 <= i <= s.plan.names.len()
    &&& (i != 0 ==> sqlite3_bind_parameter_name(s, i) == Some(name))
    &&& forall|j: int| 1 <= j <= s.plan.names.len() && (i == 0 || j < i)
            ==> sqlite3_bind_parameter_name(s, j) != Some(name)
}


// Bind ownership and error precedence. A release carries one detached
// destructor obligation per slot. It may reenter on a sibling statement.
pub struct BindCall {
    pub before: Option<Stmt>,
    pub index: int,
    pub limit: nat,
    pub oom: bool,
    pub after: Option<Stmt>,
    pub rc: int,
    pub released: Seq<nat>,
}

pub open spec fn drop_owner(x: Owner) -> Seq<nat> {
    match x { Owner::Destroy(id) => seq![id], _ => Seq::empty() }
}

pub open spec fn rejected(c: BindCall, b: Binding, rc: int) -> bool {
    c.rc == rc && c.before == c.after && c.released == drop_owner(b.owner)
}

pub open spec fn bind(c: BindCall, b: Binding, bytes: nat) -> bool {
    match c.before {
        None => rejected(c, b, 21),
        Some(s) => {
            &&& valid(s)
            &&& if s.phase != Phase::Ready {
                rejected(c, b, 21)
            } else if c.index < 1 || c.index > s.bindings.len() {
                rejected(c, b, 25)
            } else {
                let k = c.index - 1;
                let old = drop_owner(s.bindings[k].owner);
                let rc: int = if bytes > c.limit { 18 } else if c.oom { 7 } else { 0 };
                let slot = if rc == 0 { b } else { copy(Value::Null) };
                &&& c.rc == rc
                &&& c.released == if rc == 0 { old } else { old + drop_owner(b.owner) }
                &&& c.after == Some(Stmt { bindings: s.bindings.update(k, slot), ..s })
            }
        },
    }
}

pub open spec fn sqlite3_bind_int(c: BindCall, v: i32) -> bool {
    bind(c, copy(Value::Integer(v as i64)), 0)
}

pub open spec fn sqlite3_bind_int64(c: BindCall, v: i64) -> bool {
    bind(c, copy(Value::Integer(v)), 0)
}

pub open spec fn sqlite3_bind_null(c: BindCall) -> bool {
    bind(c, copy(Value::Null), 0)
}

pub open spec fn sqlite3_bind_double(c: BindCall, bits: u64) -> bool {
    let abs = bits % 0x8000000000000000;
    let value = if abs > 0x7ff0000000000000 { Value::Null } else { Value::Real(bits) };
    bind(c, copy(value), 0)
}

pub open spec fn sqlite3_bind_value(c: BindCall, v: Value) -> bool {
    bind(c, copy(v), match v {
        Value::Blob(data) => data.len(),
        Value::Utf8(data) => data.len(),
        _ => 0,
    })
}

pub open spec fn sqlite3_bind_blob64(c: BindCall, data: Option<Bytes>, n: u64, owner: Owner) -> bool {
    match data {
        None => sqlite3_bind_null(c),
        Some(bytes) => {
            &&& n <= bytes.len() || c.limit < n
            &&& bind(c, Binding { value: Value::Blob(bytes.take(n as int)), owner }, n as nat)
        },
    }
}

pub open spec fn sqlite3_bind_blob(c: BindCall, data: Option<Bytes>, n: i32, owner: Owner) -> bool {
    n >= 0 && sqlite3_bind_blob64(c, data, n as u64, owner)
}

pub open spec fn zeros(n: nat) -> Value {
    Value::Blob(Seq::new(n, |i: int| 0u8))
}

pub open spec fn sqlite3_bind_zeroblob(c: BindCall, n: i32) -> bool {
    // OP_Variable checks the length later for this entry point.
    bind(c, copy(zeros(if n < 0 { 0 } else { n as nat })), 0)
}

pub open spec fn sqlite3_bind_zeroblob64(c: BindCall, n: u64) -> bool {
    // The size check here precedes unbinding, even for a bad index.
    if c.before is Some && n > c.limit { rejected(c, copy(Value::Null), 18) }
    else { bind(c, copy(zeros(n as nat)), 0) }
}

pub enum Encoding { Utf8, Native16, Le16, Be16 }

pub struct StringArg {
    pub data: Option<Bytes>,
    pub first_nul: nat,
    pub owner: Owner,
    pub conversion_oom: bool, // UTF-16 retained for decoding on a later use
}

pub type Decode = spec_fn(Bytes, Encoding) -> Bytes;

pub open spec fn text_bind(c: BindCall, x: StringArg, n: nat, enc: Encoding, decode: Decode) -> bool {
    match x.data {
        None => sqlite3_bind_null(c),
        Some(bytes) => {
            let n = if enc == Encoding::Utf8 { n } else { (n - n % 2) as nat };
            let src = bytes.take(n as int);
            let text = if enc == Encoding::Utf8 { src } else { decode(src, enc) };
            &&& n <= bytes.len() || c.limit < n
            &&& if x.conversion_oom {
                // A failed conversion after successful installation keeps
                // the input and its owner. The value is its logical decoding.
                &&& enc != Encoding::Utf8
                &&& c.rc == 7
                &&& bind(BindCall { rc: 0, ..c }, Binding { value: Value::Utf8(text), owner: x.owner }, n)
            } else {
                bind(c, Binding { value: Value::Utf8(text), owner: x.owner }, n)
            }
        },
    }
}

pub open spec fn sqlite3_bind_text(c: BindCall, x: StringArg, n: i32) -> bool {
    let size = if n < 0 { x.first_nul } else { n as nat };
    text_bind(c, x, size, Encoding::Utf8, |data: Bytes, enc: Encoding| data)
}

pub open spec fn sqlite3_bind_text16(c: BindCall, x: StringArg, n: i32, decode: Decode) -> bool {
    let size = if n < 0 { x.first_nul } else { n as nat };
    text_bind(c, x, size, Encoding::Native16, decode)
}

pub open spec fn sqlite3_bind_text64(c: BindCall, x: StringArg, n: u64,
                                    enc: Encoding, decode: Decode) -> bool {
    let size = if n >= 0x8000000000000000 { x.first_nul } else { n as nat };
    text_bind(c, x, size, enc, decode)
}

pub open spec fn release_all(bs: Seq<Binding>) -> Seq<nat>
    decreases bs.len()
{
    if bs.len() == 0 { Seq::empty() }
    else { release_all(bs.drop_last()) + drop_owner(bs.last().owner) }
}

pub open spec fn sqlite3_clear_bindings(s: Stmt, t: Stmt, releases: Seq<nat>, rc: int) -> bool {
    &&& valid(s)
    &&& t == Stmt { bindings: empty_slots(s.bindings.len()), ..s }
    &&& releases == release_all(s.bindings)
    &&& rc == 0
}

// The VM boundary supplies one outcome for this statement, bindings, and
// cursor position. Waiting resumes at the current VM position. Another step
// after a terminal result restarts the VM, except for an EXPLAIN at EOF.
pub enum Outcome {
    Row(Seq<Value>),
    Lock(int),
    Failed { code: int, callback: bool },
    Done,
}

pub open spec fn legal_event(p: Plan, e: Outcome) -> bool {
    match e {
        Outcome::Row(row) => 0 < row.len() == p.columns.len(),
        Outcome::Lock(code) => code > 0 && code % 256 == 5,
        Outcome::Failed { code, callback } => failure(code),
        Outcome::Done => true,
    }
}

pub open spec fn phase(e: Outcome) -> Phase {
    match e {
        Outcome::Row(_) => Phase::AtRow,
        Outcome::Lock(_) => Phase::Waiting,
        Outcome::Failed { .. } => Phase::Failed,
        Outcome::Done => Phase::Exhausted,
    }
}

pub open spec fn cause(e: Outcome) -> int {
    match e {
        Outcome::Lock(code) => code,
        Outcome::Failed { code, .. } => code,
        _ => 0,
    }
}

pub open spec fn step_code(s: Stmt, e: Outcome, extended: bool) -> int {
    match e {
        Outcome::Row(_) => 100,
        Outcome::Done => 101,
        _ => {
            let detail = cause(e);
            let primary = detail % 256;
            let cb = match e { Outcome::Failed { callback, .. } => callback, _ => false };
            if (s.legacy || !s.visible) && (cb || (primary != 5 && primary != 21)) { 1 }
            else if extended { detail }
            else { primary }
        },
    }
}

pub open spec fn stepped(s: Stmt, p: Plan, rebuilt: bool, e: Outcome) -> Stmt {
    Stmt {
        plan: p,
        plan_epoch: if rebuilt { s.plan_epoch + 1 } else { s.plan_epoch },
        expired: s.expired && !rebuilt,
        row_epoch: s.row_epoch + 1,
        phase: phase(e),
        row: match e { Outcome::Row(row) => row, _ => Seq::empty() },
        error: cause(e),
        ..s
    }
}

pub open spec fn sqlite3_step(s: Stmt, p: Plan, rebuilt: bool, e: Outcome,
                             extended: bool, t: Stmt, rc: int) -> bool {
    &&& valid(s)
    &&& legal_event(p, e)
    &&& if rebuilt {
        &&& !s.legacy && !sqlite3_stmt_busy(Some(s))
        &&& same_source(s.plan, p) && s.plan.explain == p.explain
    } else {
        &&& p == s.plan
        &&& (s.expired && !sqlite3_stmt_busy(Some(s)) ==> e is Failed
                && (!s.legacy || cause(e) == 17))
    }
    &&& (s.phase == Phase::Exhausted && s.plan.explain != 0 ==> e == Outcome::Done)
    &&& t == stepped(s, p, rebuilt, e)
    &&& rc == step_code(s, e, extended)
}

// Late work on a partially evaluated RETURNING statement can fail. Each
// handle owns its saved diagnostic independently of subsequent sibling calls.
pub open spec fn finish_code(s: Stmt, late: int, extended: bool) -> int {
    let detail = if late != 0 { late } else { s.error };
    if extended { detail } else { detail % 256 }
}

pub open spec fn rewind(s: Stmt) -> Stmt {
    Stmt { phase: Phase::Ready, error: 0, row: Seq::empty(), row_epoch: s.row_epoch + 1, ..s }
}

pub open spec fn sqlite3_reset(s: Option<Stmt>, late: int, extended: bool, t: Option<Stmt>, rc: int) -> bool {
    match s {
        Some(a) => valid(a) && (late == 0 || failure(late))
            && t == Some(rewind(a)) && rc == finish_code(a, late, extended),
        None => t is None && rc == 0,
    }
}

pub open spec fn sqlite3_finalize(s: Option<Stmt>, late: int, extended: bool, t: Option<Stmt>,
                                 released: Seq<nat>, rc: int) -> bool {
    &&& t is None
    &&& match s {
        Some(a) => valid(a) && (late == 0 || failure(late))
            && released == release_all(a.bindings) && rc == finish_code(a, late, extended),
        None => released.len() == 0 && rc == 0,
    }
}


// Column metadata is indexed by the plan, independently of the row cursor.
pub type Wide = spec_fn(Bytes) -> Bytes;

pub open spec fn as_wide(t: Text, encode: Wide) -> Text {
    match t { None => None, Some(text) => Some(encode(text)) }
}

pub open spec fn column_valid(s: Stmt, i: int) -> bool {
    0 <= i < s.plan.columns.len()
}

pub open spec fn sqlite3_column_count(s: Stmt) -> nat {
    s.plan.columns.len()
}

pub open spec fn sqlite3_data_count(s: Option<Stmt>) -> nat {
    match s {
        Some(t) => if t.phase == Phase::AtRow { t.row.len() } else { 0 },
        None => 0,
    }
}

pub open spec fn sqlite3_column_name(s: Stmt, i: int, oom: bool) -> Text {
    if !oom && column_valid(s, i) { Some(s.plan.columns[i].name) } else { None }
}

pub open spec fn sqlite3_column_name16(s: Stmt, i: int, oom: bool, encode: Wide) -> Text {
    as_wide(sqlite3_column_name(s, i, oom), encode)
}

pub open spec fn sqlite3_column_database_name(s: Stmt, i: int, oom: bool) -> Text {
    if !oom && column_valid(s, i) { s.plan.columns[i].database } else { None }
}

pub open spec fn sqlite3_column_database_name16(s: Stmt, i: int, oom: bool, encode: Wide) -> Text {
    as_wide(sqlite3_column_database_name(s, i, oom), encode)
}

pub open spec fn sqlite3_column_table_name(s: Stmt, i: int, oom: bool) -> Text {
    if !oom && column_valid(s, i) { s.plan.columns[i].table } else { None }
}

pub open spec fn sqlite3_column_table_name16(s: Stmt, i: int, oom: bool, encode: Wide) -> Text {
    as_wide(sqlite3_column_table_name(s, i, oom), encode)
}

pub open spec fn sqlite3_column_origin_name(s: Stmt, i: int, oom: bool) -> Text {
    if !oom && column_valid(s, i) { s.plan.columns[i].origin } else { None }
}

pub open spec fn sqlite3_column_origin_name16(s: Stmt, i: int, oom: bool, encode: Wide) -> Text {
    as_wide(sqlite3_column_origin_name(s, i, oom), encode)
}

pub open spec fn sqlite3_column_decltype(s: Stmt, i: int, oom: bool) -> Text {
    if !oom && column_valid(s, i) { s.plan.columns[i].declared } else { None }
}

pub open spec fn sqlite3_column_decltype16(s: Stmt, i: int, oom: bool, encode: Wide) -> Text {
    as_wide(sqlite3_column_decltype(s, i, oom), encode)
}

pub struct Attr {
    pub declared: Text,
    pub collation: Bytes,
    pub not_null: bool,
    pub primary: bool,
    pub auto: bool,
}

// The schema resolver normalizes qualified names and maps aliases of rowid
// to the logical column. Missing columns and views cannot return attributes.
pub struct Table {
    pub is_view: bool,
    pub attrs: Map<Bytes, Attr>,
}

pub open spec fn sqlite3_table_column_metadata(
    resolve: spec_fn(Text, Bytes) -> Option<Table>, database: Text, name: Bytes, col: Text,
    load_rc: int, rc: int, out: Option<Attr>,
) -> bool {
    if load_rc != 0 {
        failure(load_rc) && rc == load_rc && out is None
    } else {
        match resolve(database, name) {
            None => rc == 1 && out is None,
            Some(table) => {
                if table.is_view { rc == 1 && out is None }
                else {
                    match col {
                        None => rc == 0 && out is None, // existence check
                        Some(c) => if table.attrs.contains_key(c) {
                            rc == 0 && out == Some(table.attrs[c])
                        } else { rc == 1 && out is None },
                    }
                }
            },
        }
    }
}

pub struct Conversion {
    pub int_to_text: spec_fn(i64) -> Bytes,
    pub real_to_text: spec_fn(u64) -> Bytes,
    pub int_to_real: spec_fn(i64) -> u64,
    pub real_to_int: spec_fn(u64) -> i64,
    pub parse_int: spec_fn(Bytes) -> i64,
    pub parse_real: spec_fn(Bytes) -> u64,
    pub utf16: Wide,
}

pub open spec fn rendered(v: Value, c: Conversion) -> Text {
    match v {
        Value::Null => None,
        Value::Integer(x) => Some((c.int_to_text)(x)),
        Value::Real(x) => Some((c.real_to_text)(x)),
        Value::Utf8(bytes) => Some(bytes),
        Value::Blob(bytes) => Some(bytes),
    }
}

// A valid row, live handle and in-range column are required by all ten
// accessors. Only the original (pre-conversion) type is specified.
pub open spec fn readable(s: Stmt, i: int) -> bool {
    valid(s) && s.phase == Phase::AtRow && 0 <= i < s.row.len()
}

pub open spec fn sqlite3_column_type(s: Stmt, i: int) -> int
    recommends readable(s, i)
{
    match s.row[i] {
        Value::Integer(_) => 1,
        Value::Real(_) => 2,
        Value::Utf8(_) => 3,
        Value::Blob(_) => 4,
        Value::Null => 5,
    }
}

pub open spec fn sqlite3_column_int64(s: Stmt, i: int, c: Conversion) -> i64
    recommends readable(s, i)
{
    match s.row[i] {
        Value::Null => 0,
        Value::Integer(x) => x,
        Value::Real(x) => (c.real_to_int)(x),
        Value::Utf8(bytes) => (c.parse_int)(bytes),
        Value::Blob(bytes) => (c.parse_int)(bytes),
    }
}

pub open spec fn sqlite3_column_int(s: Stmt, i: int, c: Conversion) -> i32
    recommends readable(s, i)
{
    sqlite3_column_int64(s, i, c) as i32
}

pub open spec fn sqlite3_column_double(s: Stmt, i: int, c: Conversion) -> u64
    recommends readable(s, i)
{
    match s.row[i] {
        Value::Null => 0,
        Value::Integer(x) => (c.int_to_real)(x),
        Value::Real(x) => x,
        Value::Utf8(bytes) => (c.parse_real)(bytes),
        Value::Blob(bytes) => (c.parse_real)(bytes),
    }
}

pub open spec fn sqlite3_column_text(s: Stmt, i: int, c: Conversion, oom: bool) -> Text
    recommends readable(s, i)
{
    if oom { None } else { rendered(s.row[i], c) }
}

pub open spec fn sqlite3_column_text16(s: Stmt, i: int, c: Conversion, oom: bool) -> Text
    recommends readable(s, i)
{
    as_wide(sqlite3_column_text(s, i, c, oom), c.utf16)
}

pub open spec fn sqlite3_column_blob(s: Stmt, i: int, c: Conversion, oom: bool) -> Option<Bytes>
    recommends readable(s, i)
{
    match sqlite3_column_text(s, i, c, oom) {
        Some(bytes) => if bytes.len() == 0 { None } else { Some(bytes) },
        None => None,
    }
}

pub open spec fn size(data: Text) -> nat {
    match data { None => 0, Some(bytes) => bytes.len() }
}

pub open spec fn sqlite3_column_bytes(s: Stmt, i: int, c: Conversion, oom: bool) -> nat
    recommends readable(s, i)
{
    match s.row[i] {
        Value::Blob(bytes) => bytes.len(),
        _ => size(sqlite3_column_text(s, i, c, oom)),
    }
}

pub open spec fn sqlite3_column_bytes16(s: Stmt, i: int, c: Conversion, oom: bool) -> nat
    recommends readable(s, i)
{
    match s.row[i] {
        Value::Blob(bytes) => bytes.len(),
        _ => size(sqlite3_column_text16(s, i, c, oom)),
    }
}

// `format` is the per-column generation. A pointer-invalidating conversion
// advances that generation. Recompilation can invalidate metadata separately.
pub struct Borrow {
    pub db: nat,
    pub id: nat,
    pub column: int,
    pub generation: nat,
    pub format: nat,
    pub metadata: bool,
}

pub open spec fn borrowed(s: Stmt, i: int, format: nat, metadata: bool) -> Borrow {
    Borrow { db: s.db, id: s.id, column: i, format, metadata,
             generation: if metadata { s.plan_epoch } else { s.row_epoch } }
}

pub open spec fn live(s: Option<Stmt>, b: Borrow, format: nat) -> bool {
    match s {
        None => false,
        Some(t) => {
            &&& b == borrowed(t, b.column, format, b.metadata)
            &&& if b.metadata { column_valid(t, b.column) } else { readable(t, b.column) }
        },
    }
}

pub open spec fn sqlite3_column_value(s: Stmt, i: int, format: nat) -> (Value, Borrow)
    recommends readable(s, i)
{
    (s.row[i], borrowed(s, i, format, false))
}

// An ordered stream of result rows from the VM before its first error.
// Text values here are C string observations. None is an SQL NULL field.
pub struct Frame {
    pub names: Seq<Bytes>,
    pub fields: Seq<Text>,
}

pub struct Batch {
    pub rows: Seq<Frame>,
    pub terminal: int,
}

pub open spec fn valid_batch(b: Batch) -> bool {
    &&& b.terminal == 0 || failure(b.terminal)
    &&& forall|i: int| 0 <= i < b.rows.len() ==> {
        &&& #[trigger] b.rows[i].fields.len() == b.rows[i].names.len()
        &&& b.rows[i].names.len() > 0
    }
}

pub type Callback = spec_fn(int, Frame) -> int;

pub open spec fn sqlite3_exec(b: Batch, callback: Option<Callback>, calls: nat, rc: int) -> bool {
    &&& valid_batch(b)
    &&& match callback {
        None => calls == 0 && rc == b.terminal,
        Some(f) => {
            &&& calls <= b.rows.len()
            &&& forall|i: int| 0 <= i < calls - 1 ==> #[trigger] f(i, b.rows[i]) == 0
            &&& if calls > 0 && f(calls - 1, b.rows[calls - 1]) != 0 {
                rc == 4 // SQLITE_ABORT at the first nonzero callback
            } else {
                calls == b.rows.len() && rc == b.terminal
            }
        },
    }
}

pub struct ResultTable {
    pub rows: nat,
    pub width: nat,
    pub cells: Seq<Text>,
}

pub type Tables = Map<nat, ResultTable>;

pub open spec fn width(b: Batch) -> nat {
    if b.rows.len() == 0 { 0 } else { b.rows[0].names.len() }
}

pub open spec fn rectangular(b: Batch) -> bool {
    forall|i: int| 0 <= i < b.rows.len() ==> #[trigger] b.rows[i].names.len() == width(b)
}

pub open spec fn flattened(b: Batch, t: ResultTable) -> bool {
    &&& t.rows == b.rows.len() && t.width == width(b)
    &&& t.cells.len() == (t.rows + 1) * t.width
    &&& forall|i: int| 0 <= i < t.width ==> #[trigger] t.cells[i] == Some(b.rows[0].names[i])
    &&& forall|i: int, j: int| 0 <= i < t.rows && 0 <= j < t.width
        ==> t.cells[(i + 1) * t.width + j] == #[trigger] b.rows[i].fields[j]
}

pub open spec fn sqlite3_get_table(b: Batch, oom: bool, heap: Tables, id: Option<nat>,
                                  after: Tables, rc: int) -> bool {
    let err = if oom { 7 } else if !rectangular(b) { 1 } else { b.terminal };
    &&& valid_batch(b)
    &&& rc == err
    &&& match id {
        Some(k) => {
            &&& rc == 0
            &&& !heap.contains_key(k) && after.contains_key(k)
            &&& flattened(b, after[k])
            &&& after == heap.insert(k, after[k])
        },
        None => rc != 0 && after == heap,
    }
}

pub open spec fn sqlite3_free_table(heap: Tables, id: Option<nat>, after: Tables) -> bool {
    match id {
        Some(k) => heap.contains_key(k) && after == heap.remove(k),
        None => heap == after,
    }
}

// Proofs of invariants across public calls.
pub proof fn prepared_ready(q: Input, c: Compiler, wide: bool, legacy: bool, flags: u32, r: Prepared)
    requires prepare(q, c, wide, legacy, flags, r)
    ensures
        r.tail <= q.bytes.len(),
        r.rc != 0 ==> r.handle is None,
        r.handle is Some ==> {
            let s = r.handle.unwrap();
            &&& valid(s) && !sqlite3_stmt_busy(Some(s)) && !sqlite3_expired(Some(s))
            &&& sqlite3_db_handle(s) == q.db && s.id == q.fresh
            &&& s.phase == Phase::Ready && sqlite3_data_count(Some(s)) == 0
            &&& forall|i: int| 0 <= i < s.bindings.len() ==> #[trigger] s.bindings[i] == copy(Value::Null)
        },
{
    let parse = c(q.db, q.bytes.take(input_limit(q) as int), wide, flags);
    if let Some(p) = parse.plan {
        let s = initial(q, p, legacy, flags);
        assert forall|i: int| 0 <= i < s.bindings.len() implies
            #[trigger] s.bindings[i] == copy(Value::Null) by {}
    }
}

pub proof fn zero_flags_preserve_prepare(q: Input, c: Compiler, r: Prepared)
    ensures
        sqlite3_prepare_v2(q, c, r) == sqlite3_prepare_v3(q, c, 0, r),
        sqlite3_prepare16_v2(q, c, r) == sqlite3_prepare16_v3(q, c, 0, r),
{}

pub proof fn name_lookup_unique(s: Stmt, name: Bytes, i: int, j: int)
    requires sqlite3_bind_parameter_index(s, name, i), sqlite3_bind_parameter_index(s, name, j)
    ensures i == j
{}

pub proof fn bind_single_slot(c: BindCall, b: Binding, n: nat, s: Stmt, t: Stmt, j: int)
    requires bind(c, b, n), c.before == Some(s), c.after == Some(t), c.rc == 0
    ensures
        valid(t),
        1 <= c.index <= sqlite3_bind_parameter_count(t),
        t.bindings[c.index - 1] == b,
        1 <= j <= t.bindings.len() && j != c.index ==> t.bindings[j - 1] == s.bindings[j - 1],
        c.released == drop_owner(s.bindings[c.index - 1].owner),
        s.phase == Phase::Ready && t.phase == Phase::Ready,
        t.id == s.id && t.db == s.db && t.plan == s.plan,
{}

pub proof fn invalid_target_releases_input(c: BindCall, b: Binding, n: nat, id: nat)
    requires
        bind(c, b, n), b.owner == Owner::Destroy(id),
        c.before is None || c.before.unwrap().phase != Phase::Ready
            || c.index < 1 || c.index > c.before.unwrap().bindings.len(),
    ensures
        c.after == c.before,
        c.rc == 21 || c.rc == 25,
        c.released == seq![id],
{}

pub proof fn clear_preserves_execution(s: Stmt, t: Stmt, freed: Seq<nat>, rc: int)
    requires sqlite3_clear_bindings(s, t, freed, rc)
    ensures
        valid(t) && t.plan == s.plan && t.phase == s.phase && s.row == t.row,
        sqlite3_stmt_busy(Some(t)) == sqlite3_stmt_busy(Some(s)),
        forall|i: int| 0 <= i < t.bindings.len() ==> #[trigger] t.bindings[i] == copy(Value::Null),
{}

pub proof fn step_invariant(s: Stmt, p: Plan, rebuilt: bool, e: Outcome,
                            ext: bool, t: Stmt, rc: int)
    requires sqlite3_step(s, p, rebuilt, e, ext, t, rc)
    ensures
        valid(t) && s.db == t.db && s.id == t.id && t.bindings == s.bindings,
        rc == 100 <==> t.phase == Phase::AtRow,
        rc == 101 <==> t.phase == Phase::Exhausted,
        rc == 100 ==> sqlite3_data_count(Some(t)) == sqlite3_column_count(t),
        rc != 100 ==> sqlite3_data_count(Some(t)) == 0,
        rc != 100 && rc != 101 ==> failure(rc),
        sqlite3_bind_parameter_count(s) == sqlite3_bind_parameter_count(t),
{
    match e {
        Outcome::Row(_) => {},
        Outcome::Lock(code) => {},
        Outcome::Failed { code, callback } => {},
        Outcome::Done => {},
    }
}

pub proof fn reset_keeps_bindings(s: Stmt, t: Stmt, late: int, rc: int)
    requires sqlite3_reset(Some(s), late, true, Some(t), rc)
    ensures
        valid(t) && s.db == t.db && s.id == t.id,
        t.phase == Phase::Ready && !sqlite3_stmt_busy(Some(t)),
        sqlite3_data_count(Some(t)) == 0 && t.error == 0,
        t.bindings == s.bindings && t.plan == s.plan,
        late == 0 ==> rc == s.error,
        late != 0 ==> rc == late,
{}

pub proof fn legacy_step_retains_error(s: Stmt, t: Stmt, code: int, callback: bool, ext: bool,
                                      rc: int, cleanup_ext: bool)
    requires
        s.legacy, code % 256 != 5 && code % 256 != 21,
        sqlite3_step(s, s.plan, false, Outcome::Failed { code, callback }, ext, t, rc),
    ensures
        rc == 1,
        sqlite3_reset(Some(t), 0, cleanup_ext, Some(rewind(t)), if cleanup_ext { code } else { code % 256 }),
        sqlite3_finalize(Some(t), 0, cleanup_ext, None, release_all(t.bindings),
                         if cleanup_ext { code } else { code % 256 }),
{
    step_invariant(s, s.plan, false, Outcome::Failed { code, callback }, ext, t, rc);
}

pub proof fn step_invalidates_previous_row(s: Stmt, p: Plan, rebuilt: bool, e: Outcome,
                                          ext: bool, t: Stmt, rc: int, i: int, f: nat, g: nat)
    requires sqlite3_step(s, p, rebuilt, e, ext, t, rc), readable(s, i)
    ensures
        live(Some(s), sqlite3_column_value(s, i, f).1, f),
        !live(Some(t), sqlite3_column_value(s, i, f).1, g),
        live(Some(t), borrowed(s, i, f, true), g) <==> !rebuilt && f == g,
{}

pub proof fn cleanup_pointer_lifetimes(s: Stmt, t: Stmt, late: int, ext: bool, rc: int,
                                       i: int, f: nat, g: nat)
    requires readable(s, i), sqlite3_reset(Some(s), late, ext, Some(t), rc)
    ensures
        f != g ==> !live(Some(s), sqlite3_column_value(s, i, f).1, g),
        !live(Some(t), sqlite3_column_value(s, i, f).1, g),
        live(Some(t), borrowed(s, i, f, true), f),
        sqlite3_finalize(Some(s), late, ext, None, release_all(s.bindings), rc),
        !live(None, borrowed(s, i, f, true), f),
        !live(None, sqlite3_column_value(s, i, f).1, g),
{}

pub proof fn explain_change_keeps_owners(s: Stmt, mode: int, p: Plan, compiler_rc: int, t: Stmt, rc: int)
    requires sqlite3_stmt_explain(s, mode, p, compiler_rc, t, rc)
    ensures
        valid(t) && s.bindings == t.bindings && sqlite3_sql(s) == sqlite3_sql(t),
        rc != 0 ==> t == s,
        rc == 0 ==> sqlite3_stmt_isexplain(Some(t)) == mode,
        sqlite3_stmt_busy(Some(s)) ==> s == t,
        rc == 0 && mode == 0 && s.plan.explain != 0 ==> sqlite3_expired(Some(t)),
{}

pub proof fn null_and_empty_observations(s: Stmt, i: int, c: Conversion)
    requires readable(s, i)
    ensures
        sqlite3_column_text(s, i, c, false) is None <==> sqlite3_column_type(s, i) == 5,
        sqlite3_column_blob(s, i, c, false) is None <==> sqlite3_column_bytes(s, i, c, false) == 0,
        s.row[i] == Value::Null ==> {
            &&& sqlite3_column_double(s, i, c) == 0
            &&& sqlite3_column_int(s, i, c) == 0
            &&& sqlite3_column_bytes16(s, i, c, false) == 0
        },
        s.row[i] == Value::Blob(Seq::empty()) ==> {
            &&& sqlite3_column_type(s, i) == 4
            &&& sqlite3_column_text(s, i, c, false) == Some(Seq::empty())
            &&& sqlite3_column_blob(s, i, c, false) is None
        },
{
    match s.row[i] {
        Value::Null => {},
        Value::Utf8(_) => {},
        Value::Blob(_) => {},
        Value::Integer(_) => {},
        Value::Real(_) => {},
    }
}

pub proof fn copy_outlives_source(s: Stmt, i: int, f: nat, c: BindCall, target: Stmt, t: Stmt)
    requires
        readable(s, i),
        c.before == Some(target), c.after == Some(t), c.rc == 0,
        sqlite3_bind_value(c, sqlite3_column_value(s, i, f).0),
    ensures
        t.bindings[c.index - 1].value == s.row[i],
        t.bindings[c.index - 1].owner == Owner::Copy,
        sqlite3_finalize(Some(s), 0, false, None, release_all(s.bindings), 0),
        !live(None, sqlite3_column_value(s, i, f).1, f),
{
    let v = s.row[i];
    bind_single_slot(c, copy(v), match v {
        Value::Blob(data) => data.len(),
        Value::Utf8(data) => data.len(),
        _ => 0,
    }, target, t, c.index);
}

pub proof fn conversion_failure_retains_input(c: BindCall, s: Stmt, t: Stmt, x: StringArg,
                                              n: i32, decode: Decode)
    requires
        sqlite3_bind_text16(c, x, n, decode), x.data is Some, x.conversion_oom,
        c.before == Some(s), c.after == Some(t),
    ensures
        c.rc == 7,
        1 <= c.index <= t.bindings.len(),
        t.bindings[c.index - 1].owner == x.owner,
        c.released == drop_owner(s.bindings[c.index - 1].owner),
{
    let size = if n < 0 { x.first_nul } else { n as nat };
    let bytes = (size - size % 2) as nat;
    let text = decode(x.data.unwrap().take(bytes as int), Encoding::Native16);
    bind_single_slot(BindCall { rc: 0, ..c }, Binding { value: Value::Utf8(text), owner: x.owner },
                     bytes, s, t, c.index);
}

pub proof fn callback_short_circuit(b: Batch, f: Callback, calls: nat, rc: int, i: int)
    requires
        sqlite3_exec(b, Some(f), calls, rc),
        0 <= i < b.rows.len(),
        f(i, b.rows[i]) != 0,
        forall|j: int| 0 <= j < i ==> #[trigger] f(j, b.rows[j]) == 0,
    ensures calls == i + 1, rc == 4
{
    if 0 < calls <= i {
        assert(f(calls - 1, b.rows[calls - 1]) == 0);
    }
}

pub proof fn table_round_trip(b: Batch, h: Tables, k: nat, post: Tables, rc: int)
    requires sqlite3_get_table(b, false, h, Some(k), post, rc)
    ensures
        rc == 0 && rectangular(b),
        sqlite3_free_table(post, Some(k), h),
        !sqlite3_free_table(h, Some(k), h.remove(k)),
        forall|i: int, j: int| 0 <= i < b.rows.len() && 0 <= j < width(b)
            ==> post[k].cells[(i + 1) * width(b) + j] == #[trigger] b.rows[i].fields[j],
{
    assert(post.remove(k) =~= h);
}

// Construct a nonempty execution and follow a destructor through the whole
// statement lifetime. No transition is required as a hypothesis.
pub proof fn lifecycle_witness(q: Input, p: Plan, bytes: Bytes, owner: nat, v: Value, c: Conversion)
    requires p.names.len() == 1, p.columns.len() == 1, p.explain == 0,
             bytes.len() <= 2147483647,
{
    let s = initial(q, p, false, 0);
    let input = Binding { value: Value::Blob(bytes), owner: Owner::Destroy(owner) };
    let bound = Stmt { bindings: seq![input], ..s };
    let call = BindCall { before: Some(s), after: Some(bound), index: 1,
                          limit: 2147483647, oom: false, rc: 0, released: Seq::empty() };
    assert(s.bindings[0] == copy(Value::Null));
    assert(s.bindings.update(0, input) =~= bound.bindings);
    assert(bytes.take(bytes.len() as int) =~= bytes);
    assert(sqlite3_bind_blob(call, Some(bytes), bytes.len() as i32, Owner::Destroy(owner)));
    let row = stepped(bound, p, false, Outcome::Row(seq![v]));
    assert(sqlite3_step(bound, p, false, Outcome::Row(seq![v]), false, row, 100));
    assert(readable(row, 0));
    assert(sqlite3_column_text(row, 0, c, false) == rendered(v, c));
    let done = stepped(row, p, false, Outcome::Done);
    assert(sqlite3_step(row, p, false, Outcome::Done, false, done, 101));
    assert(!live(Some(done), sqlite3_column_value(row, 0, 0).1, 0));
    let again = rewind(done);
    assert(sqlite3_reset(Some(done), 0, false, Some(again), 0));
    assert(again.bindings[0] == input);
    reveal_with_fuel(release_all, 2);
    assert(release_all(again.bindings) =~= seq![owner]);
    assert(sqlite3_finalize(Some(again), 0, false, None, seq![owner], 0));
}

pub proof fn trigger_completion(ts: Seq<Token>)
    requires scan(ts) == Scan::Trigger
    ensures
        sqlite3_complete(ts.push(Token::Semi), true) == 0,
        sqlite3_complete(ts.push(Token::Semi).push(Token::End), true) == 0,
        sqlite3_complete16(ts.push(Token::Semi).push(Token::End).push(Token::Semi), true, false) == 1,
{
    reveal_with_fuel(scan, 4);
    let body = ts.push(Token::Semi);
    let end = body.push(Token::End);
    assert(body.drop_last() =~= ts);
    assert(end.drop_last() =~= body);
    assert(end.push(Token::Semi).drop_last() =~= end);
}

pub proof fn metadata_encodings_agree(s: Stmt, i: int, encode: Wide)
    ensures
        sqlite3_column_name16(s, i, false, encode) is Some <==> column_valid(s, i),
        sqlite3_column_database_name16(s, i, false, encode) is None
            <==> sqlite3_column_database_name(s, i, false) is None,
        sqlite3_column_table_name16(s, i, false, encode) is None
            <==> sqlite3_column_table_name(s, i, false) is None,
        sqlite3_column_origin_name16(s, i, false, encode) is None
            <==> sqlite3_column_origin_name(s, i, false) is None,
        sqlite3_column_decltype16(s, i, false, encode) is None
            <==> sqlite3_column_decltype(s, i, false) is None,
{}

pub proof fn empty_slots_no_owners(n: nat)
    ensures release_all(empty_slots(n)) == Seq::<nat>::empty()
    decreases n
{
    if n > 0 {
        let m = (n - 1) as nat;
        empty_slots_no_owners(m);
        assert(empty_slots(n).drop_last() =~= empty_slots(m));
        assert(empty_slots(n).last() == copy(Value::Null));
        assert(release_all(empty_slots(n)) =~= Seq::<nat>::empty());
    }
}

pub proof fn clear_then_finalize(s: Stmt, t: Stmt, freed: Seq<nat>, rc: int, ext: bool, late: int)
    requires sqlite3_clear_bindings(s, t, freed, rc), late == 0 || failure(late)
    ensures
        sqlite3_finalize(Some(t), late, ext, None, Seq::empty(), finish_code(s, late, ext)),
        sqlite3_finalize(Some(s), late, ext, None, freed, finish_code(s, late, ext)),
{
    clear_preserves_execution(s, t, freed, rc);
    empty_slots_no_owners(s.bindings.len());
}

pub proof fn batch_witness(name: Bytes, field: Text)
{
    let frame = Frame { names: seq![name], fields: seq![field] };
    let b = Batch { rows: seq![frame], terminal: 0 };
    let t = ResultTable { rows: 1, width: 1, cells: seq![Some(name), field] };
    let h = Tables::empty();
    let post = h.insert(8, t);
    assert(valid_batch(b));
    assert(rectangular(b));
    assert(flattened(b, t));
    assert(sqlite3_exec(b, Some(|i: int, f: Frame| 1int), 1, 4));
    assert(sqlite3_get_table(b, false, h, Some(8), post, 0));
    table_round_trip(b, h, 8, post, 0);
}
}
