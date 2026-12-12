# SQLite tracing over Turso

Status: isolated build33 passes 24,471 SQL cases, 1,882 core tests, 18 binding
tests and 204 integration tests, with 873 SQL skips and nine core ignores.
Strict binding lint and PostgreSQL compilation pass; core lint retains the
104 preserved baseline findings. All 29 rollback/publication/reload scenarios,
103 original trace modes, 11 ALTER validation modes and three peer retry modes
match the reference results. Source hashes remain unchanged at completion.
Logical main catalog callbacks pass the later 191-case model run. Attached
logical reloads and logical rollback-cache timing remain open. This draft is
outside the integrated frontend patch series and has not been qualified
against native Mako storage.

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

Build19 passes all 24,464 SQL cases, 1,882 core tests, 18 binding tests and
204 integration tests, plus PostgreSQL compilation and strict binding lint.
Core lint adds two findings: a string assignment and the size of the reparse
enum. That run remains a failed qualification. The next correction uses a
fallible boxed loader and adjusts the assignment. Build20 stops at a boxed
instruction-error type mismatch; its sources and compiler output are retained.
Build21 includes the one-line conversion correction.

Build21 installs automatic-index definitions immediately after the table-row
callback, with unresolved storage roots. Each index-row callback then precedes
installation of that root without changing index order. A statement prepared
against an unresolved root retains that state and fails on execution. The C
binding preserves SQLite's legacy step error class and the underlying
reset/finalize diagnostic. All automatic-index and unresolved-root comparisons
match, including a retained statement and repeated execution after reset.
The default ATTACH and WITHOUT ROWID cases now reach their implementations
and match the references too. The original gated failures remain preserved.

## Targeted integrity checks and pragma helpers

The remaining ALTER CHECK case depends on a table-specific quick_check query.
Six initial comparisons expose four gaps: the target, quoted and missing table
names are ignored, and the table-valued form rejects its arguments. The global
check and error-count limit controls match. Twenty more comparisons cover
numeric tokens, quoted numeric names, temporary tables, views and WITHOUT ROWID.
SQLite release and debug builds agree in every case.

Build22 restricts native and logical tree roots and row checks to the selected
table. Partial checks skip unrelated page accounting; a partial catalog check
still includes the native freelist. The table-valued form accepts the table and
schema arguments. All six initial comparisons and 19 of the 20 added comparisons
match. The remaining numeric table-valued argument is discarded instead of
converted to text. Seven new SQL tests reproduce five failures on the preserved
build21 runner, then pass six cases on build22. The numeric-name case still fails.
These failures are retained before the next correction.

Three row-callback probes and eight callback-lifecycle probes expose missing
internal pragma handles. The latter cover statement start, row and profile
callbacks, reset, early finalization, a missing table, nested queries and
interruption. Both SQLite references agree; build22 fails all eight modes.
The next draft gives the actual pragma VM a C handle while preserving its
nested transaction ownership. It distinguishes ordinary helper SQL from schema
catalog reads and displays raw commented SQL during nested execution. Build23
stops at a compiler diagnostic requiring an explicit raw-pointer field borrow.
Build24 contains that correction. All three row-inspection cases and the
20 argument comparisons pass. Five of eight event/lifecycle cases match;
terminal errors leave the busy flag set, and sqlite3_exec retains whitespace
between statements. Build25 clears busy when the VM is terminal and trims
only separators between exec statements. All eight cases then match, while
the previous 102 passing schema/reopen modes remain unchanged.

Eleven ALTER validation cases compare ordinary and generated columns, STRICT
defaults, temporary tables, unrelated invalid rows and an explicit transaction.
Nine differ on build25 because validation runs before the schema reload and
has no real pragma helper. Two controls correctly avoid validating an existing
CHECK when ADD introduces no new constraint. Four metadata comparisons also
show SQLite's nested CASE result name on ALTER, despite there being no result
rows. The next draft emits the actual table-valued check after reload and
consumes its rows in SQLite's WHERE/CASE order. Build26 stops at a collation
constant mismatch; that compile failure and source are preserved. Build27 contains the corrected constant and CASE result metadata. All 103
original modes and all four added metadata cases match. Ten of 11 added ALTER
validation cases match; the explicit-transaction case fails during its next
read with SQLITE_SCHEMA. A diagnostic variant preserves that failure before
an assertion hides it. Three variants cover main, TEMP and an attached table.
The first two cannot read after rollback; the attached table's rows are correct
but its retained connection diagnostic differs.

