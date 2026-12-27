# Mako SQLite C binding

This experimental package exports Turso's `sqlite3_*` entry points with Mako
catalog opens. Register an initialized `mako_sql::Database` from Rust, or use the
runtime and catalog functions in `include/mako_sql.h` from C. Each SQL handle
retains its Mako connection and backend; prepared statements retain that owner
through `sqlite3_close_v2`.

All 14 functions in `mako_sql.h` have [Mako API contracts](../verification/mako.md).
The [verification record](../../docs/testing/turso-sql/formal.md) covers the
production registry, ownership and recovery decisions and the remaining
C boundary assumptions.

Mako SQL excludes [nine SQLite application functions](../../docs/testing/turso-sql/c-api-symbols.md#unsupported-application-functions)
that Turso's C binding does not implement. Both storage engines omit these
symbols. Check the list before linking a client that uses SQLite callbacks,
UTF-16 database opening or other optional interfaces.

Persistent SQL uses `mako-sql` and the shared transactional KV interface. The
binding opens no local SQLite database or WAL and creates no runtime during
`sqlite3_open`. The native C runtime constructor starts one explicitly configured
Mako runtime. Call `mako_sql_runtime_wait_ready` after its peers have started.
Catalog registration performs no storage I/O. Call `mako_sql_catalog_initialize`
explicitly when metadata creation is intended.

A registration binds one exact, case-sensitive name to an SQL-owned physical
table and namespace. Unregistering prevents future opens; existing SQL handles
retain the binding. Closing the caller's runtime handle releases only that
reference. SQL connections and owned error records can keep the runtime alive.

The 120-patch frontend includes runtime limit checks, callback error/result
ownership, 64-bit BLOB binding/results and `sqlite3_bind_value`. Value binding
copies its source; the source statement or protected duplicate can be released
after the call. Callback-driven rollback preserves other readers' retained
views. Both storage engines pass the selected runtime and binding checks,
including persistent table writes and reads after source-value cleanup.
See the [runtime qualification](../../docs/testing/turso-sql/runtime-limits.md)
for exact selections and source identities.
Patches 0116 through 0118 add schema-helper tracing, failed-DDL cache lifetimes
and SQLite synchronous controls. Both engines pass the corrected native
selections. See the [synchronous evidence](../../docs/testing/turso-sql/synchronous.md)
and [current symbol inventory](../../docs/testing/turso-sql/c-api-symbols.md).
Patch 0119 routes checkpoint calls to Mako recovery maintenance. Its five C
modes and native ownership/restart checks pass on both engines. Logical catalogs
have no SQLite WAL frame counts; the output counters remain -1. Full backend
recovery qualification remains open. See the
[checkpoint evidence](../../docs/testing/turso-sql/recovery-checkpoints.md).

The five `sqlite3_backup_*` functions support logical catalogs and TEMP databases
as sources and destinations. The core API also accepts native file/memory pagers;
public C API opens still require registered Mako names.
Incremental steps retain a destination writer reservation and publish
only on completion. Cancellation restores the previous destination, and unknown
commit outcomes remain fenced. The
[backup checkpoint](../../docs/testing/turso-sql/catalog-transfer.md#incremental-logical-backup-checkpoint)
records the tests and limits. Certified commits through the source connection
refresh copied records and preserve progress. External writes still restart.
Source WAL rollback and transaction-start savepoint rewind restart copying at
the next step. Source restarts retain the destination writer reservation.
Inherited source views preserve progress through certified successors. Native
destinations rebuild their page layout, so physical free-page accounting can
differ from the source. Native MVCC, bounded record I/O, failure qualification
and deserialization still need work.

The C API remains incomplete. The symbol inventory records its audit revision;
selected native passes do not imply that `ci/sql.sh capi` is fully passing.

Build inside the Mako container after `scripts/sql/prepare_turso.py` has prepared
the pinned frontend. Use the normal native storage link environment:

```sh
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql-capi --features native
cargo test --locked --manifest-path sql/Cargo.toml -p mako-sql-capi --lib
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql-capi \
  --features test-hooks --all-targets --no-deps -- -D warnings
```

The package builds shared and static C libraries, plus its Rust library. Include
`mako_sql.h` with the official SQLite header for the pinned version in
`dependencies/sqlite-oracle/pin.toml`. The oracle build extracts that header;
Turso's bundled header now declares all 126 exported functions, including
`sqlite3_busy_handler`; broader API and declaration compatibility remain open.
`tests/c_smoke.c` is a standalone C consumer. Its shared C checks cover signed
integer and allocation widths, statement error retention, unread callbacks,
RETURNING completion, cleanup after a busy writer releases its lock, failed-open
diagnostics and scalar callback ownership. All 178 observations match pinned
SQLite through the production Mako shared library on both engines. The consumer
requires a running
configured peer and a node configuration file for its embedded runtime. Native Rust cases
also require fresh processes and exclusive listener ranges. Use
`masstree-engine` for the alternate storage engine.

A failed `mako_sql_catalog_initialize` call returns an owned Mako diagnostic
containing both the SQLite description and its underlying storage cause, when
available. `SQLITE_BUSY` can represent a confirmed abort after a transport
failure as well as contention. Inspect the diagnostic and original transaction
identity before deciding what to do next. Reporting the error does not retry
initialization or resolve the transaction.

Read the ordinary SQLite error first. `mako_sql_storage_error` copies any Mako
storage diagnostic. A failed catalog open returns a closable SQLite handle
with its opening error and any original Mako outcome authority. It has no SQL
engine connection. Preparing or executing SQL returns SQLITE_MISUSE and preserves
the opening diagnostic. Close every returned handle, including failed opens.
`mako_sql_last_open_error` also transfers the calling thread's diagnostic slot to
an owned error. Retrieve that slot before the thread's next open; the failed
handle retains its own diagnostic independently. Free each returned error with
`mako_sql_error_free`, including errors returned while resolving.

`MAKO_SQL_UNKNOWN_COMMIT` retains the original transaction identity and backend.
Resolve that owned error with `mako_sql_error_resolve`; never repeat its SQL.
Resolution does not reactivate the failed SQL connection. A
`MAKO_SQL_COMMITTED_FAILURE` already confirms Commit and must not be replayed or
resolved as uncertainty. Closing SQL handles does not invalidate a copied error's
authority. The Rust API offers the same storage diagnostics and resolution.

Three shared failed-open C scenarios match pinned SQLite, including both close
functions and diagnostic retention after attempted execution. Default C unit
tests, the provider test, four Mako ownership tests and strict Clippy pass.
These checks also pass on both native Mako engines. See the
[failed-open evidence](../../docs/testing/turso-sql/c-api-failed-open.md).

Scalar callbacks have per-registration owners. Registering the same name on
another connection preserves the first callback. Replacement and removal are
refused while a statement is active. Replacement and removal release the old
C user data immediately, even when an idle prepared program retains its context.
An executing callback retains its data until it returns. Twenty-five shared C
observations cover these lifetimes and registration beyond 32 functions. They
and the preceding 50 C observations match pinned SQLite. See the
[callback evidence](../../docs/testing/turso-sql/c-api-function-ownership.md).
Thirty-three further observations cover idle replacement, reentrant refusal and
explicit step after `SQLITE_DONE`, bringing the shared consumer to 108. See the
[replacement evidence](../../docs/testing/turso-sql/c-api-function-replacement.md).
Registrations now retain separate owners for each argument count. Exact counts
precede variadic callbacks, and a removed exact count blocks that fallback.
Forty-six further observations cover overloads, targeted removal and adding a
new argument count during active execution. The shared consumer now has 154
observations. See the
[overload evidence](../../docs/testing/turso-sql/c-api-function-overloads.md).
An explicit step now restarts terminal errors as well as completed statements,
while a running busy statement retains its position. Cleanup still does not
retry SQL. Twenty-four further observations cover restart, short-query
interruption and busy-write controls, bringing the shared consumer to 178. See
the [step-error evidence](../../docs/testing/turso-sql/c-api-step-errors.md).
All 178 observations pass on both native Mako engines. Text-encoding
preferences, function flags and aggregate/window callbacks were incomplete at that checkpoint.

Private memory and temporary connections resolve persistent `ATTACH` names
against the live registry, including names registered after open. Use the
exact UTF-8 name. The first resolved catalog selects the Mako backend for
the lifetime of the connection. Other attachments must share that backend.
A removed name cannot be looked up again until registered. Already attached
databases and outstanding statements retain their original handles.
Unknown persistent names cannot create a local file.

With `SQLITE_OPEN_URI`, `ATTACH 'file:orders?mode=ro' AS history` looks up
`orders` and restricts writes to that attachment. The original open flags set
the access limit for attachments. A read-only open restricts every persistent
catalog. Opening `file:orders?mode=ro` with read-write flags restricts main
alone. `sqlite3_db_filename` reports the decoded catalog name for an attachment
and an empty name for private storage. URI `mode=memory` selects private
storage. Sharing a named memory attachment across connections is still open.

Connections opened directly on a registered Mako catalog continue to use
the attachment names configured for that registration. Private connections
do not inherit those names from a catalog they attach. See the
[C API inventory](../../docs/testing/turso-sql/c-api-symbols.md) for remaining
compatibility work.
The six native process cases, strict Clippy, production dependency checks and
C/C++ header checks pass on both engines. Packaging and the wider SQL/application
compatibility gates remain open. The repository's SQL plan retains the full target.

The latest checkpoint adds builtin override and argument-count compatibility,
including LIKE/GLOB callbacks and aggregate classification. Its 342 new shared
checks bring the consumer to 520 observations. Patch 0068 separately repairs
custom-dialect schema renames and CDC COMMIT lifecycle regressions. The first
native run exposed a missing function-precedence delegate in Mako's SQLite
dialect wrapper. With that delegate in place, all 520 observations and the six
fresh-process cases pass on both engines. Five native CDC commit/error histories
and strict SQL Clippy also pass on both engines. See the
[function-resolution evidence](../../docs/testing/turso-sql/c-api-function-resolution.md).

Patch 0070 adds deterministic callback flags and schema-cache validation. The
five additional C modes cover constant evaluation, generated columns and indexes,
schema reopen, cached registration changes, failed-load repair and foreign DDL
lookup. All 936 shared observations and 11 fresh-process cases pass on both
native engines, with four ownership tests, strict Clippy, C/C++ headers and the
production dependency audit. The full standalone Turso corpus passes 24,150
cases with 873 existing skips. DIRECTONLY, INNOCUOUS, trusted_schema, encoding
preferences and aggregate/window callbacks still required implementation then; the
wider Mako SQL and application compatibility gates remain open.


Patch 0071 implements DIRECTONLY, INNOCUOUS and trusted_schema with
checks at schema load and expression use. Its fourteen native C test groups retain 1,770
observations for persistent/TEMP origins, cached-schema access and cold-schema
repair, generated-column indexes, replacement defaults and foreign-key defaults.
All 1,770 observations pass on pinned SQLite and the standalone frontend.
The full and split C selections preserve every reference observation. Native
Mako qualification passes on both engines after partitioning an earlier large
process test that timed out. Each engine passes 25 process cases and 2,706 C
observations with the same per-case deadline. Full compatibility is incomplete.

Patch 0072 is qualified on both storage engines. Its projection fixture adds
610 exact SQLite observations across six process cases for unused results,
CTE consumers, ordering and callback errors. Each engine passes all 31
fresh-process C cases and 3,316 observations, plus ownership and component
checks. The broader discovery comparisons retain 22 count-only differences
outside that fixture. Full SQLite compatibility remains incomplete.

Patch 0169 exposes `sqlite3_set_last_insert_rowid`, `sqlite3_stmt_isexplain`
and `sqlite3_wal_autocheckpoint`. The [connection control checks](../../docs/testing/turso-sql/connection-controls.md)
use the shared KV model and both native providers. Automatic checkpoint
thresholds apply to SQLite WAL frames. Mako owns its durable commit log.

Patch 0162 adds `sqlite3_txn_state` for individual catalogs and the whole
connection. The [transaction state checks](../../docs/testing/turso-sql/catalog-transaction-state.md)
cover deferred and reserved transactions, savepoints and retained readers.

Patch 0161 adds `sqlite3_db_name`. The [database name checks](../../docs/testing/turso-sql/database-names.md)
compare schema names with `PRAGMA database_list` before and after detach.

Patch 0160 adds `sqlite3_value_encoding` and `sqlite3_value_numeric_type`.
The [value property checks](../../docs/testing/turso-sql/value-properties.md)
cover numeric affinity and byte lengths after text and BLOB conversions.

Patch 0159 adds UTF-16 result accessors for columns and protected values.
Read `sqlite3_column_text16` with `sqlite3_column_bytes16` or a
`sqlite3_value_text16*` result with `sqlite3_value_bytes16`. The count excludes
the terminator. Requesting a different representation can invalidate an
earlier pointer. See the [UTF-16 value checks](../../docs/testing/turso-sql/wide-values.md).

Patch 0158 exposes result column names, declared types, and source database,
table and column names in UTF-8 and native UTF-16. Copy metadata strings
needed after automatic reprepare or finalization. See the
[column metadata tests](../../docs/testing/turso-sql/column-metadata.md).

Patch 0157 adds `sqlite3_complete16` and `sqlite3_is_interrupted`.
An idle interrupt is observable until a new prepare or execution starts
with no active statements. See the [statement state tests](../../docs/testing/turso-sql/statement-state.md).

Patch 0156 adds `sqlite3_create_function` and `sqlite3_create_function16`.
The latter reads a NUL-terminated UTF-16 function name. Both accept scalar
or aggregate callbacks and leave application data ownership with the caller.
Use `sqlite3_create_function_v2` for a destructor. The UTF-8 engine prefers
a UTF-8 definition for the same name and arity. Replacing one encoding of
an `SQLITE_ANY` registration leaves the other definitions alive. See the
[registration checks](../../docs/testing/turso-sql/function-registration.md).

Patch 0073 adds ordinary aggregate registration through
`sqlite3_create_function_v2` and zeroed per-group storage through
`sqlite3_aggregate_context`. Registration data outlives its callbacks. Explicit
finalization calls the finalizer even for empty input. Error cleanup invokes
it only after a positive context-size request, matching SQLite's lifecycle.
Variadic arguments, replacement/removal and access flags are supported.
Patch 0074 adds `sqlite3_create_window_function`, as described below.

The final binding and pinned SQLite match 157 aggregate observations and all
3,316 retained C comparisons. Both Mako engines pass the full candidate08
native suite of 38 cases and 3,457 observations. After the allocation-cleanup
correction, both repeat eight aggregate cases and 157 observations, with
ownership, strict Clippy, C/C++ header and production dependency checks.
That checkpoint's native suite has 39 cases. Full SQLite compatibility remains
incomplete; the previous full native run and corrected binding follow-up have
separate source and executable records.

Patch 0074 adds window registration with value/inverse callbacks, per-window
state, typed results, access flags and cleanup that preserves SQLite's write
completion order. The revised frontend supports synchronous callback writes,
statement rollback and retained child RETURNING statements on logical storage.
It passes 836 window observations and all 3,473 retained C observations.
Twenty-four window groups bring the default C API suite to 63 cases and
4,309 observations. Both Mako engines pass this full native suite, ownership
tests, strict Clippy, C/C++ headers and the production dependency checks.
A recursive registration destructor-count discrepancy remains open. See the
[window callback checkpoint](../../docs/testing/turso-sql/window-callbacks.md)
for its exact scope and the separately retained unsupported callback-close probe.

The preceding BLOB-binding run retains one Masstree catalog-initialization BUSY
failure. The latest selection repeats every parent control, including that
case. Passing the latest selection does not establish the original cause or
close the runtime initialization issue.
