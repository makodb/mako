//! Observable contracts for SQLite application utilities.
//!
//! This is an abstract API model. See utilities.md for the C argument
//! projection, ownership convention, and obligations left to the adapter.
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;

// A pointer denotes a generation, not a machine address. Reuse of an address
// after free or realloc must not revive a previously issued capability.
pub struct Heap {
    pub blocks: Map<nat, Bytes>,
    pub next: nat,
}

pub open spec fn heap_ok(h: Heap) -> bool {
    h.next > 0 && forall |p: nat| #[trigger] h.blocks.contains_key(p) ==>
        0 < p < h.next && h.blocks[p].len() > 0
}

// Allocation contents are chosen by the allocator. The abstract block
// includes only the requested prefix of the physical allocation.
pub open spec fn alloc(h: Heap, n: int, fresh: Option<Bytes>, post: Heap, p: nat) -> bool {
    &&& heap_ok(h)
    &&& if n <= 0 || n > 0x7fff_feff || fresh.is_none() {
        post == h && p == 0
    } else {
        let b = fresh.unwrap();
        &&& b.len() == n
        &&& p == h.next
        &&& post == (Heap { blocks: h.blocks.insert(p, b), next: h.next + 1 })
    }
}

pub open spec fn sqlite3_malloc(h: Heap, n: i32, fresh: Option<Bytes>, post: Heap, p: nat) -> bool {
    alloc(h, n as int, fresh, post, p)
}

pub open spec fn sqlite3_malloc64(h: Heap, n: u64, fresh: Option<Bytes>, post: Heap, p: nat) -> bool {
    alloc(h, n as int, fresh, post, p)
}

pub open spec fn sqlite3_free(h: Heap, p: nat, post: Heap) -> bool {
    &&& heap_ok(h)
    &&& p == 0 || h.blocks.contains_key(p)
    &&& post == (if p == 0 { h } else { Heap { blocks: h.blocks.remove(p), ..h } })
}

pub open spec fn resize(h: Heap, p: nat, n: int, bytes: Option<Bytes>, post: Heap, q: nat) -> bool {
    if p == 0 {
        alloc(h, n, bytes, post, q)
    } else if n <= 0 {
        q == 0 && sqlite3_free(h, p, post)
    } else {
        let b = h.blocks[p];
        let k = if n < b.len() { n } else { b.len() as int };
        &&& heap_ok(h)
        &&& h.blocks.contains_key(p)
        &&& if bytes.is_none() || n > 0x7fff_feff {
            post == h && q == 0
        } else {
            &&& bytes.unwrap().take(k) == b.take(k)
            &&& alloc(Heap { blocks: h.blocks.remove(p), ..h }, n, bytes, post, q)
        }
    }
}

pub open spec fn sqlite3_realloc(h: Heap, p: nat, n: i32, bytes: Option<Bytes>, post: Heap, q: nat) -> bool {
    resize(h, p, n as int, bytes, post, q)
}

pub open spec fn sqlite3_realloc64(h: Heap, p: nat, n: u64, bytes: Option<Bytes>, post: Heap, q: nat) -> bool {
    resize(h, p, n as int, bytes, post, q)
}

pub proof fn allocation_preserves_other_buffers(h: Heap, n: u64, bytes: Option<Bytes>, post: Heap, p: nat)
    requires sqlite3_malloc64(h, n, bytes, post, p), p != 0
    ensures
        heap_ok(post),
        !h.blocks.contains_key(p),
        post.blocks.contains_key(p),
        post.blocks[p].len() == n,
        forall |r: nat| #[trigger] h.blocks.contains_key(r) ==>
            post.blocks.contains_key(r) && post.blocks[r] == h.blocks[r],
{}

pub proof fn realloc_failure_keeps_owner(h: Heap, n: i32, p: nat, post: Heap, b: Option<Bytes>)
    requires h.blocks.contains_key(p), n > 0, sqlite3_realloc(h, p, n, b, post, 0)
    ensures post == h, post.blocks.contains_key(p), post.blocks[p] == h.blocks[p]
{}