Build28 captures each native write target's schema staging before opening its
statement savepoint. A successful statement rollback restores that cache and
invalidates its cached cookie. The change does not restore unrelated database
caches or replace the logical provider's existing schema undo. All 103 original
modes and all 11 added validation modes match. Its broader run completes with
one inherited diagnostic expectation failure and one new binding lint finding.
The exact WITHOUT ROWID ALTER input returns `CHECK constraint failed` in both
SQLite references and build28. The old assertion expected an expression suffix.
That oracle comparison supports correcting the assertion; the original failed
run remains preserved.

More precise rollback probes reveal that the eager cache restoration differs
from SQLite. SQLite prepares the next `SELECT *` with the failed ADD COLUMN's
two-column cache. Its first step detects the restored cookie, profiles that
failed attempt, reloads the actual catalog and recompiles to one column. The
reprepare counter becomes one and the connection retains `database schema has
changed` after DONE. This also happens when COMMIT precedes the read, for main,
TEMP and attached tables. Build28 preserves the rows and transaction state,
but prepares one column without that retry. Keeping the stale description
must not permit it to be published as a committed schema. Build30 addresses
that separation for native main below.

An independent peer-DDL probe exposes part of the same retry path without
statement rollback. Build28 emits a second STMT event, omits the failed
attempt's PROFILE, adopts a shared cache without the catalog row callbacks,
and clears the schema-change diagnostic. Both SQLite references agree in the
ordinary, reentrant and interrupted modes. Build29 adds an event at the actual
schema-cookie failure, profiles that attempt, reloads the main catalog through
its real statement, and retains the successful reprepare diagnostic. It also
uses a lexical C handle reference to address the binding lint finding while
retaining the compiler's required explicit borrow. All three new retry modes
match in 35 observations; the existing 103 modes and all 11 ALTER validation
modes also match. The broader build29 run passes 24,471 SQL cases, 1,882 core
tests, 18 binding tests and 204 integration tests. Strict binding lint passes;
core lint has the same 104 baseline findings. The original broader01 failures
remain preserved.

The next five-case probe checks native main rollback without tracing, including
commit, earlier successful DDL, named savepoint rollback, full rollback and a
subsequent transaction rollback. It also opens a peer and reads the committed
data and surviving DDL. Both SQLite references agree. Build29 returns correct
rows but eagerly changes the cached prepared column count in every case. The
first probe attempt fails at a C indentation warning before running; its source
and failure record remain preserved.

Build30 retains the failed native main DDL description for preparation and
keeps the surviving schema in a separate connection-owned slot. Native WAL and
MVCC commit publication, raw main commit publication and named savepoint
snapshots use that surviving schema. Successful catalog reload or full schema
restoration clears the slot. Saving the already-owned Arc adds no allocation
to statement rollback. TEMP and attached caches retain their previous eager
restoration while their reload path is addressed separately.

All five publication/savepoint cases match in 74 observations. Native main
rollback and commit-before-read tracing match in 21 and 24 observations. The
TEMP and attached variants retain their earlier differences. All 103 original
modes, 11 ALTER validation modes and three peer-retry modes still match on
build30. Its broader regression run passes 24,471 SQL cases, 1,882 core tests,
18 binding tests and 204 integration tests. PostgreSQL compilation and strict
binding lint pass; core lint retains the same 104 baseline findings.

Build31 extends the surviving-schema slots to TEMP and attached databases.
Their schema-cookie retries execute the existing ParseSchema catalog VM,
including real row callbacks, under the caller's storage snapshot. All three
rollback lifecycle modes and all six reentrant/interrupted reload modes match.
Nine of ten secondary publication cases match. An attached commit omits one
catalog-row callback, and a later empty rollback discards cached metadata too
early. A further probe fails when main ALTER reloads a stale TEMP schema: the
nested reader starts another reload and reports that the table already exists.
Both SQLite references agree on these failing-before cases.

