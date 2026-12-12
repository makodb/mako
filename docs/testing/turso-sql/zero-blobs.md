# Zero-BLOB parameter bindings

The integrated C API still lacks `sqlite3_bind_zeroblob` and
`sqlite3_bind_zeroblob64`. The implementation below is isolated and must not be
integrated in its current state. It exposes a memory failure that the bounded
compatibility tests do not cover.

## Binding behavior

SQLite release and debug libraries agree on 961 observations covering both APIs,
negative 32-bit lengths, extreme lengths, parameter range, statement state,
destructor lifetime, length limits and later limit increases. The 32-bit API
can bind a value larger than the current limit and defer rejection until the
VM reads it. The 64-bit API checks the limit before statement state, parameter
range or replacing an old binding. Its size rejection returns `SQLITE_TOOBIG`
without replacing the connection's saved error.

The first prototype differs on 228 saved-error observations. The correction
matches all 961 observations. Fourteen additional observations cover compact
expanded SQL, unused parameters and schema recompilation. Sixteen more cover
table writes, incremental BLOB edits, rollback, destructor reentry and clearing
bindings from a scalar callback. All 991 observations match both SQLite
references. Three groups preserve the storage fixture's complete observation
set for later native execution.

The corrected eager prototype passes 1,884 core tests with nine existing
ignores, 18 binding tests, all 733 selected integration cases including 226
logical models, and 24,489 SQL cases with 873 existing skips. Checkpoint and
statement-frame allocation tests and PostgreSQL compilation pass. Strict binding
lint passes; core lint retains its 104 baseline findings. Four typed C/C++ header
consumers and six ASan/UBSan/leak-enabled C fixture runs pass. The database
libraries in those sanitizer runs are uninstrumented. These are standalone
results, not native Mako qualification or complete SQLite compatibility.

## Memory failure and required correction

Under a 384 MiB address-space limit, both SQLite references pass seven
observations that bind one billion zero bytes and inspect the value's length,
type or result byte count without requesting its contents. The prototype aborts
on a one-billion-byte allocation before its first query observation. Its
original binary, source hashes, stderr and signal status are preserved in
`sql-bind-zeroblob-memory-before-01.json`.

Deferring allocation until the VM reads a parameter is insufficient. The stable
implementation of Turso's `try_vec` helper also wraps an infallible allocation.
Returning an early memory error or raising the test limit would not reproduce
SQLite's successful constant-space reads.

A separate draft now adds `Value::ZeroBlob` and `ValueRef::ZeroBlob`, constant-space
cloning, comparison and formatting, and an explicit fallible materialization
helper. Bindings can use the original shared value container, so the draft
restores the original `ProgramState::get_parameter` signature. Expanded SQL
renders `zeroblob(n)` without allocating the payload, and execution-time length
checks include the new representation.

This foundation is incomplete. Its first compiler inventory identifies 35
exhaustive matches requiring implementation, and its byte-access inventory
contains 583 sites, including tests. Wildcard matches also require review.
Evaluation, serialization, C result/value access, extension boundaries and the
remaining storage paths must preserve BLOB semantics and avoid premature
materialization. Serialization must retain existing formats. The seven memory
observations and all preceding compatibility observations remain required,
followed by broader regression and native qualification on both engines.

The [evidence manifest](zero-blobs-logs.sha256) records terminal probe, edit and
qualification records. Paths are relative to
`/var/tmp/mako-turso-sql-build`. The eager draft is
`/build/turso-bind-zeroblob-draft`; the unfinished lazy-value draft is
`/build/turso-zero-blob-values-draft`. The integrated frontend remains the
120-patch tree `e9b8d1b8a41b4451881cadfd2fe11db759669205`.
