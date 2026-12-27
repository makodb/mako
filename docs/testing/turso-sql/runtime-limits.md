# Runtime limits and value ownership

The maintained 115-patch frontend series includes connection-owned runtime
limits, value and callback ownership fixes, and additional result and binding
APIs. Its verified tree is `0a83f22b6078b5b31b6847f94523fd5f5190e3e6`.
The sections below retain the development checkpoints and their evidence.
[Patch 0177](instruction-limit.md) enforces instruction allocation limits
on Turso programs and passes the original instruction fixture. Differences
in lookaside allocation and generated plans, several diagnostic differences
and recorded native initialization failures remain open.

The C fixture wrapper now prints the failing operation's function and line,
storage error kind, and transaction identity when available. Strict C11 builds
and invalid-configuration checks pass against both captured engine libraries.
The success path and SQL expectations are unchanged. This improves evidence
for future failures; it does not resolve the saved initialization failures.
The preparation and application records are
`sql-fixture-failure-diagnostics-01.json` and
`sql-fixture-failure-diagnostics-applied-01.json`.

The owned initialization error now also includes its retained storage cause.
A public C API regression uses a backend that refuses scoped admission with a
specific transport message and transaction identity. It failed before the fix
with only `Database is busy`; afterwards all five C API unit tests and strict
owned lint pass. The test verifies one admission attempt, no automatic outcome
resolution, and ownership of the diagnostic after unregistering the backend.
The qualified patch was applied after the full corpus's terminal source audit.
See `sql-initialization-diagnostics-01.json` and
`sql-initialization-diagnostics-applied-01.json`.

The archived BLOB-binding initialization history contains a durable Abort for
transaction `0:0:808980203029960472:1`. Both repeated resolutions of a copied
history return Abort. Its WAL records were decoded without opening the original
database and checked against their CRC32C values. The original storage message
was not retained by the old constructor, so the exact reason for that abort
remains unknown. `sql-bind-blob64-journal-inspection-01.json` and
`sql-bind-blob64-native-recovery-01.json` preserve this evidence. A later passing
run does not replace the original failed result.