Build32 moves the failed attached DDL description into the connection's read
cache at commit while publishing only the surviving schema to other connections.
An empty rollback then leaves the cached description available until execution
checks its cookie. Full native secondary catalog reloads compile their reader
with the surviving cookie. A completed reload clears the rollback snapshot so
later DDL cannot publish an obsolete schema. The build31 source and binaries
remain preserved.

All 29 rollback/publication/reload scenarios now match: five main publication
cases, ten secondary publication cases, three rollback and three commit trace
cases, six callback actions and two intervening-reload cases. The 103 original
trace modes, 11 ALTER validation modes and three peer retry modes also match.
Build32 broader qualification stops at one new `assigning_clones` lint.
Build33 uses `clone_from` for the helper's optional statement factory. The
same focused modes pass again. Broader build33 qualification passes 24,471
SQL cases, 1,882 core tests, 18 binding tests and 204 integration tests. Strict
binding lint and PostgreSQL compilation pass, core lint matches the 104
baseline findings, and source hashes remain unchanged.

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
| `sql-trace-reopen-regressions-01.json` | All functional checks pass; two new core lint findings keep qualification false |
| `sql-trace-reopen-index-enabled-before-01.json` | Configured automatic-index cases still fail; expression-index control passes |
| `sql-trace-reopen-unresolved-before-01.json` | Three failures cover immediate, retained and reset statement diagnostics |
| `sql-trace-unresolved-index-edit-01.json` | Preserves 32 changed build19 files and the next correction |
| `sql-trace-v2-build-20.json` | Preserved instruction-error type mismatch; no library produced |
| `sql-trace-root-error-conversion-01.json` | Preserves 35 changed build20 files before the one-line conversion fix |
| `sql-trace-v2-build-21.json` | Captured refined automatic-index implementation |
| `sql-trace-reopen-after-03.json` | 102 of 103 modes match, in 1,292 observations; source hashes unchanged |
| `sql-quick-check-target-before-01.json` | Four targeted/table-valued quick_check failures and two passing controls |
| `sql-trace-reopen-regressions-02.json` | Build21 functional checks pass; core lint matches its preserved baseline |
| `sql-quick-check-arguments-before-01.json` | Twenty argument/scope oracles; 18 draft failures |
| `sql-quick-check-target-edit-01.json` | Preserves build21 before targeted native/logical checks |
| `sql-trace-v2-build-22.json` | Captured targeted-check library |
| `sql-quick-check-target-after-01.json` | All six initial modes match |
| `sql-quick-check-arguments-after-01.json` | 19 of 20 added modes match; numeric table-valued argument fails |
| `sql-quick-check-target-regressions-01.json` | SQL cases improve from two of seven to six of seven; qualification remains false |
| `sql-trace-pragma-helper-before-01.json` | Three missing helper-row traces on build21 |
| `sql-trace-pragma-events-before-01.json` | Three event comparisons on build22; all fail |
| `sql-trace-pragma-events-before-02.json` | Eight event/lifecycle comparisons on build22; all fail |
| `sql-trace-pragma-driver-edit-01.json` | Preserves 42 changed build22 files before helper ownership and argument conversion |
| `sql-trace-v2-build-23.json` | Preserved explicit-borrow compile failure; no library |
| `sql-trace-pragma-explicit-borrow-01.json` | Preserves 44 changed build23 files before the compiler correction |
| `sql-trace-v2-build-24.json` | Captured helper-tracing library |
| `sql-trace-pragma-helper-after-01.json` | All three helper row-inspection modes match |
| `sql-trace-pragma-events-after-01.json` | Five of eight lifecycle modes match; terminal-busy and exec-whitespace differences remain |
| `sql-quick-check-arguments-after-02.json` | All 20 added target/argument modes match |
| `sql-trace-reopen-after-04.json` | The previous 102 matching schema/reopen modes remain unchanged |
| `sql-trace-pragma-lifecycle-edit-01.json` | Preserves build24 before terminal-busy and exec-whitespace corrections |
| `sql-trace-v2-build-25.json` | Captured lifecycle correction |
| `sql-trace-pragma-events-after-02.json` | All eight lifecycle modes match |
| `sql-trace-reopen-after-05.json` | 102 of 103 schema/reopen modes still match |
| `sql-trace-alter-validation-before-01.json` | Nine new validation-trace failures and two passing controls |
| `sql-trace-alter-validation-metadata-before-01.json` | Three metadata failures and one passing control |
| `sql-trace-alter-validation-edit-01.json` | Preserves build25 before validation through the actual pragma cursor |
| `sql-trace-v2-build-26.json` | Preserved collation constant compile failure |
| `sql-trace-alter-validation-metadata-edit-01.json` | Preserves build26 and adds CASE result metadata |
| `sql-trace-alter-collation-correction-01.json` | Uses the existing BINARY constant before the next build |
| `sql-trace-v2-build-27.json` | Captured ALTER validation and metadata implementation |
| `sql-trace-reopen-after-06.json` | All 103 original modes match in 1,298 observations |
| `sql-trace-alter-validation-after-01.json` | Ten of 11 added modes match; explicit transaction fails on subsequent read |
| `sql-trace-alter-validation-metadata-after-01.json` | All four metadata modes match |
| `sql-trace-alter-validation-diagnostic-01.json` | Subsequent read reports SQLITE_SCHEMA after failed ADD COLUMN |
| `sql-trace-alter-validation-rollback-before-01.json` | Main/TEMP reads fail; attached rows match but its retained diagnostic differs |
| `sql-trace-statement-schema-undo-edit-01.json` | Preserves build27 before per-target native schema undo |
| `sql-trace-v2-build-28.json` | Captured native schema undo |
| `sql-trace-reopen-after-07.json` | All 103 original modes match, 1,298 observations |
| `sql-trace-alter-validation-after-02.json` | All 11 added validation modes match |
| `sql-trace-alter-validation-rollback-after-01.json` | Rows and result codes match; retained diagnostics differ in all three cases |
| `sql-trace-alter-rollback-reprepare-before-01.json` | Main/TEMP/attached metadata and retry lifecycle differ from both SQLite references |
| `sql-trace-alter-rollback-commit-before-01.json` | The same deferred reload is required when COMMIT precedes the read |
| `sql-trace-validation-regressions-01.json` | 24,470 SQL passes, one diagnostic assertion failure; strict binding lint also fails |
| `sql-trace-schema-retry-before-01.json` | Peer DDL exposes missing retry PROFILE and catalog rows |
| `sql-trace-schema-retry-before-02.json` | Ordinary, reentrant and interrupted retry modes all differ |
| `sql-trace-without-rowid-validation-oracle-01.json` | Both SQLite references and build28 match the exact failing ALTER input |
| `sql-trace-schema-retry-edit-01.json` | Preserves build28 before real retry events, main reload, diagnostics, lint and oracle-backed expectation correction |
| `sql-trace-v2-build-29.json` | Captured real schema-retry correction |
| `sql-trace-schema-retry-after-01.json` | Three retry modes match, 35 observations |
| `sql-trace-reopen-after-08.json` | All 103 original modes still match, 1,298 observations |
| `sql-trace-alter-validation-after-03.json` | All 11 ALTER validation modes still match |
| `sql-trace-validation-regressions-02.json` | Build29 passes all selected standalone checks, including 24,471 SQL cases and strict binding lint |
| `sql-main-rollback-publication-before-01.json` | Preserved C indentation compile failure; no SQL observations |
| `sql-main-rollback-publication-before-02.json` | Five main cache/publication scenarios differ before the fix; both SQLite references agree |
| `sql-native-main-rollback-cache-preview-01.json` | Nonmutating code preview before documentation additions |
| `sql-native-main-rollback-cache-edit-01.json` | Preserves build29 before separating main cached metadata from commit/savepoint schemas |
| `sql-native-main-rollback-cache-format-01.json` | Formats only owned Rust changes |
| `sql-trace-v2-build-30.json` | Captured native main deferred-cache implementation |
| `sql-main-rollback-publication-after-01.json` | All five scenarios match in 74 observations |
| `sql-trace-alter-rollback-reprepare-after-01.json` | Main matches 21 observations; TEMP/attached still differ |
| `sql-trace-alter-rollback-commit-after-01.json` | Main matches 24 observations after COMMIT; TEMP/attached still differ |
| `sql-trace-reopen-after-09.json` | All 103 original modes still match |
| `sql-trace-alter-validation-after-04.json` | All 11 validation modes still match |
| `sql-trace-schema-retry-after-02.json` | All three peer-retry modes still match |
| `sql-trace-validation-regressions-03.json` | Build30 broader checks pass; source unchanged; core lint retains 104 baseline findings |
| `sql-secondary-rollback-publication-before-01.json` | Ten secondary publication cases fail cached metadata timing; SQLite references agree |
| `sql-trace-rollback-reload-actions-before-01.json` | Main callback controls pass; four secondary modes fail before deferred reload |
| `sql-secondary-rollback-cache-preview-01.json` | Nonmutating preview of secondary cache and actual catalog VM changes |
| `sql-secondary-rollback-cache-edit-01.json` | Preserves build30 before adding TEMP/attached deferred caches and catalog VM reloads |
| `sql-secondary-rollback-cache-format-01.json` | Formats only owned Rust changes |
| `sql-trace-v2-build-31.json` | Captured secondary rollback implementation |
| `sql-trace-alter-rollback-reprepare-after-02.json` | All three rollback lifecycle modes match |
| `sql-trace-alter-rollback-commit-after-02.json` | Main/TEMP match; attached commit omits one catalog-row callback |
| `sql-secondary-rollback-publication-after-01.json` | Nine of ten match; attached empty next rollback discards cached metadata early |
| `sql-trace-rollback-reload-actions-after-01.json` | All six reentrant/interrupted reload modes match |
| `sql-secondary-rollback-intervening-reload-before-01.json` | TEMP sequence fails; attached control matches both references |
| `sql-secondary-rollback-reload-diagnostic-01.json` | TEMP failure isolated to unrelated main ALTER reporting duplicate table |
| `sql-secondary-rollback-refinement-edit-01.json` | Preserves build31 before attached read-cache publication and secondary full reload corrections |
| `sql-secondary-rollback-refinement-format-01.json` | Formats only owned Rust changes |
| `sql-trace-v2-build-32.json` | Captured correction for the three secondary edge cases |
| `sql-secondary-rollback-publication-after-02.json` | All ten secondary publication cases match |
| `sql-trace-alter-rollback-commit-after-03.json` | All three commit lifecycle modes match |
| `sql-trace-alter-rollback-reprepare-after-03.json` | All three rollback lifecycle modes match |
| `sql-trace-rollback-reload-actions-after-02.json` | All six callback modes still match |
| `sql-secondary-rollback-intervening-reload-after-01.json` | Both intervening reload cases now match |
| `sql-main-rollback-publication-after-02.json` | All five main publication cases still match |
| `sql-trace-reopen-after-10.json` | All 103 original modes match build32 |
| `sql-trace-alter-validation-after-05.json` | All 11 validation modes match build32 |
| `sql-trace-schema-retry-after-03.json` | All three peer retry modes match build32 |
| `sql-trace-validation-regressions-04.json` | Stops at one new assigning_clones lint; failure preserved |
| `sql-secondary-reload-lint-edit-01.json` | Preserves build32 before clone_from correction; lint baseline unchanged |
| `sql-trace-v2-build-33.json` | Captured lint correction |
| `sql-secondary-rollback-publication-after-03.json` | All ten secondary publication cases match build33 |
| `sql-trace-alter-rollback-commit-after-04.json` | All three commit lifecycle modes match build33 |
| `sql-trace-alter-rollback-reprepare-after-04.json` | All three rollback lifecycle modes match build33 |
| `sql-trace-rollback-reload-actions-after-03.json` | All six callback modes match build33 |
| `sql-secondary-rollback-intervening-reload-after-02.json` | Both intervening reload cases match build33 |
| `sql-main-rollback-publication-after-03.json` | All five main publication cases match build33 |
| `sql-trace-reopen-after-11.json` | All 103 original modes match build33 |
| `sql-trace-alter-validation-after-06.json` | All 11 validation modes match build33 |
| `sql-trace-schema-retry-after-04.json` | All three peer retry modes match build33 |
| `sql-trace-writer-metadata-oracle-01.json` | Both SQLite references and build33 emit a catalog row while preserving the existing writer |
| `sql-trace-validation-regressions-05.json` | Build33 broader checks pass with unchanged source and the original lint baseline |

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

