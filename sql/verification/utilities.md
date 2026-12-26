# Application utility contracts

[utilities.rs](utilities.rs) specifies the 28 supported application utilities
in the [audience inventory](../../docs/testing/turso-sql/c-api-audience.tsv).
Each named function either maps its abstract inputs to an observation or
relates legal arguments, output and post-state. A false relation excludes a
trace. For example, a double free has no allowed output. Models use the
SQLite 3.50.4 API and the Mako build's allocation and length limits.

## Memory and time

Allocation identifiers represent unique generations. Zero denotes NULL.
Each live block has the requested number of usable bytes. The allocator
chooses the initial contents and any suffix exposed by growth. Allocation
failure supplies no bytes. Lengths above `0x7fff_feff` fail before allocation.
Successful positive realloc preserves the overlapping prefix and invalidates
the old identifier even if the machine address stays the same. The caller
retains the old identifier on positive-size failure. A nonpositive request
frees it. Verus proves these properties and the frame around other blocks.

The sleep relation uses elapsed monotone milliseconds and permits scheduling
delays. The return value reports the requested delay clamped at zero.

## Formatting and dynamic strings

The conversion engine supplies emitted bytes for heap output and a sequence
of writes for fixed buffers and builders. A failed scratch conversion ends
the sequence. A fixed buffer keeps space for a terminator and can accept a
short suffix after an indivisible doubling chunk overflows. The example
with one byte free skips two oversize chunks and emits D. Verus proves the
output bound, termination byte, untouched suffix and destination identity.

Apply `consume_z` to each owned argument consumed by a C %z conversion,
and `count_n` at each %n write to a valid integer pointer. The latter
counts bytes already present plus bytes emitted so far. The heap passed to
the output placement relation is the heap after these conversions. Ordering
and extraction of these events, C argument promotion, va_list traversal,
numeric and quoting conversions, and raw pointer validity remain adapter
obligations. No ABI or formatter implementation equivalence follows from
the placement proof.

Each builder captures its length limit. Counted appends permit zeros.
The source is a snapshot, including when it aliases the builder. Allocation
includes a terminator and rounds capacity to eight bytes. Reset preserves
errors. An empty allocated string and an untouched builder both have zero
length, but only the former can finish with an owned empty result. Every
builder operation ends the previous borrow. An in-place edit may change a
payload byte within that borrow. Finish permanently revokes the builder.
The [builder fixtures](../../docs/testing/turso-sql/string-builder.md)
exercise these conversion and lifetime boundaries.

## Keywords, comparison and patterns

Supply the pinned, ordered, 147-entry uppercase keyword table. A name is a
static counted slice with no required terminator. Invalid indices give
SQLITE_ERROR. The comparison masks bit 5, including in underscore positions.
An out-of-range name length never matches. The keyword proof works for any
such table. Table identity is checked separately by the
[pattern and keyword fixtures](../../docs/testing/turso-sql/string-utilities.md).

The comparison functions return a normalized sign on byte strings before
the first NUL. The bounded form reads at most its bound. LIKE takes decoded
SQLite character units. GLOB uses tokens with bracket classes and exclusions
already resolved. The specification fixes zero versus nonzero, leaving the
two nonzero mismatch codes, malformed UTF-8 decoding, and bracket lexing to
the adapter. Case folding covers ASCII only. In the C LIKE function a
percent sign starts a wildcard run even if selected as the escape character.
The proof examples distinguish case-sensitive GLOB, case-insensitive LIKE
and an escaped literal percent sign.
