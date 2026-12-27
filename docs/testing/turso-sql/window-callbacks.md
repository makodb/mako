# Application window callbacks

Patch 0074 implements `sqlite3_create_window_function` over Turso's native
aggregate interface. The qualified frontend tree is
`8ed1d505880df60aab80229667f3494f227862bc` (candidate14).
Turso plans and executes SQL; persistent tables and indexes use Mako's
transaction interface.

Registration shares ordinary aggregate ownership, arity, replacement, access
flags and metadata. A window-capable aggregate supplies non-destructive value
and inverse operations. Existing native aggregates remain ordinary aggregates,
and the dynamic extension ABI is unchanged. Registration validates step/final
and value/inverse pairs separately. Duplicate application window expressions
keep separate accumulators, including deterministic functions.

Finalizers run before commit. Cleanup finalizes contexts that made a positive
`sqlite3_aggregate_context` request and visits all remaining accumulators even
after an error. An allocation failure during a partition aborts the statement;
a final cleanup allocation error is reported after normal completion without
undoing completed writes. EXCLUDE frames check callback interruption after
their finalizers and before returning a result.

Synchronous callback writes receive separate statement journals. Full rollback
faults persistent write cursors while local window and RETURNING buffers can
finish. The C binding retains the rollback subtype and the selected result-code
mask. Logical statement marks have owners: successful release waits for younger
statements, and ancestor rollback invalidates younger marks. Finishing a parent
therefore cannot remove a mark still needed by a retained child statement.

## Qualification

Both RocksDB and Masstree pass all 63 fresh-process C API cases and 4,309 exact
SQLite observations. These comprise 3,316 retained scalar/lifecycle/access/
projection observations, 157 ordinary aggregate observations and 836 window
observations. Four ownership unit tests, strict Clippy, C/C++ header checks and
the production dependency audit also pass on each engine. The standalone C
application links the production shared library.

The 24 window groups cover frames, FILTER, partitions, registration pairs,
allocation during step/value, typed values, access flags, ownership, write
completion, finalizer visibility, nested writes and constraints, retained child
writers and primary/extended errors. The same fixtures execute through pinned
SQLite, the standalone frontend and both Mako engines.

Because this patch changes transaction ownership, both engines also repeat all
305 native SQL cases, eight replication histories, eight distributed histories
and 36 SQLite differential cases, plus strict SQL Clippy. These are fresh
process runs. They do not resolve the earlier distributed participant timeout
or replace the remaining recovery campaigns.

The exact frontend passes 24,162 SQL cases with 873 existing skips, 1,874 core
tests with nine existing ignores, 48 native-extension tests, 49 lifecycle tests,
179 logical-storage tests, 11 binding tests and one provider test. The new
retained-writer model covers 24 combinations of transaction mode, parent error,
RETURNING, child reset and child completion, followed by new transactions.
The binding passes strict Clippy with and without external storage.

## Failures retained during development

Candidate07 passed the earlier 53-case native gate but finalized writes after
commit and rejected nested callback writes. Visibility and nested-write probes
exposed those gaps. Revisions added synchronous reentry, shared subjournal use,
rollback invalidation and extended result codes.

Candidate12 matched the new C comparisons but failed four MVCC regressions:
a wrapper hid the concrete cursor type used for row-ID allocation. Candidate13
preserved that type. A new logical model then crashed when a parent released a
backend mark still owned by a child RETURNING statement. Candidate14 fixes that
ownership and passes the expanded model and complete frontend gate. Earlier
passes are not used to qualify changed transaction code.

## Open compatibility work

Independent overlapping writers still return BUSY, including after an earlier
write has produced RETURNING rows. The 64-case comparison records that gap.
An additional 96-case probe finishes the older statement from a later callback.
Pinned SQLite's debug build asserts on 48 of those cases and two ordinary
out-of-order completion cases. Release-build results are retained too; these
reference discrepancies were retained for contract review. No assertion failure
is treated as a passing comparison.