After build33 qualification, `sql-trace-v2-stage-03.json` exports the complete
62-file draft with tree `fef85b930dacdae0e8fc4788bd4a2275adfcbc6f`. Its temporary
index leaves the original index and source unchanged. The patch and every
changed source file are retained for later integration. Stage02 remains the
historical nineteen-file capture; neither patch is applied to the managed
frontend.

The logical main catalog now executes the same internal catalog statement while
an existing writer owns the transaction. The before probe passes three controls
and fails the held-writer callback case. Two intermediate edits retain duplicate
catalog-row callbacks during schema retry. Reusing an already initialized cache
only when its authentic cookie still matches removes that duplicate. All four
callback cases then pass, including reentry and interruption.

Running the complete logical model also exposed an existing selected-table
integrity contract error. Its baseline has 189 passes, one callback failure and
one process abort. The abort reproduces in a fresh process; the 17 cases that
follow it all pass separately. The selected-tree contract and model correction
then pass all 191 cases. Full integrity checks still require every live root.
The separate [storage evidence](selected-integrity.md) covers the Mako storage
operation; provider callback routing and native qualification remain pending.

`sql-trace-v2-stage-04.json` exports the 65-file draft with tree
`b75b1dbc366cb567b5a614017963cfb41171441f`. It preserves the qualified model,
strict binding lint, PostgreSQL compile and unchanged 104-diagnostic core lint
baseline. The earlier 24,471-case SQL run belongs to build33, before four logical
files changed. Stage04 has no standalone library qualification of its own.

