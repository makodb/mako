# SQLite tracing over Turso

Status: isolated build19 matches 91 of 96 differential modes, including
1,237 observations in matching modes. Reopen lifecycle, interruption, ordinary
index, expression-index and view callbacks now match. Two automatic-index
cases still differ before the index's storage root is loaded. CHECK
validation's helper query and the standalone binding's default ATTACH and
WITHOUT ROWID gates remain open. Broader checks for build19 are running.
Build17 passed all 24,464 standalone SQL cases, with 873 existing skips, and
selected core, binding and integration checks. These drafts are outside the
integrated frontend patch series and have not been qualified against native
Mako storage.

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

## ALTER schema execution

Thirteen additional cases compare ADD, RENAME and DROP COLUMN, related
objects, temporary tables, rollback and savepoints. Both SQLite references
agree. The previous library fails all thirteen; the attachment case stops
before ALTER because the standalone C binding requires its existing
experimental-feature API. With that API enabled, two attachment variants
reach ALTER and still reproduce missing schema callbacks.

The correction lets the SQLite catalog request a full schema reload after
ALTER. Other catalogs retain their own schema update path. The reload reads
actual catalog rows in the parent's transaction. It retains type and sequence
metadata while rebuilding tables, indexes, views and triggers, including the
temporary schema when present. The parent's schema cookie change supplies
transaction undo.

A second differential probe shows why installing every object after the
scan is insufficient. In SQLite's first table-row callback, a nested query
cannot yet find that table. In later callbacks it can read the added column.
The draft initially exposes the old columns throughout the scan. Installing
each table after its callback returns fixes all four nested table-query cases.
A schema-reparse guard remains held across I/O yields. A failed temporary
reload restores its previous cache even when the parent has no temporary-page
undo journal. Two later probes inspect explicit-index and view lookup during
reentrant reload. The view probe matches; the index initially remains
unavailable until the scan finishes. Installing an explicit index after its
catalog row returns makes both probes match SQLite. Indexes whose backing
tables are not yet available retain the deferred path.

Four interruption cases inspect data and trigger behavior after stopping a
main or temporary reload. The first correction passes three. Inside an
explicit transaction, the native pager path treats interruption as a clean
stop and leaves the transaction open. The revised path reports the interrupt
to error cleanup and rolls back an interrupted writer even when it has a
statement journal. All four cases then match SQLite, including autocommit
state and subsequent trigger execution.

Build15 matches 77 of 81 modes, with the index-visibility failure still open.
Its broader run passes 1,882 core tests, 18 binding tests and 204 integration
tests, but fails two of 24,464 SQL cases. Both failures expose inherited domain
defaults lost during schema reload: existing short records return NULL instead
of the declared default. Build16 restores an inherited default when resolving
a column's custom type, preserving explicit defaults and generated columns.
All 171 cases in the two affected SQL files then pass, with one existing skip.

Build16 also fixes index publication. The complete C comparison now matches
78 of 81 modes and 1,113 observations. The broader run has since exposed four catalog rename regressions: deferred
automatic indexes are installed after explicit indexes, reversing index-list
order. The captured runner reproduces all four failures in the unchanged
`catalog-names.sqltest` file. The correction must preserve SQLite's index
order as well as visibility during callbacks. Full SQL and lint checks are
complete in `sql-trace-alter-regressions-02.json`: 24,460 SQL passes, four
failures and 873 existing skips. The 1,882 core, 18 binding and 204 integration
tests pass, as do PostgreSQL compilation and strict binding lint. Core lint
retains the same 104 baseline findings. Build15's failed run remains preserved;
no result from preceding sources qualifies the current source.

Build17 installs a table's collected automatic indexes before its first
explicit index. The 203 cases across the domain and catalog files pass, with
one existing skip. The broader run passes 24,464 SQL cases, 1,882 core tests,
18 binding tests and 204 integration tests. PostgreSQL compilation and strict
binding lint pass; core lint retains the same 104 baseline findings. The
81-mode differential comparison retains the same 78 matches. Source hashes
match at completion, and all 27 changed files are preserved separately.

Nine reopen lifecycle modes and two reentrant index/view modes agree between
SQLite release and debug references and fail on the preceding draft. The
next correction gives the schema loader the same actual-statement owner,
scoped to C API admission, and releases the diagnostic mutex before first
preparation can invoke callbacks. Each schema row is published after its
callback returns. Build18 matches 88 of 92 modes: the original reopen case,
eight of nine new lifecycle modes and the reentrant view case now pass.
Interrupted prepare returns SQLITE_ERROR instead of SQLITE_INTERRUPT, and
index lookup remains delayed.

