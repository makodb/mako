# SQLite tracing over Turso

Status: an isolated frontend draft matches 54 of 56 differential modes,
including 942 observations in the matching modes. ALTER and schema loading
after reopening remain open. Broader standalone regression checks pass; this
draft is outside the integrated frontend patch series and has not been
qualified against native Mako storage.

SQLite's [trace interface](https://www.sqlite.org/c3ref/c_trace.html) exposes
the prepared statement responsible for each row event. The pinned SQLite
release and debug libraries also expose internal schema-query statements.
Callbacks can inspect their actual columns and rows, find them through
`sqlite3_next_stmt`, and execute or prepare sibling statements.

The draft starts at frontend commit
`8f233f15a316f3c356fe762394adbc07881d08d2`. Its initial tracing implementation
passes 38 of 39 modes, with the cold-schema case missing an internal row
event. Seven further cases inspect statement identity, saved SQL, metadata,
row values, busy state and statement enumeration. Both SQLite references
agree; the unchanged draft fails all seven.

## Internal statement ownership

The DDL correction gives an embedding ownership of the actual schema helper
through `InternalStatementDriver`. Its default implementation drives the
ordinary Turso statement. The C implementation owns that same VM in a C
statement handle, registers it in the connection's statement list, and emits
row events after stepping releases the mutable VM borrow. It retains the
handle across I/O yields and removes it when the helper finishes or is
discarded. Metadata, row buffers and execution state come from the helper.
The parent still owns the SQL transaction.

Engine-owned handles permit callback inspection. Application calls cannot
take over their execution or destruction. Application-owned siblings remain
usable after the helper finishes, including siblings added at the head of
the statement list while the helper is running.

This fixes the original cold-schema case and five CREATE cases: cold and
warm table creation, index creation, view creation and trigger creation.
The other 38 original tracing modes continue to match.

## Reentrant preparation

Eight lifecycle cases exercise multiple helper rows, nested execution,
callback replacement and disabling, close, interruption, and a retained
sibling statement. Their initial results expose a second difference:
SQLite returns null SQL text for statements prepared inside schema callbacks,
including application-owned siblings. This behavior is visible in the pinned
amalgamation's `sqlite3Prepare` path, which saves SQL only outside schema
initialization.

The correction separates saved-SQL visibility from statement ownership.
A schema helper's lifetime supplies the preparation context; each new C
statement retains its own visibility flag. Statement-start and profile events
also follow that context. Two added modes enable all trace event types.
All ten lifecycle modes now match both SQLite reference builds, including
retained row text and siblings that execute after the helper is destroyed.

## Evidence and remaining work

The local evidence records are:

| Record | Result |
|---|---|
| `sql-trace-v2-stage-01.json` | Preserved initial 17-file partial draft and prior checks |
| `sql-trace-internal-rows-before-02.json` | Seven matching SQLite oracles; seven failures on the unchanged draft |
| `sql-trace-internal-driver-after-01.json` | Initial real-VM owner fixes five CREATE modes and all 39 original modes |
| `sql-trace-internal-lifecycle-01.json` | Eight pre-fix failures; two reentrant SQL-visibility mismatches remain after the first correction |
| `sql-trace-internal-lifecycle-02.json` | Ten lifecycle modes match after the SQL-visibility correction; four failures retained from the preceding library |
| `sql-trace-internal-driver-after-02.json` | Original 39 modes and five CREATE inspection modes pass; ALTER and reopen remain failures |
| `sql-trace-v2-build-11.json` | Captured corrected library and source identities |
| `sql-trace-internal-regressions-01.json` | 24,464 SQL cases, 1,882 core tests, 18 binding tests and 126 integration tests pass; strict binding lint and PostgreSQL compilation pass |

The first internal-row probe stopped at source-identity preflight because it
selected the library from before the existing lint cleanup. No C consumer ran.
That setup failure remains in `sql-trace-internal-rows-before-01.json`.
The corrected probe uses the already captured, source-matching build08.

The broader run retains 873 existing SQL skips and nine existing core ignores.
All source hashes match at completion. Core lint still fails with the same
104 baseline diagnostics, with none added or removed. After qualification,
only the two compatibility documents change to describe the remaining gaps.
`sql-trace-v2-stage-02.json` preserves the nineteen-file patch and source tree
`d62cdc71e5fcafdad8daaad6bed85e8fad9f86f0`, including that documentation-only
delta. The patch is not applied to the managed frontend.

ALTER and reopened-schema loading use paths outside the DDL helper wrapped
here. They need actual internal execution with the correct callback timing;
extra callbacks with invented rows or an outer statement pointer would not
satisfy these tests. Native-provider qualification, remaining tracing lifecycle
coverage, allocation failures and database-library sanitizer checks remain
required. The captured libraries are not sanitizer-instrumented.