A fresh 86-file candidate combines stage04 with the corrected checkpoint,
logical statement rollback and compound ordering drafts. The sole merge conflict
was at the end of the logical test file; both independent test additions remain.
Both input checkouts verify unchanged. Its captured library matches all 146
tracing/schema/rollback modes in 1,923 observations. The combined model passes
208 cases. The broader standalone run exposes one old native-extension assertion
that expects an interrupted writer transaction to survive. It also retains a
driver count failure: the SQL run actually passes all 24,485 cases with 873 skips,
but the driver expected only 24,478. An occurrence audit proves that the combined
run is the exact union of both earlier selections, including seven target-table
checks and fourteen compound-order checks, with every shared outcome unchanged.
Core tests, binding tests, fault injection, PostgreSQL compile and strict binding
lint pass. Core lint retains its 104 baseline findings. Native Mako qualification
is in progress. The managed frontend remains unchanged.

A nested-writer C probe distinguishes requesting interruption from observing
`SQLITE_INTERRUPT`. In its first version SQLite completes near the end of a
callback, while Turso reports interruption. The pinned header explicitly permits
completion before a nearly finished operation observes the request. That probe's
exact-comparison result remains false. In the second version the helper itself
returns `SQLITE_INTERRUPT`. Both SQLite references and Turso then roll back the
entire writer transaction, including prior writes, in both explicit and automatic
transactions. The original Rust test already requires that interruption result;
its transaction-survival expectation is incorrect. A fresh frontend copy changes
only that expectation and passes all 48 native-extension tests. Production code
is byte-identical to the combined candidate. The contract
analysis does not waive native failures or establish full interrupt compatibility.