pub proof fn realloc_prefix_and_revocation(h: Heap, p: nat, post: Heap, q: nat, n: u64, b: Option<Bytes>)
    requires sqlite3_realloc64(h, p, n, b, post, q), p != 0, q != 0
    ensures
        !post.blocks.contains_key(p),
        post.blocks.contains_key(q),
        post.blocks[q].len() == n,
        forall |i: int| 0 <= i < n && i < h.blocks[p].len() ==>
            #[trigger] post.blocks[q][i] == h.blocks[p][i],
{
    let k = if n < h.blocks[p].len() { n as int } else { h.blocks[p].len() as int };
    assert forall |i: int| 0 <= i < n && i < h.blocks[p].len() implies
        #[trigger] post.blocks[q][i] == h.blocks[p][i] by {
        assert(b.unwrap().take(k)[i] == b.unwrap()[i]);
        assert(h.blocks[p].take(k)[i] == h.blocks[p][i]);
    }
}

pub proof fn malloc_free_round_trip(h: Heap, post: Heap, p: nat, b: Bytes)
    requires sqlite3_malloc(h, 1, Some(b), post, p), b.len() == 1
    ensures sqlite3_free(post, p, Heap { blocks: h.blocks, next: post.next })
{
    allocation_preserves_other_buffers(h, 1, Some(b), post, p);
    assert(post.blocks.remove(p) =~= h.blocks);
}

// The external clock is a monotone millisecond counter. The Mako adapter
// uses millisecond resolution. Scheduling can postpone wakeup.
pub open spec fn sqlite3_sleep(ms: i32, start: nat, end: nat, reported: i32) -> bool {
    reported == (if ms < 0 { 0 } else { ms }) && end >= start + reported
}

pub proof fn sleep_reports_scheduled_delay(ms: i32, start: nat, end: nat, reported: i32)
    requires sqlite3_sleep(ms, start, end, reported)
    ensures
        start <= end,
        ms <= 0 ==> reported == 0,
        ms > 0 ==> reported == ms && end - start >= ms,
{}

// printf conversion events are presented in order. The shim must free
// each consumed %z argument. A %n conversion observes the current emitted
// byte count, including the initial prefix for an append to a builder.
pub open spec fn consume_z(h: Heap, p: nat, post: Heap) -> bool {
    sqlite3_free(h, p, post)
}

pub open spec fn count_n(existing: Bytes, emitted: Bytes, observed: i32) -> bool {
    observed == existing.len() + emitted.len()
}

