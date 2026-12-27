# Turso sessions and Mako outcomes

The logical [session](../mako-sql/src/session.rs), [catalog upgrade](../mako-sql/src/catalogs.rs)
and [KV adapter](../mako-sql/src/kv.rs) call the same
[Rust algorithms](../mako-sql/src/verified.rs) verified by Verus.
[Session proofs](session_bridge.rs) compose their postconditions with the SQL
transaction model. The [executable tests](../mako-sql/tests/support/verified_adapter.rs)
exercise Cargo's instantiations.

## Range isolation

For a byte prefix `p`, `upper_bound` removes trailing 255 bytes and increments
the rightmost smaller byte. It returns an unbounded end if no such byte exists.
For every key `k` the proof establishes both implications between starting with
`p` and membership in the half-open byte interval. The lower bound is the
inclusive prefix. During pagination the caller substitutes the exclusive
previous key. This relies on the earlier page using that prefix and transaction.
The concrete test independently compares Rust slice ordering and `starts_with`
for all 7,225 pairs formed from zero to three bytes over 0, 1, 254 and 255.

## Identity and rollback

The checked increment runs for SQL marks, write generations and object
allocation. At maximum it leaves the counter unchanged and the caller reports
an error. SQL marks may precede first access or survive while only a reader
exists. The session obtains a fresh token for each SQL mark before installing
a successor writer. `bind_marks` preserves the SQL IDs in order and leaves
the entire stack untouched on length mismatch. Both admission paths cancel
the candidate on mismatch.

`select_mark` returns the provider token and length to keep. The caller
truncates only after successful provider cleanup. The bridge ties matching
SQL and provider stacks to the same attempt. ROLLBACK TO retains the target
and restores its image. RELEASE drops the target while keeping subsequent
effects. The [journal proof](journal_bridge.md) handles restoration in the
staged map. The real-adapter test `nested_marks_before_first_write_rebind_both_catalogs`
checks main and attached writes, a failed unique insertion, both rollbacks
and reopening both catalogs.

## Transaction completion

`finish_plan` uses the commit request, retained-reader flag, requested reader
exclusion and presence of catalog writes. When a pending reader still needs
a private candidate, the caller releases its oldest provider mark and defers
completion. The last reader discards that candidate. A writer with actual
changes follows the requested operation.

`finish_source` consumes an active writer and selects exactly one of four
provider methods. An existing retained reader survives only when requested.
A completed source cannot remain an active writer. `effects` admits a local
cache publication only on successful publication. A read transaction may
outlive the write while its retained reader is live. The four methods have
explicit provider contracts. The [ordinary completion proof](journal_bridge.md#ordinary-commit-and-rollback)
also checks validation, flush and terminal call order.

The [KV classification](../../crates/mako-kv/src/error_kind.rs),
connection diagnostic and [C adapter](../mako-sql-capi/src/verified.rs)
use one Rust error type. The classification harness invokes all three.
An uncertain reply blocks reuse and permits resolution of the original ID.
A committed failure also blocks reuse, records a known commit and refuses
resolution. Later cleanup cannot overwrite the first blocked diagnostic.

## Boundary

The session mutex, accurate catalog flags, stable ordering of SQL mark IDs,
successful allocation, mapping between a Rust savepoint and its attempt, and
the provider's truthful response remain premises. The adapter must call the
checked operations in the right order. Tests cover the real registration,
Turso dispatch and retaining callbacks. The proof does not verify all of the
surrounding executor, retention I/O, native lock implementations or ABI.