`sql-trace-combined-corrected-qualification-01.json` ties the corrected test to
the unchanged production source and inherited checks. It preserves both original
failed rows and the independent evidence resolving them. The selected standalone
coverage comprises 684 integration cases, 1,882 core tests, 18 binding tests,
24,485 SQL cases, 60 checkpoint modes and 146 trace modes.
`sql-trace-combined-stage-01.json` exports all 87 changed files at tree
`cad26673bda65ff59474a68f2dee5bf9d5cabcbf`. The patch applies cleanly to the
managed frontend in a read-only check. It is not integrated or native-qualified.

The combined native campaign reproduces five main-database cache mismatches
after failed ALTER validation. SQLite prepares against the failed two-column
description until execution checks the stored cookie; logical rollback had
restored the one-column description immediately. The committed data matches.
Five new model cases reproduce the failure for commit, prior DDL, savepoint
rollback, full rollback and a later empty rollback. Their original failing
binary is retained in `sql-logical-rollback-cache-before-01.json`.

A fresh frontend copy defers statement-cache restoration and retains the valid
transaction schema separately for publication and savepoint snapshots. Full
rollback and rollback to a named savepoint still restore that schema immediately.
Actual catalog reload clears the retained publication state. The correction
passes all five focused cases and all 213 logical model cases. Formatting changes
no Rust bytes; the final documentation addition describes this lifetime.
`sql-logical-rollback-cache-after-01.json` and
`sql-logical-rollback-model-01.json` retain the passing executable and source
identity. The earlier native campaign has completed on its unchanged candidate;
the corrected native results are recorded below.