An isolated reference now checks the exact upstream SQLite correction
[`793922f2568b80cc`](https://sqlite.org/src/info/793922f2568b80cc), identified by
the [SQLite bug report](https://sqlite.org/bugs/forumpost/64c52890a4). The official
source archive, Fossil manifest, generated amalgamation and both shared libraries
are captured and hashed. The maintained 3.50.4 oracle is unchanged.

The isolated release and debug builds each pass 184 cases and 304 observations:
the existing 64 independent-writer and 96 older-callback cases, plus 24 new
file-backed cases. Both builds agree. The new fixture checks explicit and
autocommit transactions, ordinary and RETURNING successor writes, both cleanup
orders, drain/reset/finalize, another connection's visibility, index reads and
complete reopen. Pinned SQLite release agrees on those 144 observations; its
debug build asserts in three older-first cleanup modes. Those failures remain
preserved, including the first run that stopped at its first assertion.

Both the captured integrated frontend and the current rollback candidate still
return BUSY for the second live writer in all 24 file-backed cases. All processes
exit normally, with 144 observations per candidate and no matching cases. The
terminal audit verifies the reference, fixtures, binaries and output identities;
it explicitly records compatibility failure. Evidence is in
`sql-live-writer-upstream-01.json` and `sql-live-writer-upstream-audit-01.json`,
listed in the [rollback log manifest](writer-rollback-logs.sha256).

The independent `/build/turso-live-writer-draft` now implements a prototype of
that admission change. The compiler marks buffered RETURNING output explicitly.
The interpreter stages derived view/index work and releases the statement journal
before returning the first row. A separate count admits another writer while
keeping every open writer in the COMMIT guard. BLOB and optional MVCC paths
retain their existing rules. This source has not been compiled or qualified.

The draft maintains the three C fixtures. The two legacy fixtures retain their
original bodies with an adapter for the native runner's mode argument. Both
isolated upstream SQLite builds pass all 160 adapted cases, 320 executions in
total. The 24-case file-backed fixture is byte-identical to its qualified
reference. `sql-live-writer-fixtures-01.json` records those checks.

Validation is serialized after the rollback/BLOB campaign and its newly exposed
retained-reader correction. It will first apply that correction to the prototype,
then compare the 184 new cases and 335 existing writer/BLOB/trace controls.
Cleanup from a later callback, errors after the first returned row, Rust model
coverage, derived storage changes and both Mako engines remain required before
integration.

A synchronous callback write also refuses entry while its parent has unconsumed
materialized-view changes. Pending I/O and concurrent statement ownership need
further qualification.

One recursive registration scenario differs: if an old registration destructor
installs a third owner, SQLite overwrites that intermediate registration without
destroying it, even at close. This binding destroys it once. The original
expectation remains runnable as `window-ownership-recursive` in the C driver,
outside the passing fixture set. The discrepancy remains open.

The separate `window-ownership-unsupported` callback-close stress probe is also
excluded. SQLite's [application function contract](https://www.sqlite.org/c3ref/create_function.html)
prohibits closing the connection from a function callback. The older-statement
cleanup probe targets a different statement and is not classified as that
contract violation.

The full Mako SQL corpus, remaining recovery histories, broader application
API and extension behavior, and sanitizer/delivery work remain required.
Full SQLite compatibility is incomplete.

## Evidence

Records under `/build/logs` retain source identities, exact executables, outputs
and histories:

- `sql-capi-window-candidate-recorded-14.json`
- `sql-capi-window-components-04.json` and `sql-capi-window-corpus-03.json`
- `sql-capi-window-fixture-qualified-06.json`
- `sql-window-regression-c-qualified-04.json` and `sql-capi-window-aggregate-c-04.json`
- `sql-window-clippy-01.json` and `sql-capi-window-patch-02.json`
- `sql-window-package-inputs-03.json` and `sql-window-package-qualified-03.json`
- `sql-window-native-qualified-02.json` and both engine records
- `sql-window-transactions-qualified-02.json` and both engine records
- `sql-window-native-pipeline-result-03.json`

Earlier failures remain in the commit-visibility and nested-write/error records,
`sql-capi-window-components-02.json` and
`sql-logical-callback-retained-writer-01.json`. Focused corrected model runs are
`sql-logical-callback-retained-writer-02.json` and `-03.json`.
Independent-writer investigations are `sql-capi-independent-writers-01.json`,
`sql-capi-older-writer-cleanup-01.json` and
`sql-capi-writer-debug-discovery-01.json`.