pub proof fn consumed_argument_cannot_be_reused(h: Heap, p: nat, post: Heap)
    requires consume_z(h, p, post), p != 0
    ensures !post.blocks.contains_key(p), forall |end:Heap| !(#[trigger] consume_z(post, p, end))
{}

// Repeated characters can be generated in indivisible doubling chunks.
// The first overflow permits a partial ordinary chunk. After that only
// complete chunks that fit will be emitted. Scratch failure ends the input.
pub struct Chunk {
    pub bytes: Bytes,
    pub indivisible: bool,
}

pub open spec fn fixed_emit(chunks: Seq<Chunk>, space: nat, overflow: bool) -> Bytes
    decreases chunks.len()
{
    if chunks.len() == 0 { Seq::empty() } else {
        let c = chunks[0];
        if c.bytes.len() <= space {
            c.bytes + fixed_emit(chunks.skip(1), (space - c.bytes.len()) as nat, overflow)
        } else if overflow || c.indivisible {
            fixed_emit(chunks.skip(1), space, true)
        } else { c.bytes.take(space as int) }
    }
}

pub proof fn fixed_emit_fits(chunks: Seq<Chunk>, space: nat, overflow: bool)
    ensures fixed_emit(chunks, space, overflow).len() <= space
    decreases chunks.len()
{
    if chunks.len() != 0 {
        let c = chunks[0];
        if c.bytes.len() <= space {
            fixed_emit_fits(chunks.skip(1), (space - c.bytes.len()) as nat, overflow);
        } else if overflow || c.indivisible {
            fixed_emit_fits(chunks.skip(1), space, true);
        }
    }
}

pub open spec fn sqlite3_vsnprintf(
    dst: nat, buffer: Bytes, n: i32, chunks: Seq<Chunk>, post: Bytes, result: nat,
) -> bool {
    &&& result == dst
    &&& if n <= 0 { post == buffer } else {
        let emitted = fixed_emit(chunks, (n - 1) as nat, false);
        &&& n <= buffer.len()
        &&& dst != 0
        &&& post == emitted.push(0) + buffer.skip(emitted.len() as int + 1)
    }
}

pub open spec fn sqlite3_snprintf(
    dst: nat, buffer: Bytes, n: i32, chunks: Seq<Chunk>, post: Bytes, result: nat,
) -> bool {
    sqlite3_vsnprintf(dst, buffer, n, chunks, post, result)
}

pub open spec fn sqlite3_vmprintf(h: Heap, formatted: Bytes, oom: bool, post: Heap, p: nat) -> bool {
    alloc(h, formatted.len() as int + 1, if oom { None } else { Some(formatted.push(0)) }, post, p)
}

pub open spec fn sqlite3_mprintf(h: Heap, formatted: Bytes, oom: bool, post: Heap, p: nat) -> bool {
    sqlite3_vmprintf(h, formatted, oom, post, p)
}

pub proof fn snprintf_termination_and_frame(
    dst: nat, b: Bytes, n: i32, chunks: Seq<Chunk>, post: Bytes, result: nat,
)
    requires sqlite3_snprintf(dst, b, n, chunks, post, result), 0 < n
    ensures
        result == dst, post.len() == b.len(),
        exists |i:int| 0 <= i < n && #[trigger] post[i] == 0,
        forall |i: int| n <= i < b.len() ==> #[trigger] post[i] == b[i],
{
    let text = fixed_emit(chunks, (n - 1) as nat, false);
    fixed_emit_fits(chunks, (n - 1) as nat, false);
    let k = text.len() as int;
    assert(text.push(0)[k] == 0);
    assert(post[k] == 0);
    assert forall |i: int| n <= i < b.len() implies #[trigger] post[i] == b[i] by {
        assert(b.skip(k + 1)[i - k - 1] == b[i]);
    }
}

pub proof fn example_short_suffix_after_skipped_chunks()
    ensures
        fixed_emit(seq![
            Chunk { bytes: seq![65u8, 65], indivisible: true },
            Chunk { bytes: seq![66u8, 67], indivisible: false },
            Chunk { bytes: seq![68u8], indivisible: false },
        ], 1, false) == seq![68u8],
{
    reveal_with_fuel(fixed_emit, 4);
    assert(seq![68u8] + Seq::<u8>::empty() =~= seq![68u8]);
}

pub proof fn formatted_result_is_owned(h: Heap, text: Bytes, post: Heap, p: nat)
    requires sqlite3_mprintf(h, text, false, post, p), text.len() < 0x7fff_feff
    ensures heap_ok(post), post.blocks.contains_key(p), post.blocks[p] == text.push(0),
        sqlite3_free(post, p, Heap { blocks: h.blocks, next: post.next })
{
    allocation_preserves_other_buffers(h, (text.len() + 1) as u64, Some(text.push(0)), post, p);
    assert(post.blocks.remove(p) =~= h.blocks);
}

// Dynamic strings own their storage. Epoch is scoped to this one builder.
// Each call advances it, even length/errcode, ending the previous borrow.
pub enum Status { Ok, NoMem, TooBig }

pub struct Builder {
    pub live: bool,
    pub epoch: nat,
    pub limit: nat,
    pub capacity: nat,
    pub text: Bytes,
    pub status: Status,
}