The corrected cache also passes PostgreSQL compilation and strict binding lint.
Core lint preserves all 104 baseline findings, with none added or removed.
`sql-logical-rollback-stage-02.json` exports the 88-file candidate at tree
`25e3f59f3b6bec8550b22658ca642ef6debfc658`. The first export attempt retained
the earlier 87-file count assertion and stopped before writing a patch. The
additional changed file is `core/connection/logical_schemas.rs`. The corrected
export passes the managed frontend's read-only apply check and is not integrated.

Six attached-database native modes abort during fixture setup, before producing
observations. Their unchanged C sources derive a `.aux` path, but the Mako test
wrapper registered only the primary path. A fresh provider copy registers that
exact derived catalog before opening the main connection. Four strict C syntax
configurations pass; the fixture bodies and production code remain unchanged.
The first corrected native queue was cancelled before build or SQL execution.
The replacement queues 45 cases per engine after the existing campaign ends,
including the main-cache cases, configured attached cases, rollback traces,
record-limit rollback and selected integrity checks. No timeout was increased.

`sql-trace-combined-native-focused-01.json` finishes all 209 cases on each
engine. RocksDB and Masstree each pass 194 and fail the same 15 cases: five
main-cache publication modes, six unconfigured attachment setup modes and four
rollback trace-timing modes. There are no new case timeouts. Both engines pass
production builds, consumer and fixture builds, and strict owned lint. All 30
failed histories are copied and hash-verified; source hashes remain unchanged.
This is a failed qualification. The corrected-cache campaign starts only after
this terminal result and retains the original failures as evidence.

`sql-logical-rollback-native-focused-02.json` passes all 45 cases on each engine,
including every previously failing mode. Both production libraries, test and
consumer builds, fixture builds and strict owned lint pass. Source hashes remain
unchanged. The run also covers all nine record-limit rollback cases, five
integrity cases, WITHOUT ROWID schema handling and fixture-manifest coverage.
The original 30 failures remain preserved; their cache, trace timing and derived
attachment setup corrections now have native evidence. Earlier unrelated RPC
and case timeouts remain open.

Reopened native schema loading passes its scoped standalone regression run.
Custom-type index publication remains deferred. Native ALTER CHECK validation
runs through the actual pragma helper. Logical deferred rollback-cache timing
and the configured attachment setup pass their selected native cases.
Further reentrant metadata coverage,
allocation failures and database-library sanitizer checks remain required. The
captured libraries are not sanitizer-instrumented.

The [evidence manifest](trace-v2-logs.sha256) records immutable terminal results.
Live regression records are excluded until they finish.