The reference is the pinned SQLite 3.50.4 library. Its twelve limit categories
are the contract for this checkpoint. SQLite's current
[category list](https://www.sqlite.org/c3ref/c_limit_attached.html) includes
newer categories, so the probes use the pinned header and library.
The [API contract](https://www.sqlite.org/c3ref/limit.html) requires returning the
previous value, leaving a limit unchanged for negative input, and clamping
increases to its compile-time bound.

## Current evidence

The first baseline aborts in all twelve probe groups. The expanded baseline
adds a SQL-length case after schema initialization and enables Turso's
experimental features for ATTACH. It retains the original failures.

The SQL-length checkpoint builds and matches ten reference groups:

- Limit defaults, changes, bounds, invalid categories, connection isolation and
  preservation of prior diagnostics.
- Column counts in SELECT, wildcard expansion, VALUES, CREATE TABLE, CREATE
  INDEX, ORDER BY, GROUP BY, UPDATE and ALTER TABLE.
- Compound SELECT terms, including the zero setting and VALUES distinction.
- Numbered, anonymous, named and mixed bind variables.
- Function argument counts, including functions compiled as control flow.
- LIKE/GLOB pattern byte lengths and the error before a NULL text operand.
- Trigger depth, statement rollback and a subsequent successful write.
- Attachment count, continued use of an existing attachment after lowering
  the limit, and detach.
- SQL text length on cold and initialized connections.

The SQL-length checks also match 68 boundary observations and 16 saved-schema
observations. They cover token boundaries, explicit buffer lengths, first
statement tails, cold schema initialization, cached definitions, a peer's schema
change, repeated refusal, and recovery after raising the limit. A reduced
SQL-length limit prevents adoption of a changed schema cache that another
connection parsed with a higher limit.

The same C consumer compiles against both the pinned SQLite header and the
draft's public header. All 45 parser unit tests, the PostgreSQL frontend check,
and strict C binding Clippy pass. The fifth draft also passes 1,884 core tests,
184 logical-storage models, 48 BLOB tests, the raw-text regression, 18 binding
tests, six provider tests, and strict provider Clippy. The core suite retains
nine existing ignores. Core Clippy has the same 104 errors and one warning as
the baseline; this is not a strict core Clippy pass.

Both Mako engines match the 237 selected observations across the first native
run and one unchanged diagnostic rerun. RocksDB passes in the first run.
Masstree's trigger case fails during catalog initialization, before any SQL-limit
observations, because participant completion times out after a saved Commit.
The copied history resolves to Commit twice with the original participant
endpoints. The unchanged trigger rerun then matches all eight observations.
The initial failed run and history remain retained; recovery and a passing
rerun do not explain the timeout.

## Remaining enforcement

Instruction budget and value/record length still differ in the original probe
groups. The expression group now matches, but the wider expression tests retain
failures. Accepting a setting does not qualify its enforcement.

The expression draft separates SQLite's semantic expression height from the
parser's existing stack guard. It calculates heights with an explicit work
stack, preserves construction-time error tails, and checks nested query
resolution. Planning checks cover used CTEs, recursive CTEs and cached views.
PostgreSQL overrides this SQLite policy. Unused CTEs retain parse-time checks
without incurring resolution checks.

All 630 expression, query and basic-schema observations in the first boundary
set match SQLite. The extended set now matches all 1,170 observations,
including the deterministic-function singleton IN case.

Stored-view expansion now preserves SQLite's distinction between reduced
expression leaves and their parents. SQLite clears a token-only leaf's height
when it expands a stored view, but retains nonleaf heights. CTE definitions keep
their ordinary heights because SQLite copies them without that reduction.
The separate view suite matches 1,444 of 1,452 observations, including all 484
view-creation observations. Eight window-query observations still differ.

Actual catalog changes now check the depths of the internal SQL that SQLite
compiles for them. The check runs when the compiler emits catalog changes, so
an existing-object IF NOT EXISTS no-op bypasses it. All nine earlier basic
schema failures are fixed. The broader DDL suite matches 504 of 528
observations. The remaining differences are error-tail positions: 22 for
creating an already existing table and two for WITHOUT ROWID at limit zero.

The standalone frontend matches all 1,620 function observations. Singleton IN
expressions retain the parser's unary-plus choice in AST metadata. Parsing consults the
connection's function registrations, including builtin overrides, deterministic
functions and statement-stable SQLite functions. Stored views retain that choice
when function flags later change. The separate flag-change suite passes all
198 observations, and the primed two-connection suite passes all 396.
The first native application schema load now uses its connection's context.
The cold peer suite still has nine differences in 396 observations. They involve
schema-load error codes and diagnostics under expression limits zero through
four. Passing the primed cases does not qualify cold schema loading.

Native Mako testing exposed a separate schema-refresh failure. After a peer
changed an unrelated table, a low expression limit caused Mako to retry schema
lookup and reparse cached views with new function flags. Both engines retained
three prepare differences in each peer mode. The logical retry path treated all
planning errors as reasons to refresh. It now returns the expression-limit
error without reloading the schema.

Before that fix, both engines passed 33 of 35 selected checks and 4,017 complete
C observations. The two peer modes failed on each engine. After the fix, both
engines pass all 12 focused checks and 470 observations, covering those peer
modes, failed-schema retries and savepoints. Production/fixture builds and strict
owned SQL/C API Clippy pass for both engines. The broad failed run remains
recorded as failed; its four histories and comparison logs are retained.
The other broad cases were not repeated after this narrow retry change.

Row-value IN lists now include the depth of SQLite's internal VALUES query.
SQLite gives the row wrapper a fixed height and checks its fields as the parser
constructs them. All 816 cached-view observations pass. The wider row-value
suite initially matched 4,074 of 4,284 observations. Parser-time row-width
validation removes 90 differences. Rejecting parameters in CREATE VIEW removes
another 30. It now matches 4,194 of 4,284 observations. The remaining 90 comprise
14 explicit multi-row VALUES cases and 76 enclosing queries over stored views.

SQLite validates IN row widths while reducing the expression. Moving that check
into the parser fixes the error, consumed-input position and rejection of
malformed view definitions. Two new SQL tests fail against the archived frontend
and pass with the change. All 29 tests in the row-value error file pass. A wider
810-observation probe matches 800; ten scalar-subquery LHS diagnostics remain.

Variable-number and count limits now apply while parsing. This catches parameters
in unused CTEs and expressions that simplify away, such as ? IN (). CREATE VIEW
rejects parameters before checking names or IF NOT EXISTS. At the final token,
SQLite can replace a reduction error with the view-parameter error, or with
incomplete input if parentheses remain open at EOF. The new differential cases
cover that ordering, comments, quoted parentheses and invalid numeric markers.
All 550 new observations match. Five new view SQL tests, all 46 parser tests,
PostgreSQL compilation and strict AST/parser/C-binding Clippy pass. A separate
regression demonstrates that an unlimited parser setting could overflow the
parameter index; clamping to the parser's existing allocation bound fixes it.

A broader parser Clippy invocation also found an unfulfilled
`clippy::large_stack_frames` expectation in an existing test. It fails with the
pre-change parser too.
The strict library invocation passes; the all-target failure remains recorded.

Both native backends pass all 10 focused checks and 2,006 C observations. The
inventory contains 231 fixture modes and the manifest check. This run covers the
four new modes, existing variable limits, expression-depth/schema boundaries and
cached row-value views. Production and fixture builds and strict owned SQL/C API
Clippy pass for both engines. No native failures occurred in this run.

The earlier implemented runtime, SQL-length and reprepare cases also pass against
the current standalone library, together with all 1,620 function observations,
198 flag-change observations and 396 primed peer observations. The nine groups
with known remaining failures retain their recorded differences. The same source
passes 1,884 core tests with nine existing ignores, all 17 stack-depth regressions,
184 logical-storage tests and all 24,215 frontend SQL cases with 873 existing
skips. Core Clippy retains 104 errors and one warning, with no new or removed
diagnostics. This is not a strict core lint pass or a full Mako corpus pass.
Checkpoint 07 archives the complete draft and provider files.

The new function consumers exposed missing public context/value typedefs,
SQLITE_DETERMINISTIC, and the correct create_function_v2 callback declarations.
The header now provides them. The original C consumer compiles and runs with
the corrected header. Its first isolated run failed because the fixture's
relative testing directory was missing; the corrected layout passes without
changing the consumer or library.

The function/row-value source passes 1,884 core tests, all 17 stack-depth
regressions, 184 logical-storage tests, 45 parser tests, the PostgreSQL frontend
check and strict C binding Clippy. Core retains nine ignored tests. Strict
AST/parser Clippy first rejected the callback field's type complexity; a private
alias for the identical borrowed callback type fixes that lint. Native fixture
compilation also required explicit returns in three C tests whose main function
the runner renames. Both failures and their exact source changes are retained.

After the logical retry fix, all 184 logical-storage tests and strict AST/parser
Clippy pass again. The corpus build then exposed a Rust API regression: the new
borrowed callback made Parser lose Send, breaking an async consumer. Requiring
Sync on that callback preserves Parser's Send/Sync properties. A new scoped
thread test fails before the fix and passes afterward. All 45 parser tests, the
PostgreSQL check and strict AST/parser/C-binding Clippy pass with the new bound.
Both native production libraries also build, and strict owned SQL/C API Clippy
passes for both engines.

The checkpoint source passes all 24,208 frontend SQL cases with 873 existing
skips. Core Clippy retains its baseline of 104 errors and one warning; it is not
a strict pass. Core and stack results precede the retry fix. The native runtime
and logical-model checks precede the later Sync-only declaration changes. The
full corpus, thread test, native builds and diagnostic audit use the checkpoint
source. Every source transition is recorded. The full Mako corpus remains a
separate open gate.

The broader window probe retains 97 differences across 832 observations. It
covers direct queries, FROM subqueries, views and enclosing expressions.
Multiple windows and scalar subqueries also expose differences, including a
non-depth error for a scalar subquery in a window-function argument. These
results require work beyond adding a constant offset to view depths.

Default-limit probes accept 43 nested scalar subqueries and reject 44 in both
SQLite and the draft. Depths 98 and 99 also return the same error and tail.
Depths 100, 999 and 1,000 still hit Turso's earlier stack guard, which changes
the diagnostic and consumed-input position. The default-limit probe therefore
does not pass as a whole.

The previous native checkpoint passes all 27 selected RocksDB checks and
1,383 C observations.
Masstree passes 25 checks and 1,365 observations, but the column-limit case
fails before any SQL observations. Catalog initialization saves Commit and then
times out completing participant 1. The failed native run and all 52 history
files are retained. The copied history resolves Commit twice, and the unchanged
column case passes all 13 observations on a fresh cluster. This does not explain
the timeout or turn the original native run into a pass. A separate schema
reprepare case fails after two observations when a RocksDB WAL append runs out
of disk space. Its 53-file history is retained. After clearing obsolete compiler
caches, the unchanged fresh case passes all five observations. Resolution on
the copied failed history returns UnknownCommit because transaction registration
is unavailable. The original transaction outcome remains unresolved.

That previous checkpoint passes production and fixture builds and strict owned
SQL/C-API Clippy for both engines. Its frontend corpus passes all 24,208 cases
with 873 existing skips. The same frozen source passes 1,884 core tests, all 17
stack-depth regressions, 184 logical-storage models, 45 parser tests, the PostgreSQL check,
and strict AST/parser and C binding Clippy. Core retains nine existing ignored
tests and its unchanged Clippy baseline of 104 errors and one warning.

The earlier stack-suite result of 15 passes and one failure remains retained.
It expected 99 nested scalar subqueries to succeed, which pinned SQLite rejects.
The corrected success boundary of 43 and the added rejection tests at 44 and 99
now pass as part of the complete 17-test suite.

An additional reprepare probe found a SQL-length gap. The frontend trimmed SQL
before storing the program, so leading and trailing spaces stopped counting when
a schema change forced reprepare. The sixth draft preserves the original input
in all five preparation paths. All 20 saved-SQL and reprepare observations now
match SQLite. The new C consumer also exposed a missing public declaration for
the already exported `sqlite3_column_int`. The public header now includes it,
and the same consumer compiles and matches all 20 observations against that
header. Both engines pass the expanded 22-check native set, including 263 C
observations per engine and strict owned SQL/C-API Clippy. The full frontend
corpus passes 24,208 cases with 873 existing skips. This is a frontend corpus
result; the full Mako corpus remains a separate open check.

Value limits must cover allocation, bindings, callback results, expressions and
encoded rows, with correct failure timing and cleanup.

The parser currently caps expression depth at 100 to protect the recursive
translator's stack. SQLite's default is 1,000. Raising that cap requires stack
safety work and boundary tests. The existing `stacker` feature measures stack
usage; enabling it alone does not grow the parser or translator's stack.
The later [instruction budget](instruction-limit.md) applies SQLite's
ordinary heap growth thresholds to emitted Turso instructions. Total
compiler memory remains outside that bound.

Prepared statements, schema refresh, views/triggers, callback changes and
default-limit boundaries need additional cases before integration. No full
compatibility inventory entry is closed by this checkpoint.

The CAST/COLLATE checkpoint corrects two SQLite expression-height rules. COLLATE
retains a fixed height of one. CAST adds a level but does not immediately check
its own height during parsing. Its children still undergo construction checks.
The parser now retains completed expression roots for resolution, so a replaced
child height does not leak into the statement's maximum. FROM subqueries share
the enclosing scalar expression's resolution budget without increasing its
construction height. Both parser regressions fail before the respective fixes.

The expanded C probe matches 1,786 of 1,820 observations. Direct queries, FROM,
CREATE VIEW and cached views match all 364 observations each. Enclosing queries
over stored views retain 34 differences. The separate VALUES probe improves
from 70 to 46 differences across 1,417 observations; all its cached-view and WITH
cases now match. The earlier 550 parameter observations still pass, as do the
implemented limits, SQL-length, reprepare, function and primed-peer checks. The
broader row-value and arity probes retain their previous 90 and ten differences.

Both native engines pass 14 selected checks and 3,462 observations per engine,
including the four matching CAST/COLLATE modes. Production, fixture and test
builds and strict owned SQL/C API Clippy pass. The fixture inventory has 237 tests,
comprising 236 modes across 41 suites and one manifest check. The enclosing-view
mode stays registered as an open compatibility failure.

All 48 parser tests, PostgreSQL compilation and strict AST/parser/C-binding
Clippy pass. The final source also passes 1,884 core tests with nine existing
ignores, 17 stack tests, 184 logical models and all 24,215 frontend SQL cases
with 873 existing skips. Core Clippy retains 104 errors and one warning, with
no added or removed diagnostics. This is not a strict core Clippy pass.
The focused build precedes a formatting-only reflow of two parser lines;
`sql-cast-collate-format-01.json` verifies that exact delta. Native, core,
stack, model and corpus qualification use the final formatted source.

The VALUES draft retains SQLite's parse-time coroutine ranges, including
first-row affinity, WITH/schema context and function-registration flags. Its
qualified results are retained in checkpoint09.

Checkpoint10 preserves the original enclosing expression's resolution height
before name binding, WHERE/HAVING splitting and LIMIT/OFFSET processing. Nested
queries inherit that budget through stored-view expansion. A scope guard
restores the caller's budget on success and error. Aliases retain the budget of
the expression they copy. Shared GROUP BY/result subqueries are checked against
the largest original budget among their uses, and RETURNING is annotated before
its subqueries are planned. The metadata does not change AST equality or its
serialized form.

The new Rust regression fails before the change. An expanded comparison drops
from 488 differences to zero across 5,330 observations. Its intermediate run
retains 21 GROUP BY/RETURNING differences, which the follow-up fix clears.
All 1,820 CAST/COLLATE, 4,284 row-value, 2,327 VALUES-segment and 1,027 raw VALUES
observations also match SQLite. This closes the previous 34 CAST/COLLATE and
76 row-value enclosing-view differences. The standalone runtime survey retains
five known failing groups: instruction count (4), value length (7), cold and
primed window views (4 each), and DDL diagnostics (24). Earlier implemented
runtime-limit, SQL-length, reprepare and function-registration checks pass.

Both native engines pass 17 selected checks and 12,064 observations each,
production/fixture/test builds and strict owned SQL/C API Clippy. The inventory
contains 253 tests: 252 modes across 46 suites and one manifest check.
The production source passes 50 parser tests, PostgreSQL compilation, 1,884 core
tests with nine existing ignores, 18 stack tests, 184 logical models, fuzzer
compilation and strict AST/parser/C-binding library Clippy.

The simulator build initially fails at two older callers of the fallible text
API. That failed record is retained. A separate two-file tooling repair
propagates decoding errors for schema names and integrity-check messages. Its
build across all targets, five property tests and two execution tests pass.
The final source passes 24,215 frontend SQL cases with 873 existing skips.
Core Clippy retains its existing
104 errors and one warning, with no diagnostic changes; this is not a strict
core Clippy pass.

The next window probe retains 92 differences across 832 observations. SQLite
adds a parent SELECT's expression height when emitting a FROM subquery, and its
window rewrite creates additional FROM queries. A separate six-case SQL
regression shows that window arguments reject scalar subqueries. SQLite 3.50.4
returns the expected rows in all six. Other open work includes 13 VALUES
syntax differences, ten scalar-row-arity diagnostics, cold-schema contexts,
the stack guard, instruction/value enforcement and the full Mako compatibility
and recovery gates. This checkpoint does not complete SQLite support.

Checkpoint 11 plans scalar subqueries in window arguments before validating their
column counts. A shared scalar check distinguishes a multi-column subquery from
an invalid row expression. Row comparisons retain their width checks. The tests
cover correlated inputs, first-row and empty-query behavior, FILTER, navigation
functions, multiple windows, JSON subtypes and scalar-width diagnostics.

The C comparison then exposed a separate result-column bug. A window rewrite
could replace an expression with an unnamed internal column. An outer `SELECT *`
or view omitted that result. `ResultSetColumn` now falls back to the original
expression name. The first fix used aliases and passed the SQL corpus, but a
C probe caught three regressions with both naming pragmas off. That attempt and
its failures are retained. The final fallback preserves all result columns and
all ten checks with `full_column_names` off.

The final production source passes 68 focused SQL tests and all 24,283 frontend
SQL cases with 873 existing skips. All 89 C observations match SQLite: 62 direct
queries, 17 stored-view queries and ten naming-option cases. Both native engines
pass ten selected checks with 6,049 observations each. Production, fixture and
test builds and strict owned SQL/C API Clippy also pass. The inventory has 256 tests:
255 modes across 47 suites and one manifest check. No new native failures occur.
The final source also passes 26 statement-metadata tests, PostgreSQL compilation
and strict C binding Clippy. Core's 104 errors and one warning are unchanged;
this is not a strict core lint pass. The argument-planning change passed 1,884
core and 18 stack tests on the earlier naming prototype. Those records are
retained separately and are not reported as final-source runs.

Diff checking found one extra trailing newline in a SQL test. After qualification,
that byte is removed, all 39 cases in the file pass again, and diff checking
passes. Production sources and the C fixtures remain identical to the qualified
versions. The archive records both source identities and this test-only delta.

The runtime survey retains the same five failing groups: instruction count (4),
value length (7), cold and primed window views (4 each), and DDL diagnostics (24).
The broader window-depth probe now has 66 differences in 832 observations,
down from 92 before scalar arguments worked. Ten of 810 IN-list arity diagnostics
still differ. Seven of 20 window-name observations differ with `full_column_names`
on; all seven were failing cases before this change. The latest mainline fetch
finds `origin/mako-dev` already included. Checkpoint 11 remains an unfinished draft
and does not close the full Mako compatibility or recovery gates.

Checkpoint 12 makes internal window sources transparent to result-column name
lookup. The planner marks its generated FROM sources, and naming follows those
sources until it reaches an expression or a user-written table, view or derived
table. It does not infer this from generated-name prefixes. A real table named
`window_subquery_0` is included in the regression. The same lookup handles rowid
aliases and parenthesized column references. Row execution and origin metadata
continue to use their existing paths.

Three new Rust tests fail before the change. They cover 68 name observations
from SQLite 3.50.4, including both naming flags, aliases, multiple windows,
views, CTEs, compound queries and derived tables. All 29 metadata tests pass on
the final production source, as do PostgreSQL compilation and strict C binding
Clippy. The only subsequent frontend edit extends the permanent C fixture.
All 157 standalone C observations match SQLite: 62 direct, 17 view and 78 naming
cases. The full frontend corpus passes 24,283 cases with 873 existing skips.
Core lint diagnostics remain at the existing 104 errors and one warning. This
is not a strict core lint pass.

Both native engines pass ten selected checks and 6,117 C observations each,
production/fixture/test builds and strict owned SQL/C API Clippy. The first
native attempt built the RocksDB library but stopped during fixture setup:
the catalog still expected ten naming observations after the fixture grew to
78. The failed record remains available. Updating that count lets the full
qualification pass on both engines.

The original naming probe improves from seven differences to one in 20
observations. The remaining case is unnamed derived-table numbering, which
requires the SQLite SELECT identity. Turso currently uses a FROM-table index. The expanded
72-observation probe improves from 29 differences to five: the numbering case
and four scalar-subquery declared-type cases. A separate probe confirms that
unnamed SELECT and VALUES naming also needs work outside window queries.
Other runtime-limit failures retain their checkpoint 11 measurements and are
not remeasured by this metadata change. Mainline is already included at the
latest fetch. Checkpoint 12 archives the full draft and provider files; the
runtime-limit patch and broader compatibility and recovery gates remain open.

Checkpoint 13 retains the source column of a scalar subquery when its plan is
emitted. The retained reference names a leaf table and column, so it does not
keep the subquery plan alive. UPDATE RETURNING carries this metadata through
both its read scope and its optional write-set scope. Repreparing after a
schema change refreshes the declared type and source metadata.

Recursive CTE inputs need deferred type resolution. SQLite reports their table
and column names with a NULL database name. Their declared types combine the
initial and recursive SELECT arms in column order. The planner fills a shared
type cell after those arms are planned. Scalar subqueries keep a reference to
that cell, including through nested scalar queries. The temporary affinities
used to derive reported types do not change the queue's execution affinities.
`ColumnOrigin.database` is now optional to represent the absent database name.

The initial Rust regressions fail before the change. In the expanded standalone
fixture, 45 of 54 metadata observations and all three schema-reprepare
observations differ from SQLite before the fix. Two further probes reproduce four mixed-type
recursive cases and 112 recursive combinations. The permanent fixture includes
all of these cases, with controls for computed expressions and queries without
rows. All 173 scalar-origin observations now match SQLite. All 157 window
metadata controls still match. The broader 72-observation window probe now has
one difference, for the generated name of an unnamed derived table.

The same source passes all 35 Rust metadata tests, 18 stack tests, PostgreSQL
compilation and strict C binding Clippy. The full frontend SQL corpus passes
24,283 cases with 873 existing skips. Core Clippy still reports the existing
104 errors and one warning, with no new or removed diagnostics. Both native
engines pass twelve selected checks and 6,290 comparisons each, production and
test builds, and strict owned SQL/C API Clippy. The catalog registers 257 fixture
modes in 48 suites, plus its manifest coverage test. No native histories fail
in this checkpoint.

Intermediate records retain an ATTACH setup failure, the first implementation's
UPDATE RETURNING failure, and two subsequent compile failures. The setup enables
the existing experimental ATTACH switch, the implementation preserves the
RETURNING scope, and the final source fixes the conversion and lifetime errors.
Mainline is already included after fetch 17. Checkpoint 13 archives the frontend
patch, provider changes and evidence. Other runtime-limit measurements carry
forward from checkpoint 11. Runtime integration and the remaining compatibility
and recovery gates stay open.

## Window code-generation prototype

The first window-depth prototype preserves expression heights through column
binding and window rewrites. It checks generated window inputs under the
preceding window layers and excludes an outer ORDER BY when the window already
supplies that order. The expanded baseline has 232 differences in 5,100 C
observations; the prototype retains 195, all in FROM, view and CTE parent
contexts. Raw-window and scalar controls match. A separate 170-observation
ordering regression now passes, along with all 35 metadata tests and 18 existing
stack tests. Seven permanent parent-context tests still fail.

The prototype also passes 173 scalar-origin C controls, PostgreSQL compilation,
strict AST and C binding library Clippy, and the full 24,283-case frontend SQL
corpus with 873 existing skips. Core's 105 baseline diagnostics are unchanged.
`sql-window-codegen-prototype-01.json` retains the source and remaining failures.
This is an incomplete prototype after checkpoint 13, with no new native Mako
qualification or integrated patch update. The next step is to retain per-query
root heights and account for SQLite's FROM-query flattening when applying parent
budgets.

The first local check exposed two additional regressions during qualification.
It counted a redundant outer ORDER BY, and it changed the error priority when
both the planner nesting guard and expression limit were exceeded. Both failing
runs are retained. The ordering cases now pass, and the original nesting guard
runs first again. Intermediate registration and compile failures, including a
zero-test run, remain recorded and do not count as passing coverage.

The combined stack/window run has 22 passing tests and seven expected
failures. Those seven are the same missing FROM/view/CTE parent-budget contexts
shown by the C comparison. Native fixture registration now includes 268 tests
across 49 suites and the manifest test, but this prototype has not passed that
native inventory. The previous native results still belong to checkpoint 13.

The first core lint comparison adds one warning for an eager optional-value
fallback. The final cleanup uses lazy closures around the same pure default
function. All eleven window tests run again after that cleanup, with four
passing and the same seven failures. Core lint returns to its unchanged
105-diagnostic baseline. The full corpus and C comparison use the source before
this two-expression lint cleanup; the archive records both source trees.

## Parent-query depth draft

The expanded parent baseline has 803 differences in 12,600 observations, and
all twenty new Rust regressions fail before the change. The draft retains
expression-root metadata before scalar and window rewrites, models simple
SELECT and eligible UNION ALL flattening, and validates at the complete outer
query. It also preserves full window-definition copies from stored views and
keeps SQLite's generated-input ordering separate from Turso's physical column
deduplication.

All 35 metadata tests and 49 depth/stack tests now pass. The C comparison matches
5,100 original window observations, 12,600 parent observations and 173
scalar-origin controls. The 68 focused SQL regressions and full frontend corpus
pass, with 24,283 passing cases and 873 existing skips. PostgreSQL compilation
and strict AST/C binding library Clippy pass. The core lint comparison adds and
removes no diagnostics from its 105-message baseline; it is not a strict pass.

`sql-window-parent-qualified-01.json` records these checks against tree
`c3a8d1fffe9f541ef96b132802f169d74a1d613d`. The later tree
`35fa28f335dd88846c7a652631d2d64e8fb70141` adds explicit success returns to the
two C fixture entry points. The adapter renames `main`, so C's implicit return
rule no longer applies. Production Rust is unchanged. Native attempts 01 and
02 stop at fixture compilation and execute no native comparison cases. Attempt
03 passes 42 selected checks and 23,990 C observations on each engine, plus
strict owned SQL/C API Clippy. The catalog has 288 registered tests across
50 suites, including the manifest test. `sql-window-codegen-prototype-02.json`
archives the complete patch, provider changes and evidence.

The separate `sql-window-depth-edges-01.json` probe retains 65 differences in
2,520 observations across 24 queries and five contexts. They include named
window scalars, correlated scalar projections, subtype argument deduplication,
combined join predicates, implicit scalar LIMIT and compound LIMIT/ORDER BY
and predicate pushdown. `sql-window-depth-trace-05.json` records the corresponding
SQLite resolution and generation heights. These remain open work; the passing
parent matrix does not close the window-depth requirement or runtime API
integration.

The named-window probe `sql-window-named-depth-01.json` finds 97 differences in
1,995 depth observations. The callback probe `sql-window-scalar-sharing-04.json`
finds 15 differences in 19 cases. In two cases, combining windows with scalar
subqueries in their sort keys changes returned rows. Other cases expose callback
evaluation order and alias-copy differences. The earlier probe 01 could not link
against the missing legacy `sqlite3_create_function` export; probes 02 through
04 use `sqlite3_create_function_v2`. The next fix prioritizes the wrong-result
cases. Mainline fetch 22 finds `ad12db5ee` already included.

## Scalar-window callback draft

The first callback matrix contains nineteen cases. Fifteen Rust tests fail
before the change, including two queries whose returned rows differ from
SQLite. The draft gives resolved window calls identities, separates windows
with scalar-subquery keys, preserves input evaluation order and moves window
output scalars to the output phase. Direct output aliases retain their selected
values for sorting while copied window calls still evaluate.

All nineteen Rust and C cases now pass. The same source passes 49 depth/stack
tests, 35 metadata tests, PostgreSQL compilation and strict AST Clippy. All
17,873 existing C controls match SQLite. The full frontend corpus passes 24,283
cases with 873 existing skips, including 2,496 window cases. The source tree is
`aebb73b723444ddf40b4c97b535989eead2a9e13`; the full patch and provider files are
saved in `sql-window-codegen-prototype-03.json`.

This remains an incomplete draft. Core audit 18 reports 107 diagnostics. Two
are introduced lint issues in window rewriting. One existing UPDATE diagnostic
has different source text because its function initializer gained metadata;
that diagnostic remains unresolved. The expanded callback probe 06 retains
eight differences in 37 cases. Eighteen additional Rust tests are registered
for aliases inside expressions, parentheses and COLLATE wrappers, computed
projection aliases, correlated keys and empty inputs, with passing controls.
The expanded Rust baseline passes 29 cases and fails the same eight. A later
cleanup reuses the ORDER BY and UPDATE expression boxes and makes terminal
rewriting borrow an aggregate slice. Audit 19 introduces no diagnostics and
removes the existing UPDATE diagnostic, leaving 104 baseline diagnostics.
It is still not a strict core Clippy pass. The full-corpus result above applies
to the archived source before this cleanup.

The fourth prototype fixes direct output alias classification. It distinguishes
`ORDER BY s` from `ORDER BY s + 0`, retains parentheses and COLLATE wrappers,
and handles aliases of computed projections. Those changes fix five of the
eight failures. Projection and sort-key scalar subqueries now run after a row
passes WHERE. That fixes the two empty-window cases and three additional
ordinary SELECT controls. The expanded 45-case Rust and C suites each pass 44
cases. The remaining correlated sort calls the callback six times instead of
SQLite's twelve.

The exact production tree `a23499fb53e795a28bab7a87d85cd9f655d53e0b` passes all
49 depth/stack tests, 35 metadata tests, 2,496 window SQL cases and 17,873 existing
C controls. PostgreSQL compilation and strict AST Clippy pass. The full frontend
corpus passes 24,283 cases with 873 existing skips. Core audit 20 introduces no
diagnostics and retains the 104 baseline diagnostics. The full draft and provider
files are saved in `sql-window-codegen-prototype-04.json`.

The next 17-case probe retains ten differences. One repeats the known correlated
sort failure; the others cover correlated aliases, nested scalar queries, local
table scopes, aggregates and EXISTS. Three cases return wrong rows. The alias
controls pass, including multiple windows in a selected expression and
likely/unlikely/likelihood wrappers. Sixteen distinct queries are registered
as additional Rust and C regressions, bringing the fixture to 61 cases. The
expanded Rust baseline passes 51 cases and fails ten. The next rewrite must
retain scalar queries in the window layer that uses them
and project only their correlated outer columns through generated inputs.

Named-depth probe 02 retains 30 differences in 1,995 observations, down from
97. Both parent modes now match. Depth-edge probe 02 still retains 65 differences
in 2,520 observations. No native Mako run qualifies this new source; the prior
native results apply to prototype 02. Mainline fetch 24 again finds `ad12db5ee`
already included. Runtime API integration and full SQLite compatibility remain
open.

The fifth prototype binds scalar queries before moving their outer tables,
then projects only the correlated columns through the generated window inputs.
It updates nested scopes, preserves local table shadowing and leaves scalar
queries in the layer that uses their results. All 61 earlier callback cases
pass after this change. Two new callback cases and nine SQL operand/aggregate
cases expose separate IN-operand, output-alias and aggregate-ownership failures.
Their corrected run passes all 63 callback and nine SQL cases. PostgreSQL
explicitly reports unsupported window-output aggregate relocation through the
dialect hook; the new test verifies SQLSTATE 0A000.

The broader window suite then finds two regressions in `memory.sqltest`.
Correlated scalar queries can refer to columns absent from SELECT and ORDER BY.
Those columns still came from the input coroutine, which could already be in
the next partition. Row output now saves the generated input columns whenever
correlated scalar plans need the buffered row. All 2,505 window SQL cases pass.
The two corresponding C cases fail against the archived pre-fix library and
pass in the final 74-case fixture. The window SQL reference documents these
correlations, IN operands and selected output aliases.

Tree `3a255c56a4fb9cbaa38c700b81154bdebbb2aa75` passes 49 depth/stack tests,
35 metadata tests, all 17,873 existing C comparisons and the full 24,292-case
frontend SQL corpus with 873 existing skips. The focused Rust and PostgreSQL
runs precede only the final C-fixture and documentation edits; the qualification
record verifies those exact differences. Core audit 21 caught a displaced
`too_many_arguments` attribute; the original helper's lint and stack-tracing
attributes are restored. Audit 22 has no introduced diagnostics and retains
104 baseline diagnostics. It is not a strict core Clippy pass.

`sql-window-codegen-prototype-05.json` preserves the final draft, provider
files and evidence identities. The separate
`sql-window-codegen-prototype-05-native.json` closes its pending native gate:
both engines pass 43 checks and 24,064 observations, plus strict owned SQL/C API
Clippy. The final source and provider hashes match the frozen input records.
The broader runtime-limit categories remain registered and incomplete.

Named-depth probe 03 retains 30 differences in 1,995 observations, and depth-edge
probe 03 retains 65 in 2,520. Expanded named-depth probe 04 adds unused-column and
output-alias cases, finding 138 differences in 2,730 observations on qualified04.
The unused-window probe retains nine differences in 78 observations. A combined
21-case SQL regression file passes 15 and fails six on that same archived source.
It exposes eager binding of unused keys and incorrect error priority when a
function argument, function name or window reference is invalid.

An isolated PostgreSQL 16.15 oracle confirms that PostgreSQL rejects invalid
unused window expressions. Its private server is stopped after the checks.
SQLite accepts those unused expressions, while still validating window chaining.
The correction must therefore use a dialect policy. PostgreSQL also accepts
outer aggregates in scalar window outputs, confirming the need for the current
explicit 0A000 fallback until that execution path is supported.
Mainline fetch 27 finds `ad12db5ee` already included. Runtime API integration and
complete compatibility remain open.

The sixth prototype defers named-window expression binding until a function
uses the definition. A dialect policy retains PostgreSQL's eager binding.
SQLite parser checks still bound the constructed expressions, while unused
window definitions no longer consume a name-resolution depth budget. Function
arguments and names now take precedence over invalid window keys as SQLite does.

ORDER BY aliases retain the original expression heights. The depth calculation
also retains a selected window call when Turso evaluates its copied alias in a
different layer. The full corpus exposed two filtered ordered-set aggregate
regressions; restricting the early unknown-function check to calls with OVER
restores those aggregates. Tests also exposed an assertion on duplicate generated sort
keys. Alias-height preservation now applies only to the original query's ORDER
BY, and three new regressions cover duplicate partition and ordering keys.

Tree `f3a67359eca084d1cc6269e5154a7dd8ad94ffbf` passes all 54 depth/stack tests,
35 metadata tests, 63 callback tests, two PostgreSQL controls and 2,535 window
SQL cases. All 20,677 C observations match SQLite, including the 2,730 named-depth
observations that previously retained 138 differences. The full frontend corpus
passes 24,322 cases with 873 existing skips. Core audit 24 introduces no
diagnostics and retains 104 baseline diagnostics; strict core Clippy is open.
`sql-window-codegen-prototype-06.json` preserves the complete draft and provider
files. Native qualification passes on both Mako engines. Each engine passes
48 selected checks and 26,794 observations, plus strict owned SQL/C API Clippy.
`sql-window-codegen-prototype-06-native.json` ties those results to the archived
frontend and provider identities. This closes this prototype's selected gate;
complete SQLite compatibility and the broader runtime limits remain open.

Named-window compatibility is still incomplete. A seven-case CTE/table probe
passes three SQL tests and fails four. SQLite expands table references in unused
window subqueries while deferring their column and function binding. The draft
validates three CTE expression cases too early and misses one direct table lookup.
An expanded 26-case oracle and SQL probe retains 12 differences covering stars,
USING joins, indexes, table calls, stored views and CTE validation. SQLite resolves
stored view expressions while loading their columns. A further 17-case scope
probe passes seven and fails ten before the next correction. It covers nested
CTEs, shadowing, recursion and source-error precedence. Unused frame-offset
subqueries are discarded as nonconstant expressions by SQLite, so expansion
must preserve that behavior.
The current frontend window reference needs that distinction when the next fix
lands. The separate depth-edge probe retains 59 differences in 2,520 observations.
Runtime API integration and the other compatibility/recovery gates remain open.
Mainline fetch 30 confirms `ad12db5ee` is already included.

## CTE scope and source expansion

The follow-up uses `/build/turso-cte-expansion-draft`, separate from the
native-qualified `/build/turso-limits-draft`. CTE references now retain their
lexical defining scope without building execution plans for visibility alone.
Planning a FROM reference resolves its body. Definition IDs distinguish a real
cycle from a nested WITH that reuses the same name.

Source expansion retains column shapes without binding ordinary expressions.
It checks table and index names, table-call syntax, stars, USING clauses, explicit
CTE column counts and recursive source structure. Stored views reuse the existing
eager planner. Named-window source expansion precedes expression binding.

The first reviewed tree, `fee11cc71769c1e9ed15868a04d180602d4a3451`, passes all
81 new SQL cases and 391 existing CTE cases. It also passes the 54 depth/stack,
35 metadata and 63 callback tests, both PostgreSQL controls and the full frontend
corpus of 24,403 cases with 873 existing skips. The next twelve boundary cases
pass three and fail nine, so this tree is not the final candidate.

The correction follows SQLite's clause and expression traversal order and
excludes discarded frame offsets from CTE cycle counting. A dialect policy
retains PostgreSQL's frame sources, confirmed against PostgreSQL 16.15. Raw
frame expressions remain available for parameter registration and parse-time
limit checks. All 93 new SQL cases and 391 existing CTE cases pass. The full
frontend suite passes 24,415 cases with 873 existing skips. Broader checks pass
54 depth/stack tests, 35 metadata tests, 63 callback tests and three PostgreSQL
controls. Those runs used tree `02f4bc1f240f495226091debf0cb1bda9a321a19`.

A private helper rename fixes the only introduced core Clippy diagnostic.
The retained original file, exact name substitutions and rustfmt output reproduce
tree `079d03524c2c4adfbed2bf83f8a5cfe6a337d8e2`. Its rebuilt C library matches
all 20,770 selected observations, including the 93 new source cases. Core Clippy
has 104 baseline diagnostics, with none introduced and one removed. The strict
core command still fails; it is not a strict lint pass.

The independent provider registers 300 fixture modes and the manifest check.
The first native attempt runs out of disk space while building a Mako sharding
archive, before executing tests. Removing regenerable compiler archives permits
an unchanged retry. Both engines then pass 55 selected checks and 26,887 complete
C observations each. Production and fixture builds and strict owned SQL/C API
Clippy also pass. All 118 native result rows pass and the final source, provider
and native input hashes match. The failed build remains retained.

`sql-source-expansion-checkpoint-01.json` archives the full runtime/source patch,
the source-expansion delta, provider files and qualification evidence for tree
`079d03524c2c4adfbed2bf83f8a5cfe6a337d8e2`. This is a scoped checkpoint;
remaining runtime, API and recovery contracts are open. The original qualified
frontend and provider remain unchanged. Neither runtime draft has entered the
root patch series. Mainline fetch 33 confirms `ad12db5ee` is already included.

## Value and record length work

The next implementation uses `/build/turso-value-limits-draft` while native
source-expansion tests retain their frozen source. A 34-case C probe has 29
initial differences. Giving each result a short alias removes result-name
limits from the measurement and leaves 25 differences. The first attempt to
compile that follow-up hits the same disk exhaustion before running queries;
the unchanged retry supplies the baseline.

The draft now checks connection limits for text literals, scalar results,
concatenation, blob allocation, encoded records and fetched column values.
Blob functions and record construction reject oversized allocations before
reserving their buffers. Other allocation paths still need earlier checks.
The first implementation reduces the alias-isolated probe to 13 differences;
record and column enforcement reduces it to seven. All 34 observations finish.
Further changes check `hex` and `quote` output allocation, retain a
`group_concat` length error until its value is requested, and leave an oversized
blob literal as NULL. A callback probe verifies that later row expressions still
run after aggregate accumulation overflows. A later callback error takes
precedence. The C API now preserves that error text without a Rust prefix.

The aggregate changes pass all seven added callback observations, including
window rows, call counts and diagnostics. All 31 executor unit tests, 2,620
window cases and 75 ordered-set cases pass before the formatter changes below.

A wider 28-case printf probe exposes eleven differences. It includes field
width, precision, multibyte characters, quoting, ignored conversions and results
built from several pieces. Instrumenting the pinned SQLite source preserves all
28 reference results and reveals checks on buffer growth and temporary buffers.
For a 32-byte connection limit, a small first append obtains a 128-byte allocation;
a subsequent append can fit that buffer even when a single append would fail.
A large precision can also fail temporary allocation before trailing zeroes are
removed.

The formatter now checks each buffer growth and conversion scratch size before
allocation. Space padding, literal runs and repeated characters retain SQLite's
append order. SQL formatting uses the pinned build's default 128/1200-byte
lookaside classes; C formatting uses a separate heap policy. Configurable
lookaside, pool exhaustion and platform heap rounding remain unqualified.

A 146-case comparison across ten length limits initially has 101 differences.
The accumulator changes leave ten, all caused by the previous precision or
width caps. A separate ten-case probe exposes seven field-parsing differences.
The follow-up removes those caps, parses decimal fields with SQLite's 32-bit
wrap behavior, and treats the minimum signed star precision as unspecified.
All 225 observations in the five focused C suites now match SQLite. All 176
existing raw C formatting observations also match. The final tree is
`a6c72483fe3a6c16bbfb79e3179ac2d3069c3f94`, with 13 changed files relative to
the frozen source-expansion tree. It passes all 40 formatter unit tests and
308 SQL cases. The new SQL file fails all 13 intended cases on the earlier
binary, then passes after the fixes. Strict C binding lint passes. Core Clippy
introduces no diagnostics and retains 104 baseline findings; it is not a strict
pass. Five introduced diagnostics and an extra blank line at EOF were corrected
before the final qualification.

The lifecycle probe changes a prepared statement's length bound between
executions. Its first attempt requests eight bytes, which SQLite clamps to its
minimum of 30. The corrected 48-observation probe uses 64-byte literals with
bounds of 256 and 32 and initially exposes 21 differences. A separate
34-observation suite checks independent statements, schema and function changes,
multiple trigger calls, nested triggers and recursive triggers.

The draft now records the first successful literal initialization per statement
and its subprogram graph. Reset retains that state; reprepare replaces it.
Shared immutable bytecode does not share this initialization between separately
prepared statements. Weak program identities prevent address reuse without
retaining retired programs. C step, automatic reset, explicit reset and binding
operations now preserve or clear diagnostics at their respective SQLite
boundaries. All 34 additional diagnostic histories match.

Two remaining retry-message differences exposed a compilation-stage failure.
SQLite formats trigger trace labels using a 70-byte initial buffer. Larger
labels check the connection length bound, including their terminating byte.
The parser now retains command source ranges, including comments and internal
whitespace. The compiler checks their byte lengths and the unquoted trigger
name. PostgreSQL overrides this SQLite limit policy. A 550-case boundary suite
covers spaces, tabs, comments, multibyte text and semicolons inside strings.

Another 440 cases cover quoted trigger names, false WHEN clauses and error
order. SQLite continues formatting labels after a SQL compilation error. A
later oversized label changes the result code to SQLITE_TOOBIG while retaining
the first diagnostic. The draft preserves that distinction and reports command
rewrite errors in compilation order. Successful reprepare publishes an event
before execution resumes. C API admission consumes the event before callbacks
can read or replace connection diagnostics. The event shares no C handle or
statement-list ownership with the VM. All 28 callback-time diagnostic cases
match, including errors raised by a callback after successful reprepare.

The final focused comparison matches all 1,134 lifecycle/trigger observations.
All 225 prior value/formatting observations and 128 existing binding, callback
and aggregate-abort controls still match. The basic C assertion program also
passes, with 12 printed success lines. It permits some unsupported registration
results and does not qualify those APIs. Two control setup failures remain in
the records: a missing standalone compile flag and a missing test database
directory. Corrected runs preserve the original fixtures.

Three existing trigger assertions expected an extra space before an INSERT
column list. The same rename operations against SQLite preserve the original
spacing, matching the implementation. The expectations now require that
SQLite text; the first six failing test results remain retained.

The reviewed source tree is `c68779a7af961e5e2ed8f4f8af9e07224b5e2004`.
It passes 289 Rust tests covering C bindings, triggers, statement reset,
callbacks, metadata and stack depth, plus 1,025 trigger/foreign-key SQL cases.
The PostgreSQL frontend check and strict C binding lint pass. Core Clippy has
no new diagnostics and retains 104 findings, so the strict core command still
fails. The native fixture wrapper supports 64 catalogs per process; the large
trigger matrices must be split into modes before Mako qualification.
Binding/result ownership beyond these histories, metadata allocation, checks
before column allocation, configurable lookaside and native qualification
remain open. Mainline fetch 35 confirms `ad12db5ee` is already included.


## Native trigger qualification and rollback investigation

The two large trigger fixtures now accept 99 smaller modes. Both SQLite and
the frozen frontend library reproduce their original 990 observations, and
partition checks prove that no observation is omitted or duplicated. This
changes only the two C fixtures. The committed frontend is
`bbbaadda1df9e2682d7c2dd2e27f9d3d6d12222d`, tree
`67217cc561dfff2fd7aa5f7da2af7889d17aaef5`.

The first native run stops after 71 completed result rows, including three
SIGSEGV failures. A debugger on a fresh cluster shows unbounded recursion in
Mako's `Sqlite::trigger_command_spans`. Its inherited default calls the internal
dialect, which is the same Mako dialect. The provider now delegates directly
to the SQLite parser. The three fixtures complete after that change. The
literal ownership fixture still has five diagnostic differences; the other
two pass. Four other selected native cases pass. An invalid `name_0_69`
selector runs zero tests and supplies no coverage.

A second literal probe includes `SQLITE_STMTSTATUS_REPREPARE`. Ten histories
have extra recompiles, with the five retry-message differences among them.
Restoring an unchanged logical schema bumps the prepare generation. That
unnecessary recompile clears the previous error and reinitializes literals.
Two new logical model tests fail before the correction. One records unnecessary
recompiles after rollback, savepoint rollback and a constraint error. The other
shows an initialized literal failing after an unrelated constraint error.
The first correction passes 185 tests but leaves the savepoint case failing.
The pinned SQLite reference confirms zero recompiles for all three histories.

Schema restore helpers now report whether an identity changed. Transaction and
savepoint rollback expire programs only when a main, temp or attached schema
changes. All 186 logical-storage tests pass, including schema rollback controls.
Another 158 transaction, lifecycle and reset tests pass. Core lint introduces
no findings and still fails strictly with 104 existing findings. Incidental
formatting of old logical tests is removed; the final file rerun also passes.
The source commit is `dfd91f37fcec13579459b86f552207ecaa6f7f04`, tree
`fc8b549d2a0110f8bb7446ef871b086011d74b1f`. The first checkpoint attempt lacks
Git author configuration; its failure is retained. The second uses the existing
repository identity and archives the full patch and provider delegation.

Native rerun 02 selects 284 cases per engine, checks the previous failures first,
and uses two fresh processes with disjoint port ranges for the remaining cases.
All 284 selected cases and strict owned lint now pass on each engine. Each
engine executes 283 C fixture modes with 29,148 observations, plus the manifest
coverage check. All 576 build, fixture, case and lint result rows pass, with
frozen source and native archive hashes verified. This qualifies the selected
value/literal/rollback checkpoint. Complete value-length support remains open.

Separately, 312 metadata-length observations expose 139 differences. The
original runtime length fixture retains three preparation-stage differences
caused by implicit result names. An independent checkout checks result names,
declared types and origins during preparation, including EXPLAIN and RETURNING.

## Metadata length and binding follow-up

The metadata checkout includes the data-rollback repair before qualification.
It checks new metadata before replacing a statement during reprepare. A failed
reprepare retains the old columns, bindings and reprepare counter. Raising the
limit permits a later retry. Existing prepared statements retain their metadata
when the limit alone changes. Discarded trigger SELECT outputs do not create
application metadata. PostgreSQL has a separate dialect policy.

The first C build fixes preparation bounds but leaves six EXPLAIN declared-type
differences. A dedicated probe exposes twelve such differences before the fix.
EXPLAIN and EXPLAIN QUERY PLAN now return NULL declared types while retaining
normalized type inspection. The origin probe adds attached database aliases,
declared types and UTF-8 byte boundaries. Its first two launcher failures are
retained separately from its 36 completed observations.

All 1,744 observations now match SQLite, including 375 new metadata observations,
the original ten length observations and the previous value/literal/trigger
controls. All 367 selected Rust tests pass, along with PostgreSQL compilation,
strict C binding lint and the full frontend corpus of 24,428 tests. The corpus
retains 873 existing skips. Core lint has no new findings and still fails with
104 existing findings. Correcting one inherited documentation sentence after
qualification leaves all production and fixture bytes unchanged.

The frontend commit is `e6234dcc7662d532d7ba91160e4d4d44ba156982`, tree
`9464611f71386fc61a63b5d72b5123e21d68f72c`. Full and incremental patches are
archived. An independent provider registers four new suites, for 68 suites and
412 modes. Its native checks will be combined with the binding correction below.
Metadata checks still allocate some strings before checking their length.

The next C binding probe has 48 differences among 198 observations. Text and
blob bindings must reject oversized input before copying it, release the prior
binding, and leave NULL after failure. Custom destructors run on the rejected
input, including NUL-terminated text. Lowering the limit after a successful bind
must cause execution to fail until the limit rises again. The initial 108-case
probe and expanded probe remain preserved before implementation.

The binding draft checks C input lengths before copying and VM parameter
lengths before cloning into registers. The first build catches a raw-pointer
autoref error. After that correction, nine diagnostic differences remain.
Failed binds now store the error code without a sticky custom message, so a
later successful row reports its standard diagnostic. All 1,942 observations
then match, and 128 existing C ownership/callback controls plus the basic C
assertion program pass. A formatting check leaves the owned helper unchanged;
the redundant fourth comparison is retained.

Twelve added destructor histories expose seven differences on the old library
and all match the binding draft. They cover a replaced input changing the
limit, a rejected input changing the limit and diagnostic, and re-binding from
the rejected input's destructor. The first fixture attempted re-binding during
finalization on the old library and aborted. The corrected fixture restricts
that action to the bind call; both versions and the original stderr are saved.

Broader Rust qualification passes 322 tests but fails two connection-hook
tests. Both failures reproduce on the unchanged metadata parent. Internal
schema reads share active-statement accounting and were also publishing an
application statement completion. The next correction limits that notification
to application roots while retaining transaction accounting. Its full combined
qualification is pending. Core audit 35 introduces no findings before this
hook correction and still fails strictly with 104 findings.

The corrected hook source passes all 324 selected Rust tests and PostgreSQL
compilation. Strict C binding lint then rejects the explicit chained borrow in
the new length helper. A named database reference satisfies both Rust's raw
pointer rule and Clippy. All 1,954 C observations and existing C controls pass
on that final library. Qualification 03 reruns the C binding tests and strict
lint, then passes all 24,428 frontend SQL tests with 873 existing skips. It
reuses the 306 core tests and PostgreSQL check from qualification 02 after
proving that only the C binding source changed. Core audit 36 retains 104
findings with no new findings; the same source proof links it to the final
C-only correction. No core lint warning is waived.

The hook correction is committed as `9fb45d0e33f84bb489a71888e0c4d6e323c67ec4`.
The binding commit is `dde7621fe56cd32a44fd04b499a2b24c7da20213`, tree
`e49ddc7082faeb818b0eaf94cdf62ba28dfbea36`. Full and incremental patches are
archived. Adding the binding paragraph to frontend documentation after
qualification leaves all production and fixture bytes unchanged. The new
provider has 70 suites, 414 modes and 415 registered native fixture tests.
Its combined metadata/binding continuation passes 291 selected native checks,
290 C fixture modes and 29,743 observations per engine. Strict owned lint also
passes. The audit verifies source, native archive, executable and log hashes.
The prepared metadata-only native run is superseded without being executed.

A separate 78-observation callback-result probe exposes 30 differences.
`sqlite3_result_error_toobig` has the wrong code, later result setters discard
callback errors, oversized error text differs, and accepted custom result
destructors run early. The independent result draft now uses a native Rust
scalar factory and stores callback error status separately from the output
value. Structured callback errors carry the code and message through core
without changing the extension ABI. Result setters check sizes before copying.
The draft fixes 20 of those 30 differences. Its formatted library completes
2,088 C observations with ten remaining differences, all in accepted-result
destructor timing. All 1,954 earlier controls still match. A separate set of
56 aggregate/window error histories exposes 36 differences on the previous
library and matches completely on this draft. The existing callback controls
also pass all 32 checks, with 128 observations and 12 basic-program assertions.
The draft passes 421 selected Rust tests, PostgreSQL compilation, strict
C binding lint and all 24,428 frontend SQL tests with 873 existing skips.
Core audit 37 has 104 baseline findings and no new findings; strict core lint
still fails. These results do not qualify full callback ownership.

The first Rust qualification attempt failed during compilation with ENOSPC;
it did not run integration tests. The native binding run stopped after 166
checks, retaining 162 passing checks and four failures. Two histories have
explicit disk-full initialization errors, one fails to open a SQL connection,
and one has a saved Commit with participant completion still pending. The
four histories have file inventories and hashes. Removing obsolete generated
Rust compiler caches preserves all sources, captured libraries and executables,
native C++ storage archives, logs and failed histories. Native continuation 02
verifies the original inputs and reuses the passing checks. All 590 continuation
result rows pass, including fresh executions of the four failed cases. Those
passes do not explain the earlier commit-completion timeout.

The [SQLite result API contract](https://www.sqlite.org/c3ref/result_blob.html)
ties destructor calls to result lifetime. A 648-history probe covers text,
negative-length text, BLOBs, replacements, multiple rows, expressions, sorting,
reset, finalization and destructor reentry. All histories differ on both the
previous library and the callback-error draft because accepted buffers are
released inside the result setter. A separate ownership draft now retains
buffers in the callback context until replacement or context destruction.
The context change fixes 444 histories, leaving 204 scalar differences and the
ten accepted-buffer differences in the length matrix. The earlier error and
length controls still match. VM result ownership remains open.

An additional 432-history aggregate probe includes ordinary results returned
by successful step/inverse callbacks. The pinned SQLite debug build rejects
those calls with its `pCtx->pOut->flags==MEM_Null` assertion. A first correction
that cleared the output afterward still fails SQLite's close-time lookaside
check. Those original histories remain diagnostic evidence. The corrected
56-case error fixture omits ordinary output in four successful step/inverse
controls, preserving every recorded SQL/API observation and passing both
release and debug SQLite. Ownership coverage now uses 216 valid final/value
histories. All 216 differ on the callback-error checkpoint; the context draft
fixes 156 and leaves 60 open. The 648 scalar histories also pass debug SQLite.
These fixture corrections do not waive valid ownership differences.

The callback-error checkpoint is `1bb2443082d27aa5a1617e0df01cd3b56a46a3fa`,
tree `ade8d33532e938f957266b90f56c4d4b2103ba4b`. The full and incremental patches
are archived. A source comparison proves production bytes unchanged after
qualification; only frontend documentation and the corrected fixture changed.
The ownership draft preserves its previous source in a stash and now builds on
this checkpoint. Native callback-result qualification remains pending.
Mainline fetch 42 confirms the remote mainline is already included.

The ownership prototype now transfers accepted buffers from callback contexts
to VM result registers. Scalar replacement receives the previous output owner;
aggregate final and window value callbacks transfer theirs after returning.
Value copies own independent bytes. Register cleanup releases outputs and
unfinished aggregates before commit and during reset or abort. Row access,
affinity, subtype and register consumers accept the new representation.

The first prototype build exposed seven missing exhaustive matches. A later
build passed but row access panicked because it only accepted ordinary value
registers. Both failures are retained. After updating row access, all 216 valid
aggregate/window histories and all 78 result-length observations match SQLite.
Sharing unordered compound result registers fixes replacement timing across
UNION ALL arms. Reusing sorted payload slots retires the last unsorted result
when the sorter replaces it. Deduplicated sort keys keep their separate lifetime.

The expanded scalar fixture has 1,296 histories and agrees between release and
debug SQLite. Before the sorter correction, 192 differ; afterward, 48 differ.
Twelve concern text termination during length(), and 36 concern ordered compound
queries. The complete focused run executes 3,664 observations, retaining those
48 differences and one preexisting BLOB concatenation type difference. The
1,954 older controls and 56 callback-error histories still match. The separate
C controls pass all 32 checks, with 128 observations and 12 basic assertions.
Broader qualification passes 1,881 core unit tests with nine existing ignores,
421 selected Rust tests, FTS and PostgreSQL compilation, strict C binding lint,
and all 24,428 frontend SQL tests with 873 existing skips. Core audit 38 retains
104 findings and introduces none; strict core lint still fails.

The partial ownership checkpoint is
`02e3426ed9cc77aa16776acec0a2d005ef6323f8`, tree
`65fdcab2d57084055c349338af09876bee4a671c`. Its full and incremental patches
are archived. Formatting and a comment correction account for the production
source differences since the focused C run. Only documentation changed after
broader qualification. The 48 scalar lifetime differences remain open, and this
checkpoint has not been qualified on native Mako storage.

Seven new SQL regressions isolate the preexisting BLOB concatenation difference.
All agree with pinned SQLite; five fail on the captured earlier frontend.
Two BLOB operands should produce TEXT, preserving their bytes. The failures
also cover embedded NULs, register reuse and a persisted result's type. The
fix now passes all seven regressions and all 64 C value-operation checks.
The full SQLite corpus passes 24,435 tests with 873 existing skips. The 56
value unit tests, 46 focused SQL tests and strict C binding lint pass. Core
lint retains 104 baseline findings and adds none; strict core lint still fails.
PostgreSQL's bytea suite passes 67 recorded expectations, including seven
existing compatibility gaps. A private PostgreSQL 16.15 oracle confirms the
five bytea/text concatenation cases. The embedded PG runner now propagates
text and COPY conversion errors. Earlier missing-server and compile failures
remain in the records. The nightly allocation-fault expectation was updated,
but that nightly test was not run.

The concatenation checkpoint is `3f645380ed83276e7fabc620bac6c59aadfa3386`,
tree `5244bfe80b30e3ef8f1f80dab4ffee1a457d97ec`. It retains the 48 known
scalar lifetime differences. A broader conversion probe compares 2,160
histories against release and debug SQLite, which agree throughout. The
frontend differs in 972 histories. Explicit-length text can retain a custom
buffer too long when read as NUL-terminated text; CAST can release it too early.
Those failures now guide the next ownership change. Native Mako qualification
of these callback changes remains pending.


The conversion checkpoint is `3bb68d3c030f559011dfc19ef1fa5edc04b41796`, tree
`cb747d90c356379a938196b296cd5a75919c050f`. It retains a buffer's termination state and
lets protected C argument views refer to the original allocation through weak
references. Value copies own their bytes. CAST retains the allocation until a
later text conversion or register cleanup. Built-in scalar functions and C
column/value reads now release buffers at the corresponding conversion.

The valid expanded fixture compares 7,452 histories. Release and debug SQLite
agree on every history; the earlier frontend differs in 3,480, and this
checkpoint matches all of them. The fixture covers nested casts, value copies,
bytes followed by text, reset/finalize and destructor reentry. An earlier
fixture incorrectly read an unprotected column value through `value_text`.
SQLite's debug assertion and the documented protected-value contract identified
that invalid mode. The corrected fixture keeps `column_value -> value_dup`
and the other valid cases. No valid difference was waived.

The C allocation/destructor fixture also passes all 7,452 histories with
AddressSanitizer, UndefinedBehaviorSanitizer and leak detection enabled. Its
linked SQLite and Rust libraries were not instrumented. The older focused C
checks retain 36 scalar timing differences in ordered compound queries.

Four SQL regressions now verify LIKE/GLOB pattern evaluation order and LIKE
ESCAPE validation before NULL propagation. All four fail before the fix and
match SQLite afterward. Broader regression checks pass 2,302 Rust tests,
24,439 frontend SQL tests with 873 existing skips, FTS/PostgreSQL compilation
and strict C binding lint. Core lint retains 104 findings and adds none;
strict core lint still fails. The PostgreSQL pattern/bytea checks pass 70
recorded expectations, including seven existing bytea compatibility gaps.
The concatenation checkpoint's initial prose count of 103 core findings was
a reporting error; its audit records 104. A correction record preserves that
history.

Ownership remains incomplete. A separate 432-history aggregate-input fixture
has 90 differences because the native aggregate path copies values without
retaining their allocation reference. Another 432-history fixture has 216
differences in mixed text/numeric `concat` and `concat_ws` calls. SQLite first
reads argument byte counts, which can stringify numbers, before reading the
text operands. Those fixtures agree between release and debug SQLite. Their
failures and the 36 ordered-compound differences remain open. This checkpoint
has not been qualified on native Mako storage.

The aggregate-input checkpoint is `a6c3c81a4c4801adba0477379e4019fca17f4086`, tree
`beccc1de7999d0ff54b675f3a6c0b6549721ae53`. The native aggregate path passes weak
allocation references alongside its existing value arguments. C aggregate
callbacks can now release the original buffer when converting an input to text.
The value-only Rust entry points remain available. Mixed `concat` arguments
follow SQLite's byte-count pass before text conversion, with `concat_ws`
converting its separator first.

Both new 432-history fixtures match SQLite, correcting the 90 aggregate-input
and 216 concatenation differences. All 7,452 earlier conversion histories
still match. The full focused run contains 11,980 observations and retains
only the 36 previously known ordered-compound differences. All three fixtures
pass C AddressSanitizer, UndefinedBehaviorSanitizer and leak checks against
SQLite and the draft. The linked libraries remain uninstrumented.
Regression checks pass 2,302 Rust tests, 24,439 frontend SQL tests with 873
existing skips, FTS/PostgreSQL compilation and strict C binding lint. Core lint
retains 104 findings and adds none. PostgreSQL checks pass 70 recorded
expectations, including seven existing bytea gaps. Native Mako qualification
is still pending.

A wider ordered-compound fixture compares 1,620 histories. Release and debug
SQLite agree; the draft differs in 576. Besides buffer lifetime, it executes
query arms when LIMIT is zero. Nine SQL regressions fail before a fix and
match the SQLite oracle. They cover all four compound operators, subquery and
text limits, skipping OFFSET subqueries, and validating invalid bounds before
query-arm errors. These failures remain open in this checkpoint.

The compound-limit checkpoint is `81285c36c149d622fe5eeca62f6e624979e0570d`, tree
`fa0704aea06da86b9fadd0cbf3e74c42233a26bb`. Compound SELECT statements now evaluate
and validate LIMIT before their query arms. A zero limit jumps past OFFSET,
including its subqueries. Ordered compounds keep those counters on the final
sorted output. This fixes errors and callbacks from work SQLite skips.

All nine new SQL regressions pass, along with 300 existing compound and
recursive-CTE controls. The expanded C fixture now has 468 differences in
1,620 histories, down from 576. All 108 LIMIT-zero differences are fixed. The
11,980 earlier C observations retain their 36 ordered-compound differences
and add none. Broader regression checks pass 2,302 Rust tests, 24,448 SQL tests
with 873 existing skips, FTS/PostgreSQL compilation and strict C binding lint.
Core lint retains 104 findings and adds none. The 70 PostgreSQL recorded
expectations pass, including seven existing bytea compatibility gaps.

Seven further SQL regressions pass in SQLite and fail in this checkpoint.
An empty left side of ordered EXCEPT or INTERSECT should skip the right side.
An indexed ordered UNION ALL or EXCEPT can stop after satisfying LIMIT and
OFFSET, without evaluating later rows that would raise an error. Recorded
EXPLAIN plans show SQLite's sorted-arm merge and the draft's collection and
sort. The next implementation replaces that eager collection where SQLite
uses merging. A further 2,700-history C fixture also covers VALUES arms,
explicit collations and balanced four-arm queries. Release and debug SQLite
agree, while this checkpoint retains 936 differences. Native Mako
qualification remains pending.

The sorted-merge checkpoint is `000c283c83b02df7f7ceab33aca72bee194a62aa`, tree
`d1c0c5a4ba1dea1fc5ac9e1d877e04b68bd729eb`. It emits two input coroutines per merge, with
an explicit compiler work stack. VALUES rows become individual inputs;
UNION and UNION ALL balance longer runs of the same operator. Each input
gets its sort order before scan planning, allowing indexed scans to stop
when the parent limit is satisfied. Explicit ORDER BY collations on set
operations retain materialization because duplicate comparison can differ
from sorting.

The seven SQL failures now pass. Further C probes exposed premature buffer
release in materialized queries and duplicate callback evaluation for COLLATE
sort keys. Separate destination register scopes, allocated at first use,
preserve the buffer lifetimes. Result-expression reuse ignores an outer
COLLATE when comparing the produced value.

All 2,700 ordered-compound, 2,700 unordered-compound and 216 collation histories
match SQLite. Together with the previous controls, all 17,596 C observations
match. The initial corpus run passed 24,454 tests and failed one obsolete JSON
plan expectation. That expectation now describes the merge and its two inputs.
The full regression selection passes 2,302 Rust tests and 24,455 SQL
tests with 873 existing skips. Production source is unchanged after the
expectation update, so the earlier Rust, build and lint results are reused
with source hashes; the full SQL corpus is rerun. FTS and PostgreSQL compile,
strict C binding lint passes, and all 70 recorded PostgreSQL expectations pass, including
seven existing bytea gaps. Core lint retains 104 baseline findings and adds
none; this is not a strict core lint pass. Six ASan/UBSan/leak checks pass
for the new C fixtures, with linked database libraries uninstrumented.

An additional 2,592-history probe wraps compound queries in scalar subqueries.
It retains 288 destructor-order differences across eight queries. Release and
debug SQLite agree. Those failures remain open and are recorded separately
from the passing top-level fixtures. Native Mako qualification of this
checkpoint remains pending. Mainline fetch 47 found `ad12db5ee` already
included, so no merge was required.

The scalar-result checkpoint is `2f1ff3064cd404528f50092a15d519017293dce5`, tree
`83df8dfbad5d462102b53c404baac48ac846f34c`. SQLite's ordered compound implementation
moves the selected input into the scalar result register. The previous draft
copied its value and kept its buffer owner in a later input register. The
new path transfers ownership for SQLite scalar results and preserves the
PostgreSQL row-count checking path.

All 288 observed destructor-order differences are fixed. The new 2,592-history
fixture and all earlier controls match SQLite, totaling 20,188 observations.
Regression checks pass 421 selected Rust tests and all 24,455 frontend SQL
tests with 873 existing skips. The parent's 1,881 core unit tests were not
rerun for this change. All 24 selected PostgreSQL scalar-subquery cases pass
before and after the change, including the ordered compound with LIMIT 2
that must raise SQLSTATE 21000. The 70 earlier PostgreSQL expectations also
pass, including their seven recorded bytea gaps. FTS/PostgreSQL compilation,
strict C binding lint and the core lint comparison pass; strict core lint
still reports 104 existing findings. Both 2,592-observation C fixture runs
pass ASan/UBSan/leak checks, with linked libraries uninstrumented.

The current merge-checkpoint API inventory reports 119 exported functions,
159 missing reference functions, three missing reference globals, eight
aborting stubs and 42 declaration differences. The inventory does not prove
ABI or behavioral compatibility. Native Mako qualification of scalar
ownership remains pending. Mainline fetch 48 again found `ad12db5ee` already
included; no merge was required.

## Result API draft

The independent `turso-result-api-draft` starts from scalar checkpoint
`2f1ff3064cd404528f50092a15d519017293dce5`. Its new checkpoint is
`5247707acf02f54e3e46ae83427dbd79bee5eed5`, tree
`b2c52c6cdd69ed1566916ade71645b8a47117972`. It adds
`sqlite3_result_error_code` and `sqlite3_result_value`, preserves raw callback
diagnostics and JSON text through FFI, and retries callback schema errors.
The reprepare observer carries the earlier diagnostic without retaining the
C connection. A retry clears the visible error code, while a successful step
can expose the retained message again, matching SQLite.

All 30,985 C observations match the release oracle. The new fixtures contribute
2,641 error-code observations, 8,101 value-copy observations and 55 schema-retry
observations. Debug SQLite agrees with release for all three. The retry cases
check parameter bindings, partial statement rollback, prior explicit transaction
writes, callback-visible diagnostics and successful retry messages. The value
cases cover raw TEXT and JSON bytes, conversions, independent copied values,
length limits and destructor counts.

All six C fixture ASan/UBSan and leak-detection runs pass. The linked database
libraries are uninstrumented. Four C11/C++17 checks compile and link the new
typed declarations against both headers. Only those declarations changed after
the C behavioral run; the header record verifies unchanged production Rust.
The export inventory has 121 functions, with 157 reference functions and three
globals still missing. Eight aborting stubs and 42 declaration differences
remain. Export presence does not qualify behavior or ABI compatibility.

Regression qualification passes 2,302 Rust tests, all 24,455 frontend SQL tests
with 873 existing skips, FTS/PostgreSQL compilation, strict C binding lint and
24 PostgreSQL scalar-subquery cases. The selected PostgreSQL pattern and bytea
suite retains its 70 recorded expectations and seven existing bytea gaps.
Core lint adds no findings to its 104 existing findings; its strict run still
returns 101. This draft has not been integrated or qualified on native Mako.
The earlier merge native run has now completed: 302 selected checks and
45,385 observations passed on RocksDB; 301 checks and 45,378 observations
passed on Masstree. One Masstree initialization failed before its SQL body,
after a saved Commit. Copied-history recovery returned Commit twice across
coordinator reopen, and a separate fresh recheck matched all seven observations.
The failure remains in the original result, and its cause remains open.

The result API provider registers 85 suites, 429 modes and 430 native fixture
tests. Its first run passed the 2,592 scalar ownership observations but timed
out after 180 seconds in the error-code fixture. It produced 1,026 of 2,641
observations; the last reported unavailable participant completion after a saved
Abort. The peer shut down when the timed-out parent's stdin closed. This is
consistent with deadline-induced peer loss; it does not establish a storage
liveness defect. The original output and 52-file history archive are retained.
Copied-history recovery returned Abort twice across coordinator reopen without
replaying SQL or changing the original history. This run is incomplete and has
no passing native qualification claim.
The local callback allocation-failure flag does not yet establish the complete
nested, connection-wide OOM lifecycle.

The records retain the initial missing exports, behavioral differences and
intermediate build failures. An edit-driver retry duplicated a field, and a
later build referenced a private subtype enum. Both compile failures were fixed
before the passing C run. The original invalid-byte and schema-diagnostic
differences remain available for comparison.

## Callback transaction draft

The independent `turso-result-transaction-draft` starts from `5247707acf`.
Its checkpoint is `20e7a1ee01ec4953a0577bac399d6256b770ce7b`, tree
`3c82b991ea9826c9606ad3907785820951dde88c`.
Callback error codes now determine whether an error rolls back the statement
or the whole transaction, including earlier writes. Read-only interruption and
constant SELECTs keep their SQLite exceptions. Failed DML clears `changes()`.
A full rollback clears named savepoints on every backend. The C API converts
`SQLITE_IOERR_NOMEM` to `SQLITE_NOMEM` after applying IOERR rollback rules.

The original 241 observations exposed 128 differences. The expanded 937
observations exposed 609 differences and now match both release and debug
SQLite. They cover twelve SQL shapes, autocommit, explicit BEGIN, application
savepoints, partial writes, triggers, RETURNING, conflict clauses, extended
error codes and actual callback allocation failure. Intermediate failures,
including the missing Rust error-code constant, remain recorded. All 31,922
selected C observations now match. Regression qualification passes 2,302 Rust
tests, 24,455 frontend SQL tests with 873 existing skips, FTS/PostgreSQL builds,
strict C binding lint and 24 PostgreSQL scalar cases. Core lint retains 104
existing findings with no new findings. Two new C sanitizer runs pass with
linked database libraries uninstrumented.

Forty comparison rows prove that eight error-code groups and twelve transaction
groups preserve every original scenario. Only the API-availability observation
repeats across groups. The independent native provider has 86 suites, 448 modes
and 449 fixture tests. Its current qualification selects 325 checks and 59,729
C observations per engine, with the same 180-second deadline per case. That
native run is in progress. A separate 61-observation sibling-statement probe
finds seven remaining differences: six paused SELECT cases lose their remaining
rows, and direct ROLLBACK returns BUSY with a paused RETURNING statement where
SQLite permits rollback. Both direct ROLLBACK failures also reproduce on the
parent checkpoint. No runtime draft is integrated yet.

The child `/build/turso-result-sibling-draft` addresses the reader failures.
The native before-fix probe found ten main-table reader differences across its
four groups. Its TEMP explicit-reader group found six differences in 16
observations, including direct ROLLBACK. The logical model reproduced a missing
transaction when the reader resumed. Retaining the read view fixes that model
and passes all 187 logical-storage tests before the local-pager changes.

The local pager now saves cursor positions before full or savepoint rollback
restores pages. It finishes overflow-key reads before changing those pages.
If a full rollback cannot save a cursor, rollback still releases its locks and
the affected cursors keep reporting the error. The 120-case regression covers
main/TEMP tables, table and index scans in both directions, five data changes,
and both rollback forms. Release and debug SQLite agree on every case. Before
the fix, 72 cases differed and 36 of those crashed. All 120 now match.

The child passes 1,882 core tests with nine existing ignores, including the
cursor-save failure and lock-release regression. The initial test assertion
did not account for boxed errors; that compile failure is retained separately.
All 32,106 selected C observations match. Each full 61-case callback probe now
has one remaining difference, local-storage ROLLBACK with paused RETURNING.
The broader write-path run passes 58 cases with three existing ignores. One
unchanged test explicitly requests `io_uring` and fails during test database
construction because that backend is unavailable in this container. Its failure
remains recorded. The first suspended-checkpoint selection found no tests
because its feature was disabled; enabling `io_memory_yield` runs all five,
which pass. Core lint retains 104 findings and adds none. The new C fixture
passes both sanitizer runs, with database libraries uninstrumented.
The remaining frontend checks pass, including all 24,455 SQL cases with 873
existing skips, FTS/PG builds, strict C binding lint and 24 PostgreSQL scalar
cases. Across the core and integration selections, 2,367 Rust tests pass;
the one environment failure and twelve existing ignores remain separate.
Checkpoint `f6a1b088ed9a2e37090c19e9537666b7ea1807a4`, tree
`11bdf697c1a0533805fe3e4ace3c019431be2ae9`, saves this source and patch archives.
Only transaction documentation changed after the core and C inputs were
captured; production and test sources are identical across those runs.

Native after-fix qualification remains pending while the frozen parent
completes. That parent has passed all 325 selected RocksDB checks and strict
owned lint; Masstree is running. The child provider contains 89 suites and
468 modes. Its planned selection covers 115 checks and 4,230 C observations
per engine, including all twenty new reader groups and transaction, callback,
savepoint, schema and BLOB controls. Mainline fetch 54 still finds `ad12db5ee`
already included.

## Zero-filled result APIs

Checkpoint `1ab26e4ea710a520547fd9a1c50e1ddff3c2e728`, tree
`1c7687292050d072dae357c58da79c6ed673a1a0`, adds
`sqlite3_result_zeroblob` and `sqlite3_result_zeroblob64` to the reader checkpoint.
The 32-bit API clamps negative lengths to zero. Both check the connection's
length limit before allocating, release a previous owned result, and preserve
an earlier callback error. Allocation failure uses the existing NOMEM path.

Before implementation, both exports were missing. The pinned SQLite release
and debug builds agree on all 321 observations. The candidate now matches those
observations and all 13,374 selected C controls. Eighteen binding tests, strict
binding lint and four C11/C++17 header checks pass. Two C fixture sanitizer runs
pass with the linked database libraries uninstrumented. Sixteen group checks
prove that the eight numeric native modes preserve all scenarios.

The core, SQL frontend and dependencies are byte-identical to the reader
checkpoint. Its regression evidence and explicit-io_uring environment failure
remain applicable without repeating those checks. The new provider has 90
suites and 476 modes. Native qualification selects 11 checks and 1,702 C
observations per engine after the reader run finishes using the shared build
directory. Those checks have not passed yet.

The implementation eagerly materializes zero bytes. SQLite can represent a
zero-BLOB without allocating all its bytes, so memory behavior is still
incomplete. The compatibility documents mark both APIs partial. The refreshed
inventory reports 123 exports, 155 missing functions, three missing globals,
eight aborting stubs and 42 declaration differences.

## 64-bit BLOB results and input cleanup

Checkpoint `ff493c1ca28dbde1dbdc9e8f2292e9ecd89794b1`, tree
`674cba1de59dbfc2fab60cc623ec65e7f3d5a8cf`, adds `sqlite3_result_blob64`.
It rejects unsigned lengths above the signed 32-bit maximum before reading the
buffer. It invokes a real input destructor before replacing the previous result,
including for a null data pointer at those lengths. Smaller lengths use the
existing BLOB setter.

The first implementation exposed seven destructor-order differences in that
shared setter's length rejection. Direct probes confirmed seven BLOB and five
text differences in the parent. Both setters now release the rejected input
before replacing the old result. The text setter checks explicit lengths before
creating a slice. Null pointers at ordinary lengths still produce SQL NULL
without calling an input destructor.

The three new fixtures match both reference builds across 1,395 observations.
All 14,769 selected C observations match. Eighteen binding tests, strict binding
lint, four C11/C++17 header checks and six C fixture sanitizer runs pass. The
database libraries remain uninstrumented. The 144 group records prove complete
scenario coverage. Core, SQL frontend and dependency sources are unchanged from
the preceding checkpoint, so its regression evidence and retained io_uring
environment failure remain applicable.

The separate native provider has 93 suites and 548 modes. Its selection
contains 85 checks and 4,134 C observations per engine, including the revalidated
cold and primed view modes. Both engines pass that full selection, their builds
and strict owned lint. All 178 terminal rows pass, and the source/binary audit
reports no failed or unrun selected cases. The inventory at this checkpoint
reports 124 exports, 154 missing functions, three
missing globals, eight aborting stubs and 42 declaration differences. BLOB values
still use the frontend's copied representation. Full compatibility remains open.

## Native transaction checkpoint

The native run for parent `20e7a1ee01ec4953a0577bac399d6256b770ce7b`
finished with all 658 rows passing. Both RocksDB and Masstree pass 325 selected
checks and 59,729 C observations, their production/fixture builds and strict
owned SQL/C API lint. The audit verifies every input, log, captured library and
test binary, and reports no failed or unrun selected cases. The reader native
build started after that audit. The reader checkpoint also passes both native
engines: all 115 selected checks and 4,230 observations per engine, plus strict
owned lint. Its terminal record has 238 passing rows. The separate audit
verifies source, libraries, binaries and logs with no failed or unrun selected
cases. The zero-BLOB checkpoint then passes both engines' 11 selected checks
and 1,702 observations, plus strict owned lint. Its 30 terminal rows pass and
the audit verifies the source and captured binaries. BLOB-input, VALUES and
BLOB64 binding checkpoints remain separate qualifications.

This passing selection does not explain the earlier saved-Commit completion
timeout or the error-code fixture deadline failure. Their original records,
partial output and histories remain retained. Five runtime-limit modes were
excluded from these selected native gates. Later revalidation and the VALUES
checkpoint below update their status; exclusions are not passing evidence.

## VALUES syntax checkpoint

Checkpoint `2cfc23fb3f3275be656abac91b52cb111aedb564` rejects ORDER BY and
LIMIT immediately after a final VALUES term. This includes compound queries
whose last term is VALUES. Previously, some compounds accepted these clauses,
and other queries reported a different error after parsing the clause's
expression. An unexpected closing bracket now reports an unrecognized token
with the correct C API tail offset. Valid bracket identifiers remain supported.

Six new SQL regression cases fail against the archived parent; all nine cases,
including three valid controls, pass after the fix and match pinned SQLite.
The existing 92-observation syntax fixture previously had 13 differences.
All now match both SQLite reference builds. Broader checks match all 4,473 C
observations across 23 modes, including SQL-length, variable, expression-depth
and VALUES controls. The full frontend suite passes 24,464 SQL cases with 873
existing skips. Fifty parser, 187 logical-storage and 54 depth-limit tests pass.
Strict parser/frontend/C binding lint and PostgreSQL compilation pass.

Its provider retains all 93 suites and 548 fixture modes. The selected native
gate has 24 checks and 4,473 observations per engine, including the manifest
check. The corrected native run passes all 24 checks and 4,473 observations on
both engines, strict owned lint, all 56 terminal rows and artifact verification.
The original test-name mapping failure remains recorded. The instruction-budget
and schema-tail differences remain open. Revalidation
on its parent already matched the original value-length probe and both
484-observation view modes, so those earlier failures are no longer current.
SQLite's release and debug builds disagree in two instruction-limit
observations because their instruction allocation thresholds differ.

## BLOB64 binding checkpoint

Checkpoint `a2cd264f8d164fe71ed36cd6f08e257bf9a28c75` adds
`sqlite3_bind_blob64`. The shared BLOB binding helper checks the unsigned length
before reading or copying input bytes. The new fixture also found missing
destructor calls in the existing text and BLOB bindings when a statement handle
or parameter is rejected. The correction releases NULL inputs and NUL-terminated
text on those error paths. STATIC and TRANSIENT sentinel values remain exempt.

Both SQLite reference builds agree on all 3,784 new observations. The parent
has no wide binding export and differs in 175 narrow BLOB, 175 explicit-text
and 60 NUL-terminated-text observations. All new observations and the existing
ownership, reentry, callback and length controls now match: 4,098 in total.
Eighteen binding tests and strict binding lint pass. Four typed C/C++ header
checks and eight ASan/UBSan runs of the C fixture pass. The linked database
libraries are uninstrumented. SQL/core/dependency sources are unchanged, with
the parent's regression evidence retained by source hash.

The separate provider has 94 suites and 552 fixture modes. Its native selection
has 30 checks and 4,098 observations per engine. RocksDB passes all 30 checks.
Masstree passes 29 checks and 4,097 observations; its default callback case fails
with BUSY during catalog initialization, before callback execution. Both engines
pass strict owned lint. All 68 terminal rows are recorded, with one failed row
and no unrun cases. The failed history has 52 archived and verified files.
Thirty fresh attempts with a diagnostic C wrapper and the captured library pass;
they do not explain or resolve the original failure.

The API inventory
has 125 exports, 153 missing reference functions, three missing globals,
eight aborting stubs and 42 declaration differences. The failed native gate
and full compatibility remain open.

## Value binding checkpoint

Checkpoint `8f233f15a316f3c356fe762394adbc07881d08d2` adds
`sqlite3_bind_value`. It copies the current value representation from callback
arguments, protected duplicates and unprotected column values. Text and BLOB
copies obey the destination's length limit. Copies retain their numeric value
and bytes after the source statement is finalized or the duplicate is freed;
they do not inherit JSON subtypes or source destructors.

The corrected baseline has 9,577 agreeing SQLite release/debug observations
and a missing candidate export. The first fixture incorrectly passed a NULL
value pointer to SQLite and crashed; that failed record is retained. Corrected
tests use a valid value object to represent SQL NULL. An expanded fixture adds
ordinary table writes and subsequent reads after source cleanup. All 13,609
observations match both reference builds, and the original 9,577 observations
remain an exact subset. Together with 4,098 unchanged binding controls, the
checkpoint passes 17,707 observations.

Eighteen binding tests, strict lint, four typed C/C++ header checks and two
ASan/UBSan runs of the C fixture pass. Database libraries are uninstrumented.
SQL/core/dependency sources are unchanged from the parent checkpoint, with
regression evidence retained by source hash. The 20 fixture groups preserve
every scenario and contribute 13,628 observations including group markers.

The independent provider has 95 suites and 572 fixture modes. Both engines
pass its complete 50-check selection and 17,726 observations, plus strict owned
lint. All 108 terminal rows and artifact verification pass. Source and manifest
comparison confirms that every parent binding mode is repeated with identical
expected observations, alongside 20 new value-binding modes. The SQL core,
runtime/provider implementation and parent fixture bodies are unchanged.

The current inventory has 126 exports, 152 missing reference functions, three
missing globals, eight aborting stubs and 42 declaration differences. The
parent catalog-initialization BUSY and earlier runtime failures remain open;
passing the latest selection does not resolve their causes.

The 26 runtime frontend commits and four provider files are integrated in the
maintained 115-patch series. The prepared checkout reconstructs tree
`0a83f22b6078b5b31b6847f94523fd5f5190e3e6`. Integration verifies the original
89-patch source, applies its incremental patch without resetting the checkout,
preserves provider/series backups, and verifies the final hashes. Its evidence
includes the failed parent audit and exact repeated selection. Next, resume
broader Mako SQL discovery while retaining the physical page-count failures.

## Source and records

The draft is `/build/turso-limits-draft` in the development container. Its base
is `39ac8bc68ca8c4388a0386d8e1d5b371c5f08def`, with the same frontend tree as
the integrated 89-patch BLOB/raw-TEXT checkpoint. The directory is mounted at
`/var/tmp/mako-turso-sql-build/turso-limits-draft` on the host.

Records under `/build/logs` retain source hashes, commands and outputs:

| Record | Evidence |
|---|---|
| `sql-limits-draft-base-01.json` | Clean draft base and feature-branch identity |
| `sql-runtime-limits-before-01.json` | Twelve baseline aborts and reference observations |
| `sql-runtime-limits-draft-result-01.json` | First draft; five matching groups and remaining failures |
| `sql-runtime-limits-before-02.json` | Corrected ATTACH setup, initialized SQL-length reference, sixth matching group in the unchanged first draft |
| `sql-runtime-limits-draft-result-02.json` | Eight matching groups, five mismatches, public-header compilation and strict binding Clippy |
| `sql-runtime-limits-checkpoint-01.json` | Exact draft tree, complete patch and qualification identities |
| `sql-limits-mainline-01.json` | Mainline fetch at this checkpoint; already an ancestor |
| `sql-runtime-limits-draft-result-03.json` | First SQL-length draft; error-code and parser-offset failures retained |
| `sql-runtime-limits-draft-result-04.json` | Boundary cases pass; peer schema-cache bypass still fails |
| `sql-runtime-limits-draft-result-05.json` | Ten original groups, 68 boundaries and 16 schema observations match |
| `sql-length-boundaries-before-03.json` | Final boundary baseline and pinned reference observations |
| `sql-length-schema-before-02.json` | Saved-schema baseline, including repeated refusal and constant queries after failure |
| `sql-length-reprepare-before-01.json` | Two whitespace-related reprepare failures and two passing controls |
| `sql-runtime-limits-checkpoint-02.json` | Frozen fifth-draft tree and complete patch; provider changes archived separately |
| `sql-limits-mainline-02.json` | Latest fetch; `ad12db5ee` remains an ancestor |
| `sql-limits-frontend-result-01.json` | Fifth-draft core, logical models, BLOB, raw-text and binding regressions |
| `sql-limits-native-capi-result-01.json` | First native run; retains the Masstree catalog-initialization failure |
| `sql-limits-masstree-setup-failure-01.json` | Archived failed history and saved transaction identity |
| `sql-limits-masstree-setup-recovery-02.json` | Commit resolves twice on the copied history; original unchanged |
| `sql-limits-masstree-trigger-recheck-01.json` | One unchanged trigger comparison passes; timeout remains open |
| `sql-length-reprepare-before-02.json` | Reprepare baseline expanded to check the exact saved SQL |
| `sql-runtime-limits-draft-result-06.json` | Whitespace fix preserves the previous 237 observations; public-header compilation failure retained |
| `sql-length-reprepare-header-result-01.json` | Corrected candidate header, 20 matching reprepare observations, parser/PG checks and strict binding Clippy |
| `sql-limits-core-clippy-audit-02.json` | Sixth draft adds no diagnostics to the 105-message core baseline |
| `sql-limits-native-capi-result-02.json` | Both engines pass all 22 selected checks and 263 observations per engine |
| `sql-limits-corpus-result-01.json` | Full frontend corpus: 24,208 passed, 873 existing skips |
| `sql-length-reprepare-public-header-result-01.json` | Exact candidate header adopted; real public-header consumer compiles and all 20 observations pass |
| `sql-runtime-limits-checkpoint-03.json` | SQL-length complete patch, source tree and provider changes with exact qualification identities |
| `sql-limits-mainline-03.json` | Checkpoint fetch; mainline remains an ancestor |
| `sql-expression-limits-before-01.json` | 630 expression, query and schema observations against the pre-expression draft |
| `sql-expression-limits-before-02.json` | Expanded 1,118-observation baseline, including unused CTEs and deterministic singleton IN |
| `sql-runtime-limits-draft-result-07.json` | First expression implementation; ordinary expressions pass, query/schema gaps retained |
| `sql-expression-limits-checkpoint-01.json` | Complete first-expression patch and source tree |
| `sql-expression-limits-before-03.json` | Adds used/recursive CTEs and cached scalar views, retaining first-draft failures |
| `sql-runtime-limits-draft-result-08.json` | Original expression/query sets pass; schema failures retained; parser, PG and binding Clippy pass |
| `sql-expression-limits-draft-02.json` | Extended second draft: 1,159 matching observations and eleven mismatches |
| `sql-expression-default-depth-01.json` | Default scalar-subquery boundary matches through depth 99; stack-guard differences retained |
| `sql-expression-view-depth-before-01.json` | Cold and primed scalar views retain the same low-limit mismatch |
| `sql-limits-core-clippy-audit-03.json` | Expression draft adds no diagnostics to the 105-message core baseline |
| `sql-limits-native-capi-result-03.json` | Both engines pass all 25 selected checks and 791 observations per engine |
| `sql-limits-frontend-result-02.json` | Core/models/AST-parser Clippy pass; retains the 15-pass/1-fail stack suite |
| `sql-limits-corpus-result-02.json` | Expression draft passes the full frontend corpus: 24,208 cases, 873 existing skips |
| `sql-expression-default-depth-before-01.json` | Pre-expression draft incorrectly accepts scalar nesting levels 44, 98 and 99 |
| `sql-limits-stack-expectation-result-01.json` | Corrected stack-boundary expectation and new scalar-limit regression both pass |
| `sql-runtime-limits-checkpoint-04.json` | Previous complete patch and provider files; records the test-only source delta |
| `sql-limits-mainline-04.json` | Mainline fetch still finds `ad12db5ee` already included |
| `sql-expression-view-contexts-before-01.json` | Expanded view baseline, with 1,452 observations |
| `sql-expression-schema-depth-before-01.json` | First DDL baseline; retains the disabled-experimental-feature setup error |
| `sql-expression-schema-depth-before-02.json` | Corrected experimental-feature setup and 528 DDL observations |
| `sql-runtime-limits-draft-result-09.json` | Stored-view fix; creation/internal-schema differences remain |
| `sql-expression-limits-checkpoint-02.json` | Complete ninth-draft patch and source tree |
| `sql-runtime-limits-draft-result-10.json` | View creation and basic schema sets pass; broader window and DDL-tail differences retained |
| `sql-expression-limits-draft-03.json` | Extended set now matches 1,169 of 1,170 observations |
| `sql-expression-constant-functions-before-01-failure.json` | Retained probe-link failure at missing sqlite3_result_value; no draft observations |
| `sql-expression-constant-functions-before-02.json` | Corrected probe callback; 1,620 observations and 94 retained differences |
| `sql-expression-function-flags-before-01.json` | 198 observations establish stored-view creation-time depth after function flag changes |
| `sql-expression-window-depth-before-01.json` | Expanded window contexts retain 97 differences across 832 observations |
| `sql-limits-native-capi-result-04.json` | RocksDB passes 27 checks; Masstree passes 25; columns initialization timeout and reprepare ENOSPC remain failed |
| `sql-limits-frontend-result-03.json` | Core, all 17 stack tests, logical models and strict AST/parser Clippy pass |
| `sql-limits-corpus-result-03.json` | Full frontend corpus passes 24,208 cases with 873 existing skips |
| `sql-limits-core-clippy-audit-04.json` | Core diagnostic baseline unchanged; no new or removed diagnostics |
| `sql-runtime-limits-checkpoint-05.json` | Complete previous patch and provider files; all qualification uses identical frontend source |
| `sql-limits-mainline-05.json` | Earlier fetch finds ad12db5ee already included |
| `sql-limits-masstree-setup-failure-02.json` | Second saved-Commit initialization timeout, with 52 history files and fixture outputs retained |
| `sql-limits-masstree-setup-recovery-03.json` | New failed history resolves Commit twice on a copy; original unchanged |
| `sql-limits-masstree-columns-recheck-01.json` | Unchanged column-limit case passes 13 observations on a fresh cluster; original run remains failed |
| `sql-limits-masstree-setup-failure-03.json` | Reprepare ENOSPC failure after two observations; 53 history files retained |
| `sql-limits-masstree-setup-recovery-04.json` | ENOSPC transaction remains UnknownCommit on a copy because registration is unavailable |
| `sql-limits-masstree-spaces-recheck-01.json` | Unchanged reprepare case passes five observations after cache cleanup |
| `sql-runtime-limits-cache-cleanup-07.json` | Obsolete Turso compiler-cache removal; source, executables, shared libraries, native archives and evidence retained |
| `sql-expression-functions-checkpoint-01.json` | Function-aware source12 and corrected C header; peer-cache failures retained |
| `sql-expression-functions-checkpoint-02.json` | Source13 first-schema context fix; all primed peer observations pass |
| `sql-runtime-limits-draft-result-11.json` | Public function-consumer header compilation failure retained |
| `sql-runtime-limits-draft-result-12.json` | Corrected public header compiles; function and flag observations |
| `sql-runtime-limits-draft-result-13.json` | Primed peer suite passes; row-value differences remain |
| `sql-runtime-limits-draft-result-14.json` | Initial row-value edit fails to compile at boxed-expression iterator coercions |
| `sql-runtime-limits-draft-result-15.json` | All function/flag/primed-peer observations and cached row-value views pass |
| `sql-expression-row-values-before-01.json` | Broader row-value fail-before evidence across 4,284 observations |
| `sql-expression-limits-draft-04.json` | All 1,170 extended observations match |
| `sql-expression-function-peers-cold-03.json` | Nine remaining cold-schema differences among 396 observations |
| `sql-limits-legacy-header-01.json` | Legacy consumer compiles; missing fixture directory causes run failure |
| `sql-limits-legacy-header-02.json` | Same consumer/header/library compile and run with required directory layout |
| `sql-limits-frontend-result-04.json` | Core, stack and logical tests pass; parser type-complexity lint fails |
| `sql-expression-functions-checkpoint-03.json` | Source15 snapshot, full patch and provider files before the type-alias fix |
| `sql-limits-function-type-01.json` | Exact type-only delta and passing strict AST/parser Clippy recheck |
| `sql-limits-mainline-06.json` | Mainline fetched; ad12db5 already an ancestor |
| `sql-limits-native-capi-result-05.json` | Production build passes; renamed C fixture entry point exposes missing explicit returns |
| `sql-limits-fixture-return-01.json` | Three test-only explicit returns; production source unchanged |
| `sql-limits-native-capi-result-06.json` | Each engine passes 33 of 35 checks; both peer modes fail after foreign DDL |
| `sql-limits-peer-prepare-failures-01.json` | Four native failures with exact differences, retained logs and history hashes |
| `sql-limits-schema-retry-edit-01.json` | Narrow guard preventing schema refresh after an expression-limit error |
| `sql-limits-schema-retry-native-result-01.json` | Both engines pass 12 focused checks and 470 observations after the guard |
| `sql-limits-schema-retry-models-result-01.json` | Retry-guard source passes 184 logical models and strict AST/parser Clippy |
| `sql-limits-corpus-result-05.json` | Checkpoint frontend source passes all 24,208 SQL cases with 873 skips |
| `sql-limits-core-clippy-audit-05.json` | Final source retains 104 errors and one warning; no new or removed diagnostics |
| `sql-runtime-limits-cache-cleanup-08.json` | Four obsolete core compiler-cache files removed; executable artifacts and histories retained |
| `sql-runtime-limits-checkpoint-06.json` | Complete final draft patch, provider files, qualification records and explicit source deltas |
| `sql-expression-functions-checkpoint-04.json` | Exact retry-guard source snapshot before the Parser Send/Sync fix |
| `sql-limits-corpus-result-04.json` | Corpus build fails because Parser loses Send; no SQL corpus cases executed |
| `sql-parser-send-before-01.json` | New parser trait/thread regression fails to compile before the bound fix |
| `sql-parser-send-fix-01.json` | Sync callback bounds; thread test, parser, PG and strict AST/parser/C-binding checks pass |
| `sql-parser-send-native-build-result-01.json` | Both current native libraries build and strict owned SQL/C API Clippy passes |
| `sql-limits-mainline-07.json` | Latest fetch still finds ad12db5 already included; no merge needed |
| `sql-expression-row-arity-before-01.json` | 810 observations expose parser-time row-width rejection and error-tail differences |
| `sql-expression-row-arity-edit-01.json` | Row-width parser fix, two SQL regressions and source hashes |
| `sql-expression-row-arity-after-01.json` | 800 of 810 observations match; old row-value differences fall from 210 to 120; all-target lint fails |
| `sql-expression-row-arity-clippy-01.json` | All-target lint failure reproduced before the row fix; current strict library checks pass |
| `sql-view-parameters-before-01.json` | 165 differences across 180 view-parameter observations |
| `sql-parser-variables-before-01.json` | Variable-number checks fail before the parser change, including discarded expressions |
| `sql-view-parameters-edit-01.json` | Source20 snapshot, connection limit forwarding and view-parameter rejection |
| `sql-view-parameters-after-01.json` | First parameter fix passes direct variable tests; final-token error-priority differences remain |
| `sql-view-parameter-priority-before-01.json` | Expanded error-priority probe includes incomplete input, comments and quoted parentheses |
| `sql-parser-variable-capacity-before-01.json` | Source21 snapshot; new parser allocation test reproduces integer overflow |
| `sql-view-parameter-priority-edit-01.json` | Parser allocation bound and final-token parameter error priority |
| `sql-view-parameters-after-02.json` | Primary 400 observations pass; 16 incomplete-input differences remain |
| `sql-view-parameter-eof-edit-01.json` | New SQL regression fails before EOF fix; four fixture modes registered for native tests |
| `sql-view-parameters-after-03.json` | All 550 new observations, 46 parser tests, five view SQL tests, PG and strict owned frontend lint pass |
| `sql-runtime-limits-draft-result-16.json` | Earlier implemented runtime/function cases pass on current source; nine pending groups remain |
| `sql-limits-parser-native-result-01.json` | Both engines pass 10 focused checks and 2,006 observations, builds and strict owned SQL/C API lint |
| `sql-limits-frontend-result-05.json` | Current core, stack and logical-storage suites pass |
| `sql-limits-corpus-result-06.json` | Current frontend corpus passes 24,215 cases with 873 existing skips |
| `sql-limits-core-clippy-audit-06.json` | Current source retains its unchanged core diagnostic baseline |
| `sql-runtime-limits-cache-cleanup-09.json` | Six obsolete compiler-cache files removed after native qualification; executable artifacts and histories retained |
| `sql-runtime-limits-checkpoint-07.json` | Complete current draft and provider files; final qualification uses the same source |
| `sql-limits-mainline-08.json` | Clean checkpoint fetch finds ad12db5 already included; no merge needed |
| `sql-limits-mainline-09.json` | Earlier fetch finds ad12db5 already included; no merge needed |
| `sql-expression-values-before-01.json` | Expanded VALUES probe retains 70 differences among 1,417 observations, including CAST/COLLATE contexts |
| `sql-expression-cast-collate-before-01.json` | Initial CAST/COLLATE context probe; original failures retained |
| `sql-expression-cast-collate-before-02.json` | Expanded 1,820-observation baseline with 256 differences |
| `sql-cast-collate-parser-before-01.json` | Fixed-height COLLATE regression fails before the fix |
| `sql-cast-collate-edit-01.json` | CAST construction and COLLATE height changes with source hashes |
| `sql-cast-collate-after-01.json` | First fix leaves 38 differences; nested FROM case remains |
| `sql-from-resolution-parser-before-01.json` | Enclosing-budget regression fails before the FROM change |
| `sql-from-resolution-edit-01.json` | FROM resolution tracking and five native fixture modes |
| `sql-cast-collate-after-02.json` | Four complete matching modes; 34 enclosing-view differences retained; parser/PG/library lint pass |
| `sql-cast-collate-format-01.json` | Exact two-line whitespace delta and preformat source tree/patch |
| `sql-runtime-limits-draft-result-17.json` | Earlier implemented categories still pass; nine known differing groups unchanged |
| `sql-limits-cast-native-result-01.json` | Both engines pass 14 selected checks and 3,462 observations, builds and strict owned Clippy |
| `sql-runtime-limits-cache-cleanup-10.json` | Obsolete standalone core compiler caches removed after native qualification; evidence retained |
| `sql-limits-frontend-result-06.json` | Final source passes core, stack, logical models and strict AST/parser lint |
| `sql-limits-corpus-result-07.json` | Final source passes 24,215 frontend SQL cases with 873 existing skips |
| `sql-limits-core-clippy-audit-07.json` | Core baseline unchanged; not a strict pass |
| `sql-limits-mainline-10.json` | Checkpoint fetch; mainline already included |
| `sql-expression-values-segments-before-01.json` | Expanded partial-coroutine and affinity probe; 143 differences across 2,327 observations |
| `sql-runtime-limits-checkpoint-08.json` | Complete current patch, provider files, qualification identities and known gaps |
| `sql-values-ranges-parser-before-01.json` | New mixed-row coroutine regression fails before the fix |
| `sql-values-ranges-edit-01.json` | Parse-time row ranges and schema/WITH/function context, with original source backups |
| `sql-values-depth-adjust-01.json` | VALUES shares one resolution scope; invalid metadata falls back to original rows |
| `sql-values-ranges-after-01.json` | Initial focused qualification; expanded and earlier VALUES cases pass |
| `sql-expression-values-raw-before-01.json` | Raw-VALUES baseline across 1,027 observations |
| `sql-values-raw-after-01.json` | First raw run retains one syntax-priority mismatch |
| `sql-values-syntax-before-01.json` | Expanded syntax probe retains 26 differences after the initial VALUES change |
| `sql-values-syntax-pre-values-01.json` | Immutable earlier library retains 21 syntax differences |
| `sql-values-syntax-parser-before-01.json` | New same-lookahead syntax-priority test fails before its fix |
| `sql-values-syntax-edit-01.json` | Syntax precedence fix and native fixture registration |
| `sql-values-function-flags-before-01.json` | Function re-registration baseline retains 24 of 252 differences |
| `sql-values-flags-register-01.json` | Permanent function-flag fixture and native registration |
| `sql-values-ranges-after-02.json` | Final focused run passes all VALUES and function-flag cases; 13 preexisting syntax differences retained |
| `sql-values-review-01.json` | Review patch from checkpoint08 to the final VALUES source |
| `sql-runtime-limits-draft-result-18.json` | Earlier implemented checks pass; six pending groups remain |
| `sql-runtime-limits-cache-cleanup-11.json` | Obsolete compiler caches removed after focused qualification; executable artifacts and histories retained |
| `sql-limits-values-native-result-01.json` | Both engines pass 19 selected checks and 6,888 observations, builds and strict owned Clippy |
| `sql-limits-frontend-result-07.json` | Core, stack, logical models and strict AST/parser lint pass; original 13-error fuzzer build retained |
| `sql-fuzzer-text-before-01.json` | New raw-TEXT regression build fails at the existing callers before execution |
| `sql-fuzzer-text-edit-01.json` | Exact five-file tooling delta; production source unchanged |
| `sql-fuzzer-text-after-01.json` | Ten shared-oracle and 52 fuzzer tests, all-target compilation and strict shared-oracle lint pass |
| `sql-values-review-02.json` | Final review patch including the tooling fix; diff check passes |
| `sql-limits-corpus-result-08.json` | Final source passes all 24,215 frontend SQL cases with 873 existing skips |
| `sql-limits-core-clippy-audit-08.json` | Core diagnostic baseline unchanged; not a strict pass |
| `sql-limits-mainline-11.json` | Checkpoint mainline fetch and ancestry result |
| `sql-expression-view-budget-before-01.json` | Expanded enclosing-view budget probe: 195 differences across 2,470 observations |
| `sql-expression-view-budget-pre-values-01.json` | Earlier immutable library gives identical results for all 2,470 enclosing-view observations |
| `sql-runtime-limits-checkpoint-09.json` | Complete draft patch, provider files, source identities and open failures |
| `sql-expression-view-budget-before-03.json` | Expanded 5,330-observation baseline: 488 differences |
| `sql-view-budget-parser-before-01.json` | New Rust regression executes and fails before the fix |
| `sql-view-budget-edit-01.json` | Original-root metadata and inherited resolution scopes |
| `sql-view-budget-edit-02.json` | SQL-generation AST constructor correction |
| `sql-view-budget-after-01.json` | Initial build failure retained |
| `sql-view-budget-after-02.json` | Initial regression and library build pass |
| `sql-view-budget-comparison-01.json` | 21 GROUP BY/RETURNING differences remain after the first fix |
| `sql-view-budget-edit-03.json` | Shared-query budgets and RETURNING preparation |
| `sql-view-budget-after-03.json` | Expanded Rust regression and C-library build pass |
| `sql-view-budget-comparison-02.json` | All 14,788 focused observations match SQLite |
| `sql-view-budget-register-01.json` | Permanent three-mode native fixture registration |
| `sql-view-budget-review-01.json` | Review patch and production source tree; diff check passes |
| `sql-runtime-limits-draft-result-19.json` | Earlier implemented checks pass; five known failing groups remain |
| `sql-limits-view-native-result-01.json` | Both engines pass 17 checks and 12,064 observations each |
| `sql-limits-frontend-result-08.json` | Production frontend checks pass; original two-caller simulator failure retained |
| `sql-simulator-text-edit-01.json` | Exact two-file tooling repair; production code unchanged |
| `sql-simulator-text-after-01.json` | Simulator build and relevant tests after the repair |
| `sql-limits-corpus-result-09.json` | Final-source full frontend SQL corpus |
| `sql-limits-core-clippy-audit-09.json` | Existing core diagnostic baseline unchanged |
| `sql-limits-mainline-13.json` | Mainline fetch succeeds; latest mainline already included |
| `sql-expression-window-depth-before-02.json` | Next window probe: 92 differences across 832 observations |
| `sql-window-argument-before-01.json` | Five window-argument queries reject scalar subqueries; both control queries pass |
| `sql-window-arguments-sqltest-before-01.json` | Six external SQL regressions fail before the next window-argument fix |
| `sql-window-arguments-sqlite-01.json` | SQLite 3.50.4 verifies the expected rows for all six regressions |
| `sql-runtime-limits-checkpoint-10.json` | Complete draft, provider files, identities and open failures |
| `sql-window-arguments-edit-03.json` | Scalar-width handling, including IS NULL and boolean tests |
| `sql-window-result-names-before-01.json` | Four result-column regressions fail; two explicit-name controls pass |
| `sql-window-name-pragmas-alias-01.json` | Alias prototype regresses three cases with both naming pragmas off |
| `sql-window-result-names-edit-02.json` | Original-name fallback replaces the alias prototype |
| `sql-window-arguments-register-03.json` | Permanent direct/view/name-option C modes |
| `sql-window-arguments-after-05.json` | Final production build, 68 regressions and full SQL corpus |
| `sql-window-arguments-fixture-after-03.json` | All 89 public C API observations match SQLite |
| `sql-window-arguments-native-result-02.json` | Both engines pass ten checks and 6,049 observations each |
| `sql-window-arguments-frontend-result-01.json` | Earlier prototype core/stack, PostgreSQL and C binding checks |
| `sql-window-arguments-frontend-result-02.json` | Final-source metadata, PostgreSQL and C binding checks |
| `sql-limits-core-clippy-audit-12.json` | Core diagnostic baseline unchanged |
| `sql-runtime-limits-draft-result-21.json` | Earlier implemented controls pass; five failing groups remain |
| `sql-expression-window-depth-after-02.json` | 66 differences in the 832-observation window-depth probe |
| `sql-window-name-pragmas-after-01.json` | Seven existing full-name cases remain |
| `sql-window-row-arity-after-01.json` | Ten IN-list arity diagnostics remain |
| `sql-window-depth-trace-02.json` | SQLite trace explains when generated window queries consume depth |
| `sql-window-arguments-review-01.json` | Diff check detects one extra test-file newline |
| `sql-window-arguments-format-01.json` | Single-byte formatting correction; first test command has an incorrect relative path |
| `sql-window-arguments-format-02.json` | Corrected test invocation passes all 39 cases |
| `sql-window-arguments-review-02.json` | Final review patch and passing diff check |
| `sql-limits-mainline-15.json` | Mainline fetch succeeds; no merge needed |
| `sql-runtime-limits-checkpoint-11.json` | Full draft, provider files, identities and remaining failures |
| `sql-window-metadata-before-03.json` | Three new Rust metadata tests fail; 26 existing tests pass |
| `sql-window-metadata-after-01.json` | 29 metadata tests, PostgreSQL compilation and C binding Clippy pass |
| `sql-window-metadata-fixture-before-01.json` | Expanded C fixture reproduces 26 naming mismatches |
| `sql-window-metadata-qualified-01.json` | Final C build, fixture comparison and full SQL corpus pass |
| `sql-window-metadata-native-result-01.json` | First native fixture setup catches stale observation count |
| `sql-window-metadata-provider-registration-01.json` | Catalog count corrected from 10 to 78 |
| `sql-window-metadata-native-result-02.json` | Both engines pass ten checks and 6,117 observations each |
| `sql-limits-core-clippy-audit-13.json` | Existing 105 core diagnostics unchanged |
| `sql-window-metadata-after-02.json` | Five of 72 broader metadata observations remain |
| `sql-window-name-pragmas-after-02.json` | One of 20 original name observations remains |
| `sql-unnamed-select-metadata-before-01.json` | Broader SELECT/VALUES naming probe on checkpoint 11 binary |
| `sql-scalar-origin-metadata-before-01.json` | Next regression: 17 of 24 scalar-origin/type cases differ |
| `sql-window-metadata-review-01.json` | Review patch and passing diff check |
| `sql-limits-mainline-16.json` | Mainline fetch succeeds; no merge needed |
| `sql-runtime-limits-checkpoint-12.json` | Full draft and provider archive with remaining gaps |
| `sql-scalar-origin-before-01.json` | Four new Rust metadata tests fail; 29 existing tests pass |
| `sql-scalar-origin-fixture-before-02.json` | 45 metadata differences and three reprepare differences |
| `sql-recursive-origin-affinity-before-01.json` | Four recursive mixed-type differences |
| `sql-recursive-origin-matrix-before-01.json` | 112 recursive combinations differ before the change |
| `sql-scalar-origin-after-01.json` | Initial fix retains one UPDATE RETURNING failure |
| `sql-scalar-origin-after-02.json` | Intermediate conversion compile failure retained |
| `sql-scalar-origin-after-03.json` | Intermediate closure lifetime compile failure retained |
| `sql-scalar-origin-after-04.json` | 35 metadata tests, 18 stack tests, PG compile and C binding Clippy pass |
| `sql-scalar-origin-qualified-01.json` | Final standalone build, C fixtures and full SQL corpus pass |
| `sql-scalar-origin-fixture-after-01.json` | All 173 scalar-origin C comparisons match |
| `sql-scalar-origin-window-control-01.json` | All 157 window controls match |
| `sql-scalar-origin-expanded-window-01.json` | One unnamed SELECT numbering difference remains in 72 observations |
| `sql-scalar-origin-native-result-01.json` | Both engines pass twelve checks and 6,290 comparisons each |
| `sql-limits-core-clippy-audit-14.json` | Existing 105 core diagnostics unchanged |
| `sql-scalar-origin-review-01.json` | Review patch and passing diff check |
| `sql-limits-mainline-17.json` | Mainline fetch succeeds; no merge needed |
| `sql-runtime-limits-checkpoint-13.json` | Full draft and provider archive with remaining gaps |
| `sql-expression-window-depth-before-05.json` | Expanded baseline: 232 differences in 5,100 observations |
| `sql-window-depth-trace-03.json` | Pinned SQLite trace of generated-input and parent budgets |
| `sql-window-codegen-before-02.json` | Ten permanent tests run: two pass and eight fail |
| `sql-preserved-column-heights-after-01.json` | Height metadata preserves 35 metadata and 18 existing stack tests |
| `sql-window-codegen-budget-after-02.json` | Local window checks make raw cases pass; seven contexts remain |
| `sql-window-order-elision-before-02.json` | Six observations fail before accounting for redundant ordering |
| `sql-window-codegen-budget-after-03.json` | Order regression passes; nesting-error priority regression exposed |
| `sql-window-codegen-budget-after-04.json` | Final 35 metadata tests pass; combined stack/window result is 22 pass, seven known failures |
| `sql-expression-window-depth-local-after-01.json` | Final C comparison retains 195 parent-context differences |
| `sql-window-local-origin-control-01.json` | All 173 scalar-origin controls match |
| `sql-window-local-qualified-01.json` | Standalone build, PG compile, C binding lint and full SQL corpus pass |
| `sql-window-ast-clippy-01.json` | Strict AST library Clippy passes |
| `sql-limits-core-clippy-audit-15.json` | First comparison finds one new optional-value fallback warning |
| `sql-window-codegen-budget-after-05.json` | After lint cleanup, four window tests pass and the same seven fail |
| `sql-limits-core-clippy-audit-16.json` | Final core baseline remains 104 errors and one warning |
| `sql-window-local-review-01.json`, `sql-window-local-review-02.json` | Pre-cleanup and final source deltas, including untracked draft files |
| `sql-limits-mainline-18.json`, `sql-limits-mainline-19.json` | Mainline fetches succeed; already included |
| `sql-window-codegen-prototype-01.json` | Incomplete prototype archive; seven regressions still fail |
| `sql-window-scalar-sharing-after-10.json` | Expanded correlation baseline: 51 pass and ten fail |
| `sql-window-correlations-edit-01.json`, `sql-window-correlations-edit-02.json` | Scope remapping, IN operands, alias cleanup and aggregate ownership changes |
| `sql-window-scalar-sharing-after-13.json` | All 63 callback, nine SQL and one PostgreSQL cases pass |
| `sql-window-scalar-sharing-qualified-03.json` | Broad run retains two buffered-row regressions |
| `sql-window-buffered-correlations-edit-01.json` | Save correlation inputs from the buffered row and restore helper attributes |
| `sql-window-buffered-correlations-before-01.json` | Both added C cases fail on the archived pre-fix library |
| `sql-window-scalar-sharing-after-14.json` | All 63 callback, one PostgreSQL and 2,505 window SQL cases pass |
| `sql-window-scalar-sharing-review-07.json` | Final source tree and passing diff check |
| `sql-window-scalar-sharing-qualified-04.json` | Final stack, metadata, C build and window SQL qualification |
| `sql-window-scalar-sharing-comparison-04.json` | All 74 C observations match SQLite |
| `sql-window-parent-comparison-05.json` | All 17,873 existing C controls match |
| `sql-window-scalar-full-corpus-04.json` | All 24,292 frontend SQL cases pass; 873 existing skips |
| `sql-limits-core-clippy-audit-22.json` | No introduced diagnostics; 104 baseline diagnostics remain |
| `sql-limits-mainline-26.json` | Mainline already included; no merge required |
| `sql-window-codegen-prototype-05.json` | Complete draft/provider archive; native result recorded separately |
| `sql-unused-named-windows-01.json`, `sql-unused-named-windows-02.json` | 78 observations; nine unused-window differences remain |
| `sql-window-correlations-native-result-02.json` | Both engines pass 43 selected checks, 24,064 observations and strict owned SQL/C API Clippy |
| `sql-window-codegen-prototype-05-native.json` | Final native result tied to the frozen prototype and provider hashes |
| `sql-window-named-depth-04.json` | Expanded named-window and alias probe: 138 differences in 2,730 observations |
| `sql-named-window-resolution-sql-before-01.json` | Combined resolution regressions: 15 pass, six fail before the correction |
| `sql-pg-named-windows-01.json` | PostgreSQL 16.15 named-window and outer-aggregate oracle; private server stopped |
| `sql-limits-mainline-27.json` | Mainline already included; no merge required |
| `sql-named-window-registration-01.json` | Five depth tests, 2,730 C observations and the initial SQL resolution cases |
| `sql-named-window-before-01.json` | Five depth tests fail and six SQL resolution cases fail before the correction |
| `sql-named-window-binding-edit-01.json` | Deferred SQLite named binding, error precedence and PostgreSQL policy |
| `sql-named-resolution-regex-check-01.json` | Corrected error regex and six nested-window controls; 27 cases pass after the binding fix |
| `sql-named-alias-depth-trace-02.json` | SQLite traces for direct, computed, parenthesized and collated output aliases |
| `sql-window-alias-depth-edit-01.json`, `sql-window-alias-collation-edit-01.json` | Preserve original ORDER BY heights and selected window roots |
| `sql-window-duplicate-keys-sql-before-01.json` | Three added SQL cases reproduce the generated-key assertion |
| `sql-named-window-full-corpus-01.json`, `sql-window-unknown-function-guard-edit-01.json` | Two ordered-set regressions fail before narrowing the function check |
| `sql-generated-window-order-edit-01.json` | Limit alias-root preservation to the original query's ORDER BY |
| `sql-named-window-review-03.json` | Final source identity and passing diff check |
| `sql-named-window-after-05.json` | Named depth, callbacks, PostgreSQL, window SQL, stack/depth, metadata and C build pass |
| `sql-named-window-c-comparison-02.json` | All 20,677 selected C observations match SQLite |
| `sql-named-window-full-corpus-02.json` | All 24,322 frontend SQL cases pass; 873 existing skips |
| `sql-limits-core-clippy-audit-24.json` | No introduced diagnostics; 104 baseline diagnostics remain |
| `sql-unused-named-window-cte-01.json`, `sql-unused-named-window-tables-before-01.json` | Seven table/CTE cases retain four compatibility differences |
| `sql-unused-named-window-expansion-01.json`, `sql-unused-named-window-expansion-sql-before-01.json` | Expanded oracle and SQL probe: 14 pass, 12 fail before implementation |
| `sql-window-depth-edges-05.json` | 59 remaining differences in 2,520 depth-edge observations |
| `sql-window-codegen-prototype-06.json` | Complete scoped draft/provider archive; native result recorded separately |
| `sql-limits-mainline-29.json` | Mainline already included; no merge required |
| `sql-window-named-native-result-01.json`, `sql-window-codegen-prototype-06-native.json` | Both engines pass 48 selected checks and 26,794 observations; source identities verified |
| `sql-unused-named-window-scope-01.json`, `sql-unused-named-window-scope-sql-before-01.json` | Scope, recursion, frame and precedence probes: seven pass, ten fail before the next correction |
| `sql-cte-expansion-checkout-02.json`, `sql-cte-expansion-registration-02.json` | Independent checkout and initial 58 regression cases |
| `sql-cte-definition-visibility-after-01.json`, `sql-cte-cycle-identity-edit-02.json`, `sql-cte-definition-visibility-after-02.json` | Nested-name cycle regression fails before ID-based tracking; all 391 existing CTE cases then pass |
| `sql-source-expansion-after-02.json`, `sql-source-expansion-after-03.json` | View and traversal corrections; 81 new SQL cases pass |
| `sql-source-expansion-review-01.json`, `sql-source-expansion-qualification-01.json` | First source tree, broad depth/metadata/callback/PostgreSQL qualification and C build |
| `sql-source-expansion-full-corpus-01.json` | 24,403 passing frontend cases; 873 existing skips |
| `sql-source-expansion-boundaries-01.json`, `sql-source-expansion-boundaries-sql-before-01.json` | Twelve added boundary cases expose nine failures |
| `sql-pg-frame-sources-01.json` | PostgreSQL 16.15 retains frame subqueries and rejects the recursive references; private server stopped |
| `sql-source-expansion-boundaries-edit-02.json`, `sql-source-expansion-after-04.json` | Clause order and dialect frame-source correction; 93 new SQL cases and 391 existing CTE cases pass |
| `sql-source-expansion-c-registration-01.json`, `sql-source-expansion-c-before-01.json` | Public C fixture with 93 cases reproduces the nine boundary differences |
| `sql-source-expansion-review-02.json` | Pre-lint source tree and passing diff check |
| `sql-limits-mainline-31.json` | Mainline already included; no merge required |
| `sql-source-expansion-qualification-02.json`, `sql-source-expansion-full-corpus-02.json` | Broader checks and 24,415 frontend SQL cases pass before the private helper rename |
| `sql-source-expansion-lint-edit-01.json`, `sql-source-expansion-review-03.json` | Exact rename and formatting proof; final source tree |
| `sql-source-expansion-qualification-04.json`, `sql-source-expansion-c-comparison-01.json` | Final C library builds and all 20,770 observations match SQLite |
| `sql-limits-core-clippy-audit-25.json`, `sql-limits-core-clippy-audit-26.json` | One introduced naming diagnostic, then none; strict core lint remains failing |
| `sql-source-expansion-native-result-01.json`, `sql-source-expansion-native-result-02.json` | ENOSPC before tests, followed by 118 passing result rows in the unchanged retry |
| `sql-runtime-limits-cache-cleanup-16.json`, `sql-runtime-limits-cache-cleanup-17.json`, `sql-runtime-limits-cache-cleanup-18.json` | Compiler-cache removals preserve source, native inputs and executable evidence |
| `sql-value-lengths-before-01.json`, `sql-value-lengths-before-03.json` | 34-case length probes; short aliases isolate value handling from result names |
| `sql-value-limits-checkout-01.json`, `sql-value-limits-edit-01.json`, `sql-value-records-edit-01.json` | Independent value-limit source and initial enforcement changes |
| `sql-value-limits-after-01.json`, `sql-value-limits-after-02.json` | 34 cases complete; differences decrease from 25 to 13, then seven |
| `sql-limits-mainline-32.json` | Mainline already included; no merge required |
| `sql-value-record-units-01.json`, `sql-value-record-units-02.json` | Record overlap and large-record decoding pass; an obsolete opcode-table filter selects zero tests and supplies no coverage |
| `sql-source-expansion-checkpoint-01.json` | Archived source/provider checkpoint with both native engines qualified for the selected scope |
| `sql-group-length-callbacks-before-01.json` | Seven callback cases expose four overflow/timing failures and an error-message prefix difference |
| `sql-length-accumulators-edit-01.json`, `sql-value-limits-after-03.json` | Hex/quote allocation bounds and deferred group_concat errors; 34-case differences decrease to three |
| `sql-length-blob-errors-edit-01.json`, `sql-value-limits-after-04.json` | Blob NULL behavior and callback diagnostic correction; two printf differences remain and all seven callback cases match |
| `sql-value-accumulator-units-01.json`, `sql-limits-core-clippy-audit-28.json` | All 31 executor unit tests pass; no new core diagnostics, strict core lint still fails |
| `sql-printf-lengths-before-01.json`, `sql-printf-length-trace-01.json` | 28 formatting cases, eleven differences; instrumented SQLite preserves the reference results and traces allocation checks |
| `sql-limits-mainline-33.json` | Mainline already included; no merge required |
| `sql-value-aggregate-sql-01.json` | Pre-formatter value draft passes 2,620 window cases and 75 ordered-set cases |
| `sql-printf-limits-edit-01.json` through `sql-printf-limits-edit-04.json` | Bounded formatting, field parsing, cap removal and lint corrections; initial syntax/constant build errors retained |
| `sql-value-limits-after-05.json` through `sql-value-limits-after-08.json` | Initial build error, focused improvements and final 225 matching C observations |
| `sql-printf-growth-before-01.json`, `sql-printf-growth-after-01.json` | 146 allocation-boundary cases; 101 initial differences decrease to ten before cap removal |
| `sql-printf-numeric-fields-before-01.json` | Ten field-parsing cases expose seven differences |
| `sql-printf-caps-sql-before-01.json`, `sql-printf-limits-qualification-01.json` | All 13 new SQL cases fail before the fix; final 40 unit tests, 308 SQL cases and strict C binding lint pass |
| `sql-printf-c-controls-01.json`, `sql-printf-c-controls-02.json` | All 176 existing C formatting observations match before and after lint corrections |
| `sql-limits-core-clippy-audit-29.json`, `sql-limits-core-clippy-audit-30.json` | Five new findings corrected; final core audit has no new diagnostics, strict command still fails |
| `sql-value-limits-review-03.json`, `sql-value-limits-review-04.json` | EOF whitespace failure retained; final source tree and passing diff check |
| `sql-literal-limit-histories-before-01.json`, `sql-literal-limit-histories-before-02.json` | Minimum-bound control and 48 corrected lifecycle observations; 21 differences remain |
| `sql-limits-mainline-34.json` | Mainline already included; no merge required |
| `sql-literal-ownership-before-03.json`, `sql-literal-ownership-before-04.json` | Statement, nested-trigger and recursive-trigger ownership failures before the fix |
| `sql-step-diagnostics-before-01.json`, `sql-literal-initialization-after-03.json` | Step/reset/binding corrections; two compiler-phase diagnostic differences remain before the next fix |
| `sql-literal-reprepare-trace-01.json`, `sql-literal-reprepare-trace-02.json` | Instrumented SQLite preserves reference results and identifies trace-label compilation failure |
| `sql-trigger-trace-bounds-before-01.json`, `sql-reprepare-diagnostics-before-01.json` | 550 compiler-boundary cases and 28 callback-time diagnostic cases fail before the fixes |
| `sql-trigger-compile-order-before-01.json`, `sql-trigger-compile-order-after-01.json` | 440 name/error-order cases expose 226 initial differences, then 114 after the first compiler change |
| `sql-trigger-compile-after-01.json` through `sql-trigger-compile-after-03.json` | Initial Rust ownership compile error retained; final 1,134 observations match SQLite |
| `sql-value-limits-controls-09.json`, `sql-trigger-c-controls-01.json` | Final library retains value/formatter and existing C API controls |
| `sql-trigger-compile-review-01.json` | Complete reviewed patch and source hashes |
| `sql-limits-mainline-35.json` | Mainline already included; no merge required |
| `sql-trigger-compile-qualification-01.json` | Final source passes 289 Rust tests, 1,025 SQL cases, PostgreSQL check and strict C binding lint |
| `sql-limits-core-clippy-audit-31.json`, `sql-limits-core-clippy-audit-32.json` | No new findings at either checkpoint; strict core lint remains failing with 104 findings |
| `sql-literal-trigger-source-01.json`, `sql-literal-trigger-docs-01.json` | Committed frontend draft, complete runtime patch and root documentation checkpoint |
| `sql-trigger-native-modes-01.json`, `sql-value-provider-preparation-01.json` | 99 fixture partitions preserve all 990 observations; provider registers 64 suites and 408 modes |
| `sql-value-literal-native-stopped-01.json`, `sql-literal-native-debug-02.json` | Partial native run and independent debugger reproduction of recursive dialect delegation |
| `sql-trigger-delegation-edit-01.json`, `sql-trigger-delegation-native-result-01.json`, `sql-trigger-delegation-native-audit-01.json` | Provider repair removes observed crashes; six nonempty cases pass, one differs, one invalid selector supplies no coverage |
| `sql-literal-reprepare-native-01.json` | Ten native reprepare and diagnostic differences in 34 observations |
| `sql-metadata-lengths-before-02.json`, `sql-metadata-lengths-edit-01.json`, `sql-metadata-lengths-edit-02.json` | 139 metadata failures among 312 observations; uncompiled independent implementation |
| `sql-limits-mainline-36.json` | Mainline already included; no merge required |
| `sql-schema-rollback-model-before-01.json`, `sql-schema-rollback-reference-01.json` | Two new regressions fail; SQLite keeps prepared programs for all three data rollback histories |
| `sql-schema-rollback-model-after-01.json` through `sql-schema-rollback-model-after-03.json` | First correction leaves the savepoint failure; final correction passes all 186 logical-storage tests |
| `sql-schema-rollback-edit-01.json` through `sql-schema-rollback-edit-03.json` | Transaction/savepoint correction and exact test-formatting cleanup proof |
| `sql-schema-rollback-controls-01.json`, `sql-limits-core-clippy-audit-33.json` | 158 additional Rust tests pass; no new core lint findings, strict lint still fails |
| `sql-schema-rollback-checkpoint-01.json`, `sql-schema-rollback-checkpoint-02.json` | Initial Git identity setup failure, then committed draft and full patch archive |
| `sql-value-literal-native-inputs-02.json` | Frozen inputs for the ongoing expanded native rerun; not a passing result |
| `sql-metadata-lengths-after-01.json`, `sql-explain-metadata-before-01.json` | Preparation bounds pass; EXPLAIN declared-type failures remain before correction |
| `sql-origin-length-limits-before-01.json` through `sql-origin-length-limits-before-03.json` | Two setup failures retained; final 36-observation origin comparison completes |
| `sql-metadata-lengths-after-02.json` | All 1,744 C observations match SQLite |
| `sql-metadata-length-qualification-01.json`, `sql-limits-core-clippy-audit-34.json` | 367 Rust tests and 24,428 SQL tests pass; PostgreSQL and C binding lint pass; no new core findings |
| `sql-metadata-length-checkpoint-01.json`, `sql-metadata-provider-preparation-01.json` | Committed frontend and independent provider registration; native metadata checks pending |
| `sql-bound-lengths-before-01.json`, `sql-bound-lengths-before-02.json` | Initial 21 differences in 108 observations, then 48 in 198 before binding enforcement |
| `sql-limits-mainline-37.json` | Mainline already included; no merge required |
| `sql-value-literal-native-result-02.json`, `sql-value-literal-native-audit-02.json` | Both engines pass 284 selected checks and 29,148 C observations; strict owned lint passes |
| `sql-binding-lengths-after-01.json` through `sql-binding-lengths-after-04.json` | Initial compile error, nine remaining diagnostics, then all 1,942 observations match |
| `sql-binding-c-controls-01.json`, `sql-binding-format-01.json` | Existing C controls pass; owned helper already matches rustfmt |
| `sql-bound-length-callbacks-before-01.json`, `sql-bound-length-callbacks-before-02.json` | Initial fixture lifecycle error retained; corrected 12 histories match the draft and expose seven old-library differences |
| `sql-binding-length-qualification-01.json`, `sql-hook-metadata-baseline-01.json` | Two hook tests fail in the binding draft and its unchanged metadata parent |
| `sql-limits-core-clippy-audit-35.json` | No new diagnostics before the hook correction; strict core lint still fails |
| `sql-result-lengths-before-01.json` | 30 callback-result differences in 78 completed observations |
| `sql-limits-mainline-38.json` | Mainline already included; no merge required |
| `sql-hook-notification-edit-01.json`, `sql-binding-length-qualification-02.json` | Hook correction passes 324 Rust tests and PostgreSQL compilation; strict C binding lint finds the chained borrow |
| `sql-binding-lengths-after-05.json`, `sql-binding-lengths-after-06.json` | All 1,954 C observations match before and after the C-only lint correction |
| `sql-binding-c-controls-02.json`, `sql-binding-c-controls-03.json` | Existing C controls pass on both corrected libraries |
| `sql-binding-length-qualification-03.json`, `sql-limits-core-clippy-audit-36.json` | Final C checks and full SQL corpus pass; unchanged core/PG checks are reused with source proof |
| `sql-binding-length-checkpoint-01.json`, `sql-binding-provider-preparation-01.json` | Two frontend commits, patch archives and combined provider registration |
| `sql-binding-native-inputs-01.json` | Frozen inputs for the ongoing combined native run; not a passing result |
| `sql-result-length-edit-01.json`, `sql-result-after-binding-01.json` | Independent unqualified result draft and preserved rebase onto the binding checkpoint |
| `sql-limits-mainline-39.json` | Mainline already included; no merge required |
| `sql-binding-native-result-02.json`, `sql-binding-native-audit-02.json` | All 590 continuation rows pass; each engine has 291 selected checks and 29,743 observations, with original failures retained |
| `sql-result-owner-after-04.json`, `sql-result-owner-row-edit-01.json` | VM build passes but row access panics before recognizing owned results |
| `sql-result-owner-after-05.json`, `sql-result-owner-after-06.json` | Aggregate and length cases match; sharing unordered compound output fixes 24 scalar histories |
| `sql-result-owner-expanded-before-01.json`, `sql-result-owner-after-07.json` | Expanded scalar fixture agrees with debug SQLite; sorter replacement reduces 192 differences to 48 |
| `sql-result-owner-c-controls-01.json`, `sql-result-owner-qualification-01.json` | Older C controls, 2,302 Rust tests, FTS/PG checks, strict C binding lint and 24,428 SQL tests pass |
| `sql-limits-core-clippy-audit-38.json`, `sql-result-owner-checkpoint-01.json` | No new core lint findings; committed partial ownership source and patch archives |
| `sql-blob-concat-type-before-01.json` | Seven reference SQL cases reproduce five frontend type failures |
| `sql-limits-mainline-42.json` | Mainline already included; no merge required |

| `sql-blob-concat-type-after-01.json`, `sql-blob-concat-type-qualification-01.json` through `sql-blob-concat-type-qualification-03.json` | Concatenation fix, retained runner failures and successful SQLite/PG continuation |
| `sql-limits-core-clippy-audit-39.json`, `sql-blob-concat-type-checkpoint-01.json` | No new core lint findings; concatenation source and patch archives |
| `sql-result-conversion-owner-before-01.json` | Release/debug SQLite agree on 2,160 histories; frontend has 972 lifetime differences |
| `sql-limits-mainline-43.json` | Mainline already included; no merge required |

| `sql-result-conversion-after-01.json`, `sql-result-conversion-after-02.json` | Conversion and LIKE/GLOB ordering corrections; prior ordered-compound differences remain |
| `sql-result-conversion-expanded-before-01.json`, `sql-result-conversion-expanded-after-01.json` | Expanded callback and mixed-operand discovery |
| `sql-result-conversion-views-invalid-01.json`, `sql-result-conversion-views-before-02.json`, `sql-result-conversion-views-after-01.json` | Invalid unprotected-value mode corrected; 7,452 valid histories agree after the fix |
| `sql-like-conversion-before-01.json`, `sql-result-conversion-explain-01.json` | Four SQL failures before the fix and SQLite/Turso execution plans |
| `sql-result-conversion-c-sanitizer-01.json` | C fixture ASan/UBSan and leak checks pass; linked libraries are not instrumented |
| `sql-result-conversion-qualification-01.json`, `sql-limits-core-clippy-audit-40.json`, `sql-result-conversion-checkpoint-01.json` | Regression checks, no new core lint findings and saved source/patches |
| `sql-result-aggregate-input-owner-before-01.json`, `sql-result-concat-conversion-before-01.json` | Remaining aggregate-input and mixed-numeric concatenation ownership failures |
| `sql-blob-concat-type-report-correction-01.json` | Corrects the prose core finding count from 103 to 104 |
| `sql-runtime-limits-cache-cleanup-26.json` | Removed regenerable C static-library outputs; kept sources, shared libraries, native input archives and evidence |

| `sql-result-input-after-01.json`, `sql-result-input-c-sanitizer-01.json` | Aggregate-input and concatenation conversion comparisons and C fixture sanitizer checks |
| `sql-result-input-qualification-01.json`, `sql-limits-core-clippy-audit-41.json`, `sql-result-input-checkpoint-01.json` | Regression checks and saved aggregate-input source/patches |
| `sql-result-ordered-compound-owner-before-01.json` | Expanded ordered-compound discovery, 576 differences in 1,620 histories |
| `sql-ordered-limit-before-01.json`, `sql-ordered-limit-before-02.json` | Initial oracle driver expected the wrong error code; corrected driver confirms all nine SQL failures |
| `sql-limits-mainline-45.json` | Mainline fetch; ad12db5ee was already an ancestor |

| `sql-compound-limit-edit-01.json`, `sql-compound-limit-format-01.json`, `sql-compound-limit-format-02.json` | Bound evaluation change; corrected a partial formatting edit before any build |
| `sql-compound-limit-after-01.json`, `sql-compound-limit-c-after-01.json` | Nine SQL regressions, 300 controls and 13,600 C observations |
| `sql-compound-limit-qualification-01.json`, `sql-limits-core-clippy-audit-42.json`, `sql-compound-limit-checkpoint-01.json` | Broader regression checks, lint comparison and saved source/patches |
| `sql-ordered-merge-before-01.json`, `sql-ordered-merge-explain-01.json` | Seven SQL failures and SQLite/frontend plans for sorted-arm merging |
| `sql-result-ordered-compound-expanded-before-01.json` | Wider 2,700-history fixture; 936 remaining differences |
| `sql-limits-mainline-46.json` | Mainline fetch; ad12db5ee was already an ancestor |

| `sql-compound-merge-after-01.json` | Initial merge implementation passes seven regressions and 309 controls |
| `sql-compound-merge-c-after-01.json` through `sql-compound-merge-c-after-05.json` | Preserved intermediate failures; final 17,596 C observations match |
| `sql-result-unordered-compound-owner-before-01.json`, `sql-result-merge-collation-before-01.json` | Unordered buffer lifetime and COLLATE expression reuse failures before correction |
| `sql-compound-merge-callback-explain-01.json` | SQLite and frontend plans for callback lifetime failures |
| `sql-compound-merge-qualification-01.json`, `sql-compound-merge-plan-expectation-01.json`, `sql-compound-merge-qualification-02.json` | Retained JSON plan expectation failure, correction and full SQL revalidation |
| `sql-limits-core-clippy-audit-44.json` | No new core lint diagnostics |
| `sql-compound-merge-c-sanitizer-01.json` | Six C fixture sanitizer runs pass; linked database libraries uninstrumented |
| `sql-compound-merge-checkpoint-01.json` | Committed frontend, source hashes and patch archives |
| `sql-compound-scalar-owner-before-01.json`, `sql-compound-scalar-owner-debug-01.json` | 288 remaining scalar-subquery destructor-order differences; reference builds agree |
| `sql-limits-mainline-47.json` | Mainline already included; no merge required |

| `sql-compound-scalar-edit-01.json`, `sql-compound-scalar-edit-02.json` | Separate draft and scalar ownership transfer |
| `sql-compound-scalar-c-after-01.json` | All 20,188 selected C observations match SQLite |
| `sql-compound-scalar-c-sanitizer-01.json` | Both scalar C fixture sanitizer runs pass; linked libraries uninstrumented |
| `sql-compound-scalar-qualification-01.json`, `sql-limits-core-clippy-audit-45.json` | Regression selection and no new core lint diagnostics |
| `sql-compound-merge-pg-scalar-01.json` | All 24 PostgreSQL scalar-subquery controls pass on the parent |
| `sql-compound-scalar-checkpoint-01.json` | Committed scalar source, hashes and patch archives |
| `sql-compound-merge-capi-inventory-01.json` | Refreshed declarations, dynamic exports and stub inventory |
| `sql-limits-mainline-48.json` | Mainline already included; no merge required |

| `sql-result-api-error-code-before-01.json`, `sql-result-api-value-before-01.json` | Missing exports before implementation; release/debug reference agreement |
| `sql-result-api-value-before-02.json`, `sql-result-api-schema-before-02.json` | Raw JSON copying and callback-visible retry diagnostic comparisons |
| `sql-result-api-c-after-01.json` | All 30,985 selected C observations match SQLite |
| `sql-result-api-header-01.json` | Four C11/C++17 declaration and link checks; production source unchanged from C run |
| `sql-result-api-c-sanitizer-01.json` | Six C fixture sanitizer runs pass; linked libraries uninstrumented |
| `sql-result-api-capi-inventory-01.json` | 121 exports, 157 missing reference functions and three globals, eight stubs and 42 declaration differences |
| `sql-result-api-qualification-01.json`, `sql-limits-core-clippy-audit-46.json` | Full frontend regression checks pass; no new core lint findings |
| `sql-result-api-checkpoint-01.json` | Committed result API source, hashes and patch archives |
| `sql-compound-merge-native-failure-01.json` | Masstree callback-length fixture initialization reports saved Commit with participant completion timeout; original run now finished with that failure retained |
| `sql-compound-merge-native-failure-archive-01.json` | Verified archive of the 52 original failed-history files; original retained untouched |
| `sql-limits-mainline-49.json`, `sql-limits-mainline-50.json` | Mainline already included; no merge required |

| `sql-result-api-provider-preparation-01.json` | Independent provider prepared with 85 suites, 429 modes and 430 native fixture tests; first native run retained incomplete after an error-code fixture timeout |

| `sql-compound-merge-native-result-01.json`, `sql-compound-merge-native-audit-02.json` | Completed parent selection with one retained initialization failure |
| `sql-compound-merge-native-recovery-01.json`, `sql-compound-merge-group-recheck-01.json` | Copied history resolves Commit twice; fresh unchanged SQL recheck passes |
| `sql-result-api-native-result-01.json`, `sql-result-api-native-failure-01.json` | Later fixture timeout and partial observations retained |
| `sql-result-api-native-failure-archive-01.json`, `sql-result-api-native-recovery-01.json` | Original history archived; copied history resolves Abort twice |
| `sql-result-transactions-expanded-before-02.json`, `sql-result-transactions-expanded-after-04.json` | 937 transaction observations, 609 initial differences, all matching after fixes |
| `sql-result-transaction-c-after-01.json` | All 31,922 selected C observations match SQLite |
| `sql-result-transaction-groups-01.json` | Smaller groups preserve all original scenario coverage |
| `sql-result-transaction-c-sanitizer-01.json` | Both new transaction C sanitizer runs pass; database libraries uninstrumented |
| `sql-result-transactions-sibling-before-01.json`, `sql-result-transactions-sibling-before-02.json`, `sql-result-transactions-sibling-parent-01.json` | Expanded 61-observation sibling probe retains seven differences; direct ROLLBACK gaps reproduce on the parent |
| `sql-limits-mainline-51.json` | Mainline already included; no merge required |
| `sql-result-transaction-qualification-01.json`, `sql-limits-core-clippy-audit-47.json` | Full frontend regression selection passes; no new core lint findings |
| `sql-result-transaction-checkpoint-01.json` | Committed transaction source, hashes and patch archives |
| `sql-result-transaction-provider-preparation-01.json` | Independent 86-suite provider prepared; native qualification running |
| `sql-result-sibling-native-before-01.json`, `sql-result-sibling-temp-native-before-01.json` | Native reader failures before the child fix, including TEMP rollback |
| `sql-result-sibling-model-before-01.json`, `sql-result-sibling-model-after-01.json`, `sql-result-sibling-logical-after-01.json` | Failing reader model, focused correction and 187 passing logical-storage controls |
| `sql-rollback-reader-position-before-01.json`, `sql-rollback-reader-position-before-02.json`, `sql-rollback-reader-position-after-01.json` | Retained initial partial output; 120-case baseline with 72 failures and corrected full comparison |
| `sql-result-sibling-after-01.json`, `sql-result-sibling-temp-after-01.json` | Main/TEMP callback probes each retain one local ROLLBACK/RETURNING difference |
| `sql-result-sibling-core-after-01.json`, `sql-result-sibling-core-after-02.json` | Retained test compile failure; corrected suite passes 1,882 tests |
| `sql-result-sibling-c-after-01.json` | All 32,106 selected C observations match |
| `sql-limits-mainline-52.json`, `sql-limits-mainline-53.json` | Mainline already included; no merge required |
| `sql-result-sibling-qualification-01.json`, `sql-result-sibling-write-path-environment-01.json` | Passed selections and retained explicit-io_uring test initialization failure |
| `sql-result-sibling-qualification-02.json` | Retained zero-test selection failure before enabling the required feature |
| `sql-limits-core-clippy-audit-48.json`, `sql-result-sibling-c-sanitizer-01.json`, `sql-result-sibling-groups-01.json` | No new core lint findings, C fixture sanitizer checks and exact group coverage |
| `sql-result-sibling-qualification-03.json`, `sql-result-sibling-checkpoint-01.json` | Remaining frontend checks and committed reader-fix source, with the earlier environment failure retained |
| `sql-result-sibling-provider-preparation-01.json` | Separate provider prepared for native after-fix qualification |
| `sql-limits-mainline-54.json` | Mainline already included; no merge required |
| `sql-result-zeroblob-before-01.json`, `sql-result-zeroblob-after-01.json`, `sql-result-zeroblob-after-02.json` | Missing exports, then all 321 comparisons pass before and after fixture connection reuse |
| `sql-result-zeroblob-c-after-01.json`, `sql-result-zeroblob-qualification-01.json` | All 13,374 C observations match; binding tests and strict lint pass; SQL core unchanged |
| `sql-result-zeroblob-header-01.json`, `sql-result-zeroblob-c-sanitizer-01.json`, `sql-result-zeroblob-groups-01.json` | Header checks, C fixture sanitizer checks and complete numeric group coverage |
| `sql-result-zeroblob-capi-inventory-01.json`, `sql-result-zeroblob-checkpoint-01.json` | Export inventory, committed source and patch archives |
| `sql-result-zeroblob-provider-preparation-01.json`, `sql-result-zeroblob-native-follow-01.json` | Independent provider and serialized native queue; not passing native evidence |
| `sql-result-blob64-before-01.json`, `sql-result-blob64-after-01.json`, `sql-result-blob64-after-02.json` | Missing export, seven retained shared-setter differences, then 577 matching observations |
| `sql-result-blob-input-order-before-01.json`, `sql-result-text-input-order-before-01.json` | Direct parent regressions expose seven BLOB and five text cleanup-order differences |
| `sql-result-blob64-c-after-01.json`, `sql-result-blob64-qualification-01.json` | All 14,769 C comparisons, binding tests and strict binding lint pass |
| `sql-result-blob64-header-01.json`, `sql-result-blob64-c-sanitizer-01.json`, `sql-result-blob64-groups-01.json` | Four header checks, six C fixture sanitizer runs and 144 exact group records pass |
| `sql-result-blob64-capi-inventory-01.json`, `sql-result-blob64-checkpoint-01.json` | Updated inventory, committed frontend and patch archives |
| `sql-result-blob64-provider-preparation-01.json`, `sql-result-blob64-native-follow-01.json` | Separate provider and serialized native queue; qualification pending |
| `sql-limits-mainline-55.json` | Mainline already included; no merge required |
| `sql-result-transaction-native-result-01.json`, `sql-result-transaction-native-audit-01.json` | All 325 selected checks and 59,729 observations pass per engine; source and captured binary identities verified |
| `sql-runtime-integration-stage-01.json` | Isolated 112-patch series reconstructs the current frontend tree; four provider files staged; feature branch and active native inputs unchanged |
| `sql-remaining-limits-current-01.json` | Retained discovery interruption when release/debug SQLite instruction thresholds differ |
| `sql-remaining-limits-current-02.json` | Current value-length and both view modes match; four instruction, 24 schema-tail and 13 VALUES syntax differences remain |
| `sql-result-blob64-native-selection-02.json` | Two revalidated view modes added to the queued native gate before it starts |
| `sql-values-diagnostics-draft-01.json`, `sql-values-diagnostics-after-01.json` | Separate parser draft fixes all 13 VALUES differences; all 92 observations match both reference builds |
| `sql-limits-mainline-56.json` | Mainline already included; no merge required |
| `sql-values-diagnostics-controls-01.json` | Six new SQL regressions fail on the archived parent; all 4,473 selected C observations match after the fix |
| `sql-values-diagnostics-qualification-01.json` | Full frontend SQL, parser, logical-storage and depth-limit tests, strict lint and PostgreSQL compilation pass |
| `sql-values-diagnostics-checkpoint-01.json` | Committed parser fix, exact source identity and archived patches |
| `sql-values-diagnostics-provider-preparation-01.json` | Separate provider and 24-check native selection |
| `sql-values-diagnostics-native-result-01.json`, `sql-values-diagnostics-native-audit-01.json` | Three build steps passed; runner stopped before selected tests because four names were mapped incorrectly. Retained failure |
| `sql-values-diagnostics-native-selection-repair-01.json` | Corrected `from`/`with` mappings verified against the captured binary; all 24 checks and 4,473 observations preserved with unchanged deadlines |
| `sql-values-diagnostics-native-result-02.json`, `sql-values-diagnostics-native-audit-02.json` | Both engines pass all 24 checks and 4,473 observations, strict owned lint, all 56 terminal rows and source/artifact verification |
| `sql-limits-mainline-57.json` | Mainline already included; no merge required |
| `sql-runtime-integration-stage-02.json` | Updated 113-patch series reconstructs the VALUES checkpoint tree; feature-branch source and native inputs remain unchanged |
| `sql-result-sibling-native-result-01.json`, `sql-result-sibling-native-audit-01.json` | Both engines pass all 115 selected checks and 4,230 observations, plus strict lint; all 238 terminal rows and source identities verified |
| `sql-result-zeroblob-native-result-01.json`, `sql-result-zeroblob-native-audit-01.json` | Both engines pass all 11 selected checks and 1,702 observations, plus strict lint; source and captured binary identities verified |
| `sql-bind-blob64-before-01.json`, `sql-bind-blob64-before-02.json`, `sql-bind-blob64-before-03.json` | Missing wide binding export and rejected-input destructor differences, with agreeing SQLite reference builds |
| `sql-bind-blob64-after-01.json`, `sql-bind-blob64-qualification-01.json` | All 4,098 C observations, binding tests, strict lint, typed headers and C fixture sanitizer checks pass |
| `sql-bind-blob64-capi-inventory-01.json`, `sql-bind-blob64-checkpoint-01.json` | Updated API inventory, committed source identity and archived patches |
| `sql-bind-blob64-provider-preparation-01.json`, `sql-bind-blob64-native-follow-01.json` | Separate provider and serialized 30-check native gate; qualification pending |
| `sql-limits-mainline-58.json` | Mainline already included; no merge required |
| `sql-runtime-integration-stage-03.json` | Updated 114-patch series reconstructs the BLOB64 binding checkpoint; root source and active native inputs unchanged |
| `sql-result-blob64-native-result-01.json`, `sql-result-blob64-native-audit-01.json` | Both engines pass all 85 selected checks and 4,134 observations, plus strict lint; all 178 terminal rows and source identities verified |
| `sql-bind-value-before-01.json`, `sql-bind-value-before-02.json` | Retained invalid NULL-value-pointer reference crash, then corrected 9,577-observation baseline with missing candidate export |
| `sql-bind-value-after-01.json`, `sql-bind-value-after-02.json` | Value-copy cases and expanded table writes/readback pass; all 17,707 selected observations match with unchanged controls inherited |
| `sql-bind-value-qualification-01.json`, `sql-bind-value-groups-01.json` | Binding tests, strict lint, typed headers, C fixture sanitizers and exact group coverage pass |
| `sql-bind-value-capi-inventory-01.json`, `sql-bind-value-checkpoint-01.json` | API inventory, committed source identity and patch archives |
| `sql-bind-value-provider-preparation-01.json`, `sql-bind-value-native-follow-01.json` | Separate provider and serialized 50-check native gate; native qualification pending |
| `sql-runtime-integration-stage-04.json` | Verified 115-patch reconstruction of the value-binding checkpoint; root source and native inputs unchanged |
| `sql-runtime-integration-preflight-01.json` | Existing 89-patch checkout verifies and incremental patch passes `git apply --check`; integration still waits for native gates |
| `sql-bind-blob64-native-result-01.json`, `sql-bind-blob64-native-audit-01.json` | RocksDB passes 30 checks and 4,098 observations; Masstree passes 29 and 4,097 with one catalog-initialization BUSY. Both strict lint runs pass |
| `sql-bind-blob64-native-failure-01.json`, `sql-bind-blob64-native-failure-archive-01.json` | Original failure and 52-file history retained; original history remains unchanged |
| `sql-bind-blob64-busy-diagnostic-01.json` | Thirty fresh diagnostic attempts pass with the captured library; the original cause remains unresolved |
| `sql-bind-blob64-native-reviewed-01.json` | Latest selection preserves every parent mode and adds 20 value-binding modes; parent result stays failed |
| `sql-bind-value-native-result-01.json`, `sql-bind-value-native-audit-01.json` | Both engines pass all 50 checks and 17,726 observations, strict owned lint and all 108 terminal rows; parent initialization failure stays open |
| `sql-runtime-integration-land-01.json` | Verified 115-patch/four-provider integration and source identities; retained parent failure and repeated selection recorded |
| `sql-limits-mainline-59.json` | Mainline already included; no merge required |