pub open spec fn builder_ok(s: Builder) -> bool {
    &&& s.live
    &&& if s.capacity == 0 {
        s.text.len() == 0
    } else {
        s.status == Status::Ok && s.text.len() < s.capacity && s.capacity <= s.limit + 7
    }
}

pub open spec fn sqlite3_str_new(limit: nat, oom: bool) -> Builder {
    Builder {
        live: true, epoch: 0, limit, capacity: 0, text: Seq::empty(),
        status: if oom { Status::NoMem } else { Status::Ok },
    }
}

pub open spec fn tick(s: Builder) -> Builder {
    Builder { epoch: s.epoch + 1, ..s }
}

pub open spec fn append_error(s: Builder, code: Status) -> Builder {
    Builder { status: code, text: Seq::empty(), capacity: 0, ..tick(s) }
}

// Allocation grows to include the terminator. Rounded capacity can
// accommodate a later append without another limit check.
pub open spec fn grow(s: Builder, required: nat) -> nat {
    let wanted = if required + s.text.len() <= s.limit { required + s.text.len() } else { required };
    ((wanted + 7) / 8) * 8
}

pub open spec fn append(s: Builder, data: Bytes, oom: bool) -> Builder {
    let required = s.text.len() + data.len() + 1;
    if s.status != Status::Ok {
        tick(s)
    } else if required <= s.capacity {
        Builder { text: s.text + data, ..tick(s) }
    } else if required > s.limit {
        append_error(s, Status::TooBig)
    } else if oom {
        append_error(s, Status::NoMem)
    } else {
        Builder { text: s.text + data, capacity: grow(s, required), ..tick(s) }
    }
}

pub open spec fn sqlite3_str_append(s: Builder, src: Bytes, n: i32, oom: bool, post: Builder) -> bool {
    &&& builder_ok(s)
    &&& 0 <= n <= src.len()
    &&& post == append(s, src.take(n as int), oom)
}

// src denotes the readable content before the first NUL.
pub open spec fn sqlite3_str_appendall(s: Builder, src: Bytes, oom: bool, post: Builder) -> bool {
    &&& builder_ok(s)
    &&& !src.contains(0)
    &&& post == append(s, src, oom)
}

pub open spec fn sqlite3_str_appendchar(s: Builder, n: i32, c: u8, oom: bool, post: Builder) -> bool {
    &&& builder_ok(s)
    &&& n >= 0
    &&& post == append(s, Seq::new(n as nat, |i:int| c), oom)
}

// Formats can issue multiple output requests. The chunks and failure
// signal describe the output of the conversion engine in call order.
pub open spec fn formatted_appends(s: Builder, chunks: Seq<Bytes>) -> Builder
    decreases chunks.len()
{
    if chunks.len() == 0 { s } else {
        formatted_appends(append(s, chunks[0], false), chunks.skip(1))
    }
}

pub open spec fn sqlite3_str_vappendf(
    s: Builder, chunks: Seq<Bytes>, conversion: Status, post: Builder,
) -> bool {
    let tmp = formatted_appends(s, chunks);
    &&& builder_ok(s)
    &&& post == (if tmp.status != Status::Ok || conversion == Status::Ok {
        Builder { epoch: s.epoch + 1, ..tmp }
    } else {
        append_error(s, conversion)
    })
}

pub open spec fn sqlite3_str_appendf(
    s: Builder, chunks: Seq<Bytes>, conversion: Status, post: Builder,
) -> bool {
    sqlite3_str_vappendf(s, chunks, conversion, post)
}

pub open spec fn sqlite3_str_reset(s: Builder, post: Builder) -> bool {
    builder_ok(s) && post == (Builder { capacity: 0, text: Seq::empty(), ..tick(s) })
}

pub open spec fn sqlite3_str_errcode(s: Builder, post: Builder, rc: Status) -> bool {
    builder_ok(s) && post == tick(s) && rc == s.status
}