Build19 corrects the interrupted-prepare result and publishes each ordinary
index after its catalog-row callback. The final schema construction retains
and validates every original row, rebuilding index order. All nine reopen
lifecycle modes and both metadata modes then match. Four further index probes
agree between SQLite references. Expression indexes match after the fix;
automatic indexes remain different during their first index-row callback.
SQLite has already created their definitions from the table row, with an
unresolved storage root. A nested query can prepare, but execution fails.
The draft instead rejects preparation until that index row is installed.
The default WITHOUT ROWID probe stops at the standalone feature gate on both
build17 and build18. This is preserved separately from callback failures.
Custom-type mode still defers index publication until its type metadata loads.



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
| `sql-trace-alter-schema-before-01.json` | Thirteen pre-fix failures against matching release/debug references |
| `sql-trace-alter-attachment-before-01.json` | Diagnostic confirms the standalone ATTACH feature gate |
| `sql-trace-alter-attachment-enabled-02.json` | Two configured attachment failures before, two matches after |
| `sql-trace-alter-reentry-01.json` | Four nested table-query failures expose delayed schema visibility |
| `sql-trace-alter-interrupt-01.json` | Three interruption cases pass; explicit-transaction cleanup fails in both intermediate libraries |
| `sql-trace-alter-after-04.json` | Build15 matches 76 of 79 modes in 1,093 observations; source hashes unchanged |
| `sql-trace-v2-build-15.json` | Captured preceding library and source identities |
| `sql-trace-alter-reentry-metadata-before-01.json` | View lookup matches; index lookup fails because publication is delayed |
| `sql-trace-alter-source-15.json` | Preserves all 26 changed files from build15 |
| `sql-trace-alter-regressions-01.json` | Two inherited-default SQL regressions; other selected checks pass |
| `sql-trace-alter-refinement-setup-01.json` | Preserved partial edit before an assertion stopped preparation; no build ran |
| `sql-trace-v2-build-16.json` | Captured preceding library and source identities |
| `sql-trace-alter-domain-focus-01.json` | All 171 affected-file SQL cases pass, with one existing skip |
| `sql-trace-alter-after-05.json` | 78 of 81 modes match, in 1,113 observations; source hashes unchanged |
| `sql-trace-alter-source-16.json` | Preserves build16 before the index-order correction |
| `sql-trace-alter-regressions-02.json` | 24,460 SQL passes and four index-order failures; other selected checks pass |
| `sql-trace-index-order-edit-01.json` | Installs collected automatic indexes before the table's first explicit index; build17 qualification passes |
| `sql-trace-catalog-before-01.json` | Four index-order failures reproduced; 28 controls pass |
| `sql-trace-reopen-lifecycle-before-01.json` | Nine reopen lifecycle modes agree between SQLite references; all nine fail on build16 |
| `sql-trace-v2-build-17.json` | Captured ordering correction and source identities |
| `sql-trace-alter-source-17.json` | Preserves all 27 changed files from build17 |
| `sql-trace-alter-after-06.json` | 78 of 81 modes match, in 1,113 observations |
| `sql-trace-alter-domain-catalog-focus-02.json` | 203 cases pass, with one existing skip |
| `sql-trace-alter-regressions-03.json` | 24,464 SQL passes; selected core, binding and integration checks pass; source hashes unchanged |
| `sql-trace-reopen-metadata-before-01.json` | Two reopen index/view modes agree between SQLite references; both fail on build17 |
| `sql-trace-reopen-driver-edit-01.json` | Scoped schema-loader ownership correction |
| `sql-trace-v2-build-18.json` | Captured first reopen correction |
| `sql-trace-reopen-after-01.json` | 88 of 92 modes match; interrupted prepare and index visibility differ |
| `sql-trace-reopen-index-before-01.json` | Four additional SQLite index oracles; draft fails three callbacks and stops at the WITHOUT ROWID gate |
| `sql-trace-without-rowid-setup-01.json` | Split setup confirms the feature gate on build17 and build18 |
| `sql-trace-reopen-refinement-01.json` | Preserves 30 changed build18 files and the result-code/index correction |
| `sql-trace-v2-build-19.json` | Captured refined reopen correction |
| `sql-trace-reopen-after-02.json` | 91 of 96 modes match, in 1,237 observations; source hashes unchanged |

The first internal-row probe stopped at source-identity preflight because it
selected the library from before the existing lint cleanup. No C consumer ran.
That setup failure remains in `sql-trace-internal-rows-before-01.json`.
The corrected probe uses the already captured, source-matching build08.

The preceding internal-row regression run retains 873 existing SQL skips and
nine existing core ignores.
All source hashes match at completion. Core lint still fails with the same
104 baseline diagnostics, with none added or removed. After qualification,
only the two compatibility documents change to describe the remaining gaps.
`sql-trace-v2-stage-02.json` preserves the nineteen-file patch and source tree
`d62cdc71e5fcafdad8daaad6bed85e8fad9f86f0`, including that documentation-only
delta. The patch is not applied to the managed frontend.

Reopened-schema loading is under qualification, including the unresolved
automatic-index definitions and custom-type index publication. CHECK validation and direct
transactional/attached logical catalog refresh still need actual internal
execution with SQLite's callback timing. The unconfigured attachment failure remains preserved alongside the
configured passing cases. Native-provider qualification, further reentrant
metadata coverage, allocation failures and database-library sanitizer checks
remain required. The captured libraries are not sanitizer-instrumented.

The [evidence manifest](trace-v2-logs.sha256) records immutable terminal results.
Live regression records are excluded until they finish.