pub open spec fn sqlite3_str_length(s: Builder, post: Builder, n: nat) -> bool {
    builder_ok(s) && post == tick(s) && n == s.text.len()
}

pub struct View {
    pub epoch: nat,
    pub data: Bytes,
}

pub open spec fn valid_view(s: Builder, v: View) -> bool {
    s.live && s.epoch == v.epoch && s.text.len() > 0 && v.data == s.text.push(0)
}

pub open spec fn sqlite3_str_value(s: Builder, post: Builder, result: Option<View>) -> bool {
    &&& builder_ok(s)
    &&& post == tick(s)
    &&& result == (if s.text.len() == 0 { None }
        else { Some(View { epoch: post.epoch, data: s.text.push(0) }) })
}

pub open spec fn edit_view(s: Builder, v: View, i: int, c: u8, post: Builder) -> bool {
    &&& valid_view(s, v)
    &&& 0 <= i < s.text.len()
    &&& post == (Builder { text: s.text.update(i, c), ..s })
}

pub open spec fn sqlite3_str_finish(
    s: Builder, h: Heap, oom: bool, post: Builder, after: Heap, p: nat,
) -> bool {
    &&& builder_ok(s)
    &&& post == (Builder { live: false, capacity: 0, text: Seq::empty(), ..tick(s) })
    &&& if s.capacity == 0 {
        heap_ok(h) && after == h && p == 0
    } else {
        sqlite3_mprintf(h, s.text, oom, after, p)
    }
}

pub proof fn append_preserves_builder(s: Builder, data: Bytes, oom: bool)
    requires builder_ok(s)
    ensures
        builder_ok(append(s, data, oom)),
        append(s, data, oom).status == Status::Ok ==> append(s, data, oom).text == s.text + data,
        s.status != Status::Ok ==> append(s, data, oom).status == s.status,
        append(s, data, oom).epoch > s.epoch,
{
    let need = s.text.len() + data.len() + 1;
    if need <= s.limit {
        assert(need <= grow(s, need) <= s.limit + 7);
    }
}

pub proof fn formatted_output_is_sticky(s: Builder, chunks: Seq<Bytes>)
    requires builder_ok(s)
    ensures
        builder_ok(formatted_appends(s, chunks)),
        s.status != Status::Ok ==> formatted_appends(s, chunks).status == s.status,
    decreases chunks.len()
{
    if chunks.len() > 0 {
        append_preserves_builder(s, chunks[0], false);
        formatted_output_is_sticky(append(s, chunks[0], false), chunks.skip(1));
    }
}

pub proof fn value_ends_on_observation(s: Builder, seen: Builder, v: View, post: Builder, n: nat)
    requires sqlite3_str_value(s, seen, Some(v)), sqlite3_str_length(seen, post, n)
    ensures valid_view(seen, v), !valid_view(post, v), n + 1 == v.data.len()
{}

pub proof fn finish_revokes_builder_and_transfers_bytes(
    s: Builder, h: Heap, oom: bool, post: Builder, after: Heap, p: nat,
)
    requires sqlite3_str_finish(s, h, oom, post, after, p)
    ensures
        !builder_ok(post),
        forall |v: View| !(#[trigger] valid_view(post, v)),
        p != 0 ==> after.blocks.contains_key(p) && after.blocks[p] == s.text.push(0)
            && !h.blocks.contains_key(p),
{
    if p != 0 {
        allocation_preserves_other_buffers(h, (s.text.len() + 1) as u64, Some(s.text.push(0)), after, p);
    }
}

pub proof fn example_str_oom_cannot_be_reset(limit: nat, src: Bytes, reset: Builder, out: Builder)
    requires sqlite3_str_reset(sqlite3_str_new(limit, true), reset),
        sqlite3_str_appendall(reset, src, false, out)
    ensures out.status == Status::NoMem, out.text.len() == 0
{}

pub proof fn reset_preserves_length_error(
    limit: nat, count: i32, c: u8, failed: Builder, reset: Builder, seen: Builder, rc: Status,
)
    requires
        count >= limit,
        sqlite3_str_appendchar(sqlite3_str_new(limit, false), count, c, false, failed),
        sqlite3_str_reset(failed, reset),
        sqlite3_str_errcode(reset, seen, rc),
    ensures
        rc == Status::TooBig, seen.text.len() == 0, seen.limit == limit,
{
    assert(Seq::<u8>::new(count as nat, |i:int| c).len() == count);
}

pub proof fn example_counted_append_preserves_nul()
    ensures
        sqlite3_str_append(sqlite3_str_new(8, false), seq![65u8, 0, 66, 67], 3, false, Builder {
            live: true, epoch: 1, limit: 8, capacity: 8, text: seq![65u8, 0, 66], status: Status::Ok,
        }),
{
    assert(Seq::empty() + seq![65u8, 0, 66, 67].take(3) =~= seq![65u8, 0, 66]);
}

// Keywords are indexed by the pinned parser's ordered byte table. The
// result of keyword_name is a borrowed counted slice with static lifetime.
// None denotes SQLITE_ERROR. Byte masking matches the generated SQLite
// keyword hash comparator, including its treatment of underscore.
pub open spec fn sqlite3_keyword_count(table: Seq<Bytes>) -> nat {
    table.len()
}

pub open spec fn sqlite3_keyword_name(table: Seq<Bytes>, i: i32) -> Option<Bytes> {
    if 0 <= i < table.len() { Some(table[i as int]) } else { None }
}

pub open spec fn sqlite3_keyword_check(table: Seq<Bytes>, counted: Bytes) -> bool {
    2 <= counted.len() <= 17 && exists |k:int| 0 <= k < table.len()
        && (#[trigger] table[k]).len() == counted.len()
        && (forall |j:int| 0 <= j < counted.len() ==>
            (#[trigger] counted[j] & 0xdfu8) == table[k][j])
}

pub proof fn keyword_round_trip(table: Seq<Bytes>, i: i32)
    requires
        0 <= i < sqlite3_keyword_count(table),
        2 <= table[i as int].len() <= 17,
        forall |j:int| 0 <= j < table[i as int].len() ==>
            (#[trigger] table[i as int][j] & 0xdfu8) == table[i as int][j],
    ensures
        sqlite3_keyword_name(table, i).is_some(),
        sqlite3_keyword_check(table, sqlite3_keyword_name(table, i).unwrap()),
{
    let word = sqlite3_keyword_name(table, i).unwrap();
    assert(table[i as int].len() == word.len());
    assert forall |j:int| 0 <= j < word.len() implies
        (#[trigger] word[j] & 0xdfu8) == table[i as int][j] by {}
}

// String comparison works on the readable bytes before NUL. The contract
// fixes the sign of the return. Inputs to strnicmp need only expose the
// prefix up to the bound when there is no earlier terminator.
pub open spec fn fold(c: int) -> int {
    if 65 <= c <= 90 { c + 32 } else { c }
}

pub open spec fn prefix(b: Bytes, n: int) -> Bytes {
    if n <= 0 { Seq::empty() } else if n < b.len() { b.take(n) } else { b }
}

pub open spec fn sqlite3_stricmp(x: Bytes, y: Bytes) -> int
    decreases x.len()
{
    if x.len() == 0 { if y.len() == 0 { 0 } else { -1 } }
    else if y.len() == 0 { 1 }
    else if fold(x[0] as int) < fold(y[0] as int) { -1 }
    else if fold(x[0] as int) > fold(y[0] as int) { 1 }
    else { sqlite3_stricmp(x.skip(1), y.skip(1)) }
}

pub open spec fn sqlite3_strnicmp(x: Bytes, y: Bytes, n: i32) -> int {
    sqlite3_stricmp(prefix(x, n as int), prefix(y, n as int))
}

pub proof fn comparison_antisymmetric(x: Bytes, y: Bytes)
    ensures sqlite3_stricmp(x, y) == -sqlite3_stricmp(y, x)
    decreases x.len()
{
    if x.len() > 0 && y.len() > 0 {
        comparison_antisymmetric(x.skip(1), y.skip(1));
    }
}

pub proof fn equal_prefix_ignores_tail(x: Bytes, y: Bytes, n: i32)
    requires prefix(x, n as int) == prefix(y, n as int)
    ensures sqlite3_strnicmp(x, y, n) == 0
{
    comparison_antisymmetric(prefix(x, n as int), prefix(y, n as int));
}

// Inputs here are decoded Unicode scalar sequences. GLOB bracket ranges
// and exclusions become a set of accepted characters at the lexer boundary.
// Invalid tokens never match. Star represents any-length wildcard.
pub enum Token {
    Star,
    Any,
    Literal(u32),
    Class(Set<u32>),
    Invalid,
}

pub open spec fn accepts(t: Token, c: u32, like: bool) -> bool {
    match t {
        Token::Any => true,
        Token::Literal(x) => if like { fold(x as int) == fold(c as int) } else { x == c },
        Token::Class(chars) => !like && chars.contains(c),
        _ => false,
    }
}

pub open spec fn matches_tokens(pattern: Seq<Token>, text: Seq<u32>, like: bool) -> bool
    decreases pattern.len()
{
    if pattern.len() == 0 { text.len() == 0 }
    else if pattern[0] == Token::Star {
        exists |i:int| 0 <= i <= text.len() &&
            matches_tokens(pattern.skip(1), #[trigger] text.skip(i), like)
    } else {
        text.len() != 0 && accepts(pattern[0], text[0], like)
            && matches_tokens(pattern.skip(1), text.skip(1), like)
    }
}

pub open spec fn like_tokens(p: Seq<u32>, escape: u32, after_star: bool) -> Seq<Token>
    decreases p.len()
{
    if p.len() == 0 { Seq::empty() }
    // The standalone matcher takes '%' and following wildcard runs
    // before checking the escape argument, even if it equals '%' or '_'.
    else if p[0] == 37 {
        seq![Token::Star] + like_tokens(p.skip(1), escape, true)
    } else if after_star && p[0] == 95 {
        seq![Token::Any] + like_tokens(p.skip(1), escape, true)
    } else if escape != 0 && p[0] == escape {
        if p.len() == 1 { seq![Token::Invalid] }
        else { seq![Token::Literal(p[1])] + like_tokens(p.skip(2), escape, false) }
    } else {
        let t = if p[0] == 95 { Token::Any } else { Token::Literal(p[0]) };
        seq![t] + like_tokens(p.skip(1), escape, false)
    }
}

pub open spec fn sqlite3_strglob(pattern: Seq<Token>, text: Seq<u32>, rc: i32) -> bool {
    (rc == 0) == matches_tokens(pattern, text, false)
}

pub open spec fn sqlite3_strlike(pattern: Seq<u32>, text: Seq<u32>, escape: u32, rc: i32) -> bool {
    (rc == 0) == matches_tokens(like_tokens(pattern, escape, false), text, true)
}

pub proof fn star_matches_any_text(text: Seq<u32>)
    ensures sqlite3_strglob(seq![Token::Star], text, 0)
{
    reveal_with_fuel(matches_tokens, 2);
    assert(text.skip(text.len() as int).len() == 0);
    assert(matches_tokens(seq![Token::Star].skip(1), text.skip(text.len() as int), false));
}

pub proof fn example_case_and_escape()
    ensures
        sqlite3_strlike(seq![65u32], seq![97u32], 0, 0),
        sqlite3_strglob(seq![Token::Literal(65)], seq![97u32], 1),
        sqlite3_strlike(seq![92u32, 37u32], seq![65u32], 92, 1),
        sqlite3_strlike(seq![92u32, 37u32], seq![37u32], 92, 0),
{
    reveal_with_fuel(like_tokens, 2);
    reveal_with_fuel(matches_tokens, 2);
}

} // verus!
