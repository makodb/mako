# SQLite function resolution and CDC regression repairs

Patch 0067 makes SQLite application callbacks take precedence over matching
builtins throughout expression compilation. Resolution keeps the distinction
between an absent registration and a deleted argument count. A deleted match
blocks builtin fallback. Aggregate discovery, star calls, HAVING, LIKE/GLOB,
constant-expression analysis and schema-expression checks use the selected
function. Other dialects retain their existing builtin-first policy.

The C registration guard now uses SQLite's builtin argument-count rules.
Registering a previously absent count while a statement runs is allowed;
replacing a matching definition is busy. Deleting an absent count does not
hide a variadic callback. The builtin metadata includes SQLite's minimum-arity
encoding for coalesce, iif, min/max and concatenation functions.

The pinned SQLite 3.50.4 reference has 342 new observations: 128 override
observations, 48 active-registration cases, 157 builtin/arity observations,
and nine schema-expression checks. The original comparison found differences
in all four groups. Three candidate builds retain the initial LIKE/GLOB
callback-count and coalesce-arity failures and their corrections. The shared
C consumer adds these observations to the preceding 178, for 520 total.

The initial regression run passed the C comparisons, binding checks, core,
extension, lifecycle and logical-storage suites, then failed three dialect
cases. The archived patch 0066 binary fails the same three cases. Patch 0068
addresses these earlier regressions separately:

- A custom dialect formats its renamed schema through its own formatter.
  SQLite keeps its exact source-token editing override.
- A CDC-enabled COMMIT opens one conditional write and one statement journal.
  The earlier path opened the journal twice and returned BUSY. An empty or
  read-only commit does not acquire a write lock for a nonexistent CDC record.
- COMMIT excludes its own CDC writer from the sibling-writer guard, then
  finishes its statement journal before committing the transaction.
- Successful asynchronous completion clears the CDC transaction ID. A new
  logical-storage history exposed an extra record in a later empty commit
  when that reset was missing.

Two new logical histories cover a suspended sibling writer, synchronous and
asynchronous completion, rollback, and refusal before commit admission. Two
native Turso cases cover read-only commit while another connection owns the
write lock and a foreign-key failure followed by a corrected commit.

The broader CDC suite also found three old fixtures that expected canonical
SQL with extra spaces. Pinned SQLite confirms the source-preserving schema
strings now used by those fixtures, including ADD/DROP COLUMN. The complete
CDC record comparisons remain intact. The archived patch 0066 binary fails
nine CDC cases, including those same three formatting expectations.

The production changes through patch 0068 have frontend tree
`c31a25e3bd36b5bcfc8d024a738b4c2febde6415`, with 1,004 frozen inputs.
The second qualification run passes all 520 C comparisons, 11 default
binding tests, one provider test, four Mako ownership tests, strict binding
Clippy and C11 syntax checks. Core passes 1,874 tests with nine existing ignores.
All 44 extension, 49 lifecycle, 177 logical-storage, 36 dialect, 82 CDC and
15 ALTER TABLE cases pass. The unchanged randomized C oracle passes 64 scenarios
against pinned SQLite 3.50.4 with seed `0xDEC0DE`.

The full native Turso SQL corpus run passes 24,148 cases and fails two instances
of the same `if`/`iif` argument-count fixture, with 873 existing skips. That
fixture expects `-1` and skips SQLite because SQLite returns `-4`. Pinned
SQLite 3.50.4 confirms `-4`. Patch 0069 changes those expectations and removes
the SQLite skip. Both corrected cases pass with the exact unchanged executable.
The original full-run failure remains recorded; coverage comprises its 24,148
unchanged passing cases and the two corrected cases.

Patch 0069 changes only that upstream fixture. Its frontend tree is
`80fcce5ff6e4a97ab83b2e19964ab1730790a835`, with 1,006 frozen inputs.
The third frontend record inherits the second run after checking the complete
tree difference and every production source and executable identity.

The first native Mako run passes five cases, then fails the standalone C
consumer. Mako's typed-error SQLite dialect wrapper omitted the new
`application_functions_override_builtins` delegate. Registrations succeeded,
but SQL retained the trait's builtin-first default. The failed executable,
production library, C consumer, partial output and database history are
archived. The wrapper now delegates that policy to `SqliteDialect`. Four
Mako ownership tests and strict SQL/C-binding Clippy pass after this fix.
The corrected native gate passes on RocksDB and Masstree. Each engine passes
six fresh-process cases, including the standalone production C consumer with
all 520 observations matching the pinned SQLite reference. Four Mako ownership
tests, strict Clippy, C/C++ header checks and the production dependency audit
also pass. The failed run remains recorded separately. All Turso sources and
corpus fixtures are unchanged by the delegate.

Five additional native CDC transaction histories and strict SQL Clippy pass
on both engines against 1,007 frozen source inputs. Production code matches
the corrected C gate. The histories establish that:

- COMMIT refuses a suspended sibling writer, then publishes exactly one CDC
  commit record when that writer finishes. Later empty commits and rollbacks
  add neither data nor records.
- A deferred foreign-key failure returns extended code 787 and leaves the
  transaction open without a commit record. Correcting the row commits once.
- Empty and read-only transactions finish while another connection owns a
  writer, in both WAL and rollback policies.
- A blocked rollback-policy commit removes its attempted CDC record. Retrying
  after the reader leaves publishes one record with the changed row.
- A lost commit reply retains its original Mako transaction identity. SQL stays
  fenced before and after resolution, and a new connection sees one committed
  row and one CDC commit record.

These are focused native composition checks. They do not replace the broader
SQL corpus or distributed crash/recovery qualification.

Evidence under `/build/logs`:

- `sql-capi-function-flags-baseline-05.json` retains all 400 discovery
  observations, including the 58 function-flag cases outside this patch.
- `sql-capi-function-resolution-candidate-03.json` and
  `sql-capi-function-resolution-shared-baseline-01.json` preserve the passing
  original and shared 342-observation comparisons.
- `sql-capi-function-resolution-core-failed-01.json` and
  `sql-capi-function-resolution-dialect-baseline-01.json` retain the dialect
  failure and unchanged-binary comparison.
- `sql-dialect-regression-candidate-failed-01.json`, `02.json` and `03.json`
  retain the successive CDC failures, sources and executables.
- `sql-dialect-cdc-baseline-01.json` retains the old CDC suite result.
- `sql-cdc-schema-text-sqlite-reference-01.json` records SQLite's schema strings.
- `sql-dialect-cdc-repair-patch-01.json` records patch 0068 and its source tree.
- `sql-capi-function-resolution-inputs-02.json` records the production source set.
- `sql-capi-function-resolution-inputs-03.json` and
  `sql-capi-function-resolution-qualified-03.json` record the fixture-only
  continuation and inherited component checks.
- `sql-capi-function-resolution-corpus-failed-02.json` retains the full-run
  result and its executable.
- `sql-capi-function-arity-list-reference-01.json` records the pinned SQLite
  argument counts.
- `sql-capi-function-resolution-corpus-qualified-03.json` records the two
  corrected cases and inherited corpus coverage.
- `sql-capi-function-resolution-qualified-02.json` records the passing frontend
  gate and exact source, library, executable and log identities.
- `sql-capi-pinned-oracle-qualified-07.json` records the randomized comparison.
- `sql-capi-function-resolution-native-rocksdb-failed-03.json` and
  `sql-capi-function-resolution-native-preserved-03.json` preserve the missing
  delegate failure and exact artifacts.
- `sql-capi-function-resolution-qualified-04.json` records the fixed delegate
  and fresh Mako unit/Clippy checks, with unchanged Turso checks inherited.
- `sql-capi-function-resolution-native-qualified-04.json` records both native
  engines against the same 1,006 source inputs.
- `sql-cdc-composition-qualified-01.json` records the five native CDC histories
  and strict Clippy on both engines.
- `sql-capi-function-flags-baseline-06.json` confirms 18 remaining differences
  in 58 determinism/access observations after the current patches.
- `sql-function-schema-reopen-reference-01.json` records 120 pinned SQLite
  schema-reopen observations for the next flag work. Missing callbacks and
  callbacks registered with different flags have different outcomes.

Function flags, encoding preferences, aggregate/window callback registration,
private/URI opens, C attachment configuration and the wider SQLite application
API remain incomplete. Full Mako SQL corpus and recovery qualification also
remain open.

## Deterministic callbacks and schema-cache timing

Patch 0070 carries the C registration's `SQLITE_DETERMINISTIC` flag into the
selected callback. Generated columns, expression indexes and partial indexes
resolve functions through the connection's registration table. Structural
schema parsing can retain an unavailable function, while a nondeterministic
registration in a newly loaded generated/indexed schema reports corruption.
Changing a registration does not force an already cached schema to reload.
A schema change on another connection triggers validation when execution
checks its cookie. Failed name lookup can refresh the cache during preparation.
The current-time keywords also resolve application overrides, including their
result type and nullability.

A failed logical schema load remains marked until it succeeds. Later statements
that use that catalog retry the load during preparation, including when its
cookie has not changed. Successful reload retranslates the statement against
the new schema. Constant queries still work. Registering the missing
deterministic callback or dropping the invalid object on another connection
repairs the schema. Detach clears the marker before its database ID is reused.

The shared fixture adds 416 pinned SQLite 3.50.4 observations. It covers 19
constant-evaluation and basic DDL checks, 90 schema-reopen steps, 102 cached-schema
and failed-load repair steps, 192 DDL and row-result checks across eight callback
names, and 13 foreign DDL lookup steps. The original 520 checks also pass.
Native C modes run separately so their histories and outputs remain distinct.

The final frontend gate passes all 936 C comparisons, 11 binding tests, one
provider test, four Mako ownership tests, strict Clippy, 1,874 core cases with
nine existing ignores, 44 extension cases, 49 lifecycle cases, 177 logical
cases, 36 dialect cases, 82 CDC cases and 15 ALTER TABLE cases. The full native
Turso SQL corpus passes 24,150 cases with 873 existing skips, and all 64
randomized C oracle scenarios pass. These are frontend results, separate from
native Mako storage qualification.

Both RocksDB and Masstree pass all 11 fresh-process C cases, all 936 shared
observations, four ownership tests, strict Clippy, C/C++ header checks and the
production dependency audit. The final source tree is
`49db1d39fa1257384435c4a05e53f7ea414517f9`, with 1,013 frozen source inputs.

The preceding failures remain preserved:

- The first broad regression run passes the original 520 C checks, binding and
  ownership tests, 1,874 core tests, 44 extension tests and 49 lifecycle tests,
  then exposes four logical-storage regressions. The repair restores page-size
  failure checks, idle schema lookup refresh and main-catalog table functions.
- The next run passes 176 logical cases and stops at an older assertion that
  expected a dropped cached table to fail during preparation. Pinned SQLite
  accepts preparation and fails at the first step. The corrected test checks
  both phases, and the shared C lookup fixture preserves the reference behavior.
- The first full corpus run passes 24,148 cases and retains two window-function
  diagnostic failures, with 873 existing skips. A six-line validation-order
  guard restores window-error precedence without changing either fixture.
- Native run 03 fails on RocksDB after passing the basic and DDL modes. Following
  a corrupt schema load, the next prepare incorrectly succeeds and fails only at
  step. The failed-load marker and 12 additional observations address this
  timing and both repair paths. Its exact executable, library, C consumer,
  partial output and 52-file history remain archived. Masstree did not run.

Evidence under `/build/logs`:

- `sql-capi-function-determinism-candidate-qualified-03.json` records the first
  372 matching schema/DDL comparisons.
- `sql-function-determinism-fixture-qualified-03.json` records the expanded 416
  shared C observations against SQLite and the preceding standalone frontend.
- `sql-capi-function-determinism-regression-core-failed-01.json` and
  `sql-capi-function-determinism-logical-failed-04.json` retain the logical
  regressions and error-timing assertion with their exact executables.
- `sql-function-schema-lookup-reference-02.json` records lookup, cookie-wrap
  and deferred-error behavior. `sql-schema-failed-load-reference-01.json`
  records the failed-load and repair cases.
- `sql-capi-function-determinism-corpus-failed-02.json` retains the window
  diagnostic failure. `sql-function-window-schema-baseline-01.json` records
  both messages; `sql-capi-function-determinism-patch-02.json` records the fix.
- `sql-capi-function-determinism-native-rocksdb-failed-03.json` and
  `sql-capi-function-determinism-native-preserved-03.json` retain the native
  schema-cache failure and original history.
- `sql-capi-function-determinism-patch-03.json` identifies the final packaged
  frontend tree. `sql-capi-function-determinism-final-inputs-04.json` freezes
  the 1,013 inputs for final frontend and native checks.
- `sql-capi-function-determinism-final-qualified-04.json` records the passing
  frontend gate and exact source, library, binary and output identities.
- `sql-capi-function-determinism-corpus-qualified-04.json` records the complete
  unchanged corpus; `sql-capi-pinned-oracle-qualified-10.json` records the 64
  randomized C scenarios.
- `sql-capi-function-determinism-native-qualified-04.json` records both native
  engines, their exact binaries, all C observations and the required preceding
  qualifications.
- `sql-capi-function-determinism-orchestration-failed-01.json` records a fixture
  summary filename mistake that stopped qualification before corpus/native
  execution. `sql-function-determinism-fixture-record-repair-01.json` records
  the separately restored summaries. Original source, binaries and outputs
  were retained.

Access-policy flags, encoding preferences, aggregate/window callbacks, private
and URI opens, C attachment configuration, the full Mako SQL corpus and the
remaining recovery/packaging gates still require work.

The next access-policy reference, `sql-function-access-origin-reference-01.json`,
records 192 scenarios, 600 SQL observations and 192 direct-call controls. TEMP
objects permit the tested callbacks even with DIRECTONLY or trusted_schema OFF.
Main and attached schemas enforce those restrictions. DEFAULT definitions can
be created before their evaluation is refused; generated columns, indexes and
CHECK definitions reject disallowed callbacks during preparation. View checks
also run when the caller selects a constant or uses WHERE 0. The standalone
main/TEMP subset retains 111 differences in 400 SQL observations across 128
scenarios in `sql-function-access-origin-comparison-02.json`. Attached cases
are excluded because that C frontend rejects ATTACH setup. These records define
remaining work, not qualified Mako support.

`sql-schema-failed-load-queries-reference-01.json` and its candidate record
check constant views, EXPLAIN, table_info and optimized-away row reads after a
failed schema load. The standalone frontend matches all eight error-timing
cases. The later logical model qualification below covers 16 query/repair
scenarios; native coverage of these additions remains required.

`sql-trusted-schema-reference-01.json` adds 55 pragma parsing/qualification
scenarios, 12 retained-program scenarios and 12 nested-view/trigger scenarios.
Changing trusted_schema invalidates retained programs even when the value stays
the same. Persistent views and triggers enforce access checks before WHERE 0 or
WHEN 0 can remove their bodies. TEMP objects retain the reference exemption.

## Access-policy draft

The first draft keeps DIRECTONLY and INNOCUOUS with each selected callback and
reports them in function_list. trusted_schema is a connection setting that
invalidates prepared programs without discarding a previously loaded schema.
View and trigger calls are checked before optimization, including constant
projections and false predicates. The extension registration ABI is unchanged.

`sql-function-access-candidate-recorded-01.json` preserves the draft source and
library. `sql-function-access-origin-comparison-03.json` retains 86 differences
in the 400-observation main/TEMP matrix. Of these, 11 concern evaluation of an
unused view result; the remaining differences concern schema expressions whose
owner context is still being implemented. `sql-trusted-schema-comparison-01.json`
finds no code/row/step differences in 68 scenarios. Error text and reprepare
counters were excluded from that comparison. Attached catalogs are excluded
because the standalone C frontend rejects their setup.

`sql-trusted-schema-cache-reference-01.json` records cold versus cached generated,
index, CHECK and DEFAULT schemas. After trusted_schema becomes OFF, a cached
STORED value can still be read, while callback evaluation is refused. A cold
schema containing the same disallowed generated/index/CHECK callback reports
corruption during preparation. DEFAULT callbacks are checked on evaluation.

`sql-schema-no-rows-qualified-01.json` records the passing logical model test
for 16 no-row query/repair scenarios. The next access draft adds DDL and loaded
schema checks. It still needs evaluation contexts, full regression and native
qualification. No access-policy support is claimed from these partial drafts.

The second draft is retained in `sql-function-access-candidate-recorded-02.json`.
Its origin comparison `sql-function-access-origin-comparison-04.json` has 21
remaining differences: 10 default-access observations and 11 unused view result
callbacks. `sql-trusted-schema-comparison-02.json` still matches 68 scenarios.
`sql-trusted-schema-cache-comparison-01.json` matches all five cold generated,
index and CHECK schemas, while seven cached/default scenarios still differ.
The next change must carry catalog ownership through actual schema-expression
evaluation, including NOT NULL replacement and foreign-key SET DEFAULT.


## Access-policy runtime checks and C fixture

The third draft threads catalog ownership through DEFAULT evaluation, generated
columns, CHECK constraints, expression-index keys and partial predicates. It
also covers NOT NULL replacement defaults and foreign-key SET DEFAULT. SELECT
checks referenced virtual generated columns before optimization. UPDATE checks
generated expressions even when the changed column does not require their value.
Index and CHECK evaluation retain the existing affected-column selection.

`sql-function-access-candidate-recorded-03.json` preserves that source and
library. All 270 cached-schema scenarios match SQLite in
`sql-cached-function-access-comparison-01.json`. The 12 cold/cached histories
expose five error-code differences: runtime validation can report an unsafe
callback before the unvalidated schema reports corruption. These failures remain
in `sql-trusted-schema-cache-comparison-02.json`.

The fourth draft checks an unvalidated owning schema before returning a
use-time access error. Loaded schemas keep their previous validation status.
It also removes unused simple scalar projections after view access checks.
`sql-function-access-candidate-recorded-04.json` identifies the library and
source. All 400 origin observations, 270 cached scenarios, 12 cold/cached
histories and 68 setting/nested-object scenarios match in origin comparison06,
cached comparison02, schema-cache comparison03 and trusted-schema comparison04.
The latter comparisons exclude diagnostic text and reprepare counters; they do
not establish exact diagnostic or counter compatibility. The 400-observation
origin comparison includes callback counts.

`sql-function-access-fixture-qualified-01.json` records the same compiled C
consumer against SQLite 3.50.4 and Turso: 528 origin observations including
128 direct-call controls, 810 cached-state observations and 60 reopen/repair
observations. The consumer preserves callback counts where the reference
recorded them. Three new fresh-process native cases run these groups through
Mako's production shared library. Their native qualification is still pending.

Patch 0071 records frontend tree `9a34bd1eb4be24d42f9c01b9abb97c613546170b`.
`sql-function-access-patch-01.json` verifies the package, and
`sql-function-access-regression-inputs-01.json` freezes 1,024 inputs for the
broader regression run. No native or full compatibility claim follows from
these standalone results.

`sql-unused-projection-comparison-01.json` retains eight differences in 40
additional callback-count probes, covering unused results with ORDER BY,
ordinary CTEs, UNION ALL and scalar subqueries. The simple projection change
does not resolve those cases. Attached-catalog access, remaining builtin access
flags, full application compatibility and recovery gates also remain open.


The first broad gate passed in `sql-function-access-regression-qualified-01.json`:
936 retained C observations, binding 11, provider 1, Mako ownership 4, strict
binding Clippy, core 1,874 with nine existing ignores, extensions 44, lifecycle
49, logical-storage 178, dialect 36, CDC 82 and ALTER 15. It freezes the preceding
`9a34bd1e` tree; it does not qualify later corrections.

`sql-function-access-edges-reference-01.json` adds 186 MAIN/TEMP scenarios for
indexes on virtual columns, generated-column dependency chains, NOT NULL
replacement defaults and foreign-key SET DEFAULT. Candidate04 has 22 differences:
ten access-policy results and twelve callback counts. Candidate05 fixes the
access-policy results and indexed reads, leaving eight callback-count differences
for DELETE RETURNING with virtual-column dependencies. Both comparisons and
libraries are preserved.

Candidate06 matches all 186 scenarios, including callback counts and resulting
table state. An index on a virtual column is now recognized as a column index,
and virtual-column access checks run when code computes the value. Reading the
value already stored in an index needs no callback. UPDATE's replacement-default
path also checks the owning schema. DELETE reads each OLD column as a column
expression, including repeated virtual dependencies. The earlier 400 origin,
270 cached, 12 reopen and 68 setting/nested-object comparisons still match.

`sql-function-access-candidate-recorded-06.json` retains the current library and
source. `sql-function-access-edges-comparison-03.json`, cached comparison04,
schema-cache comparison05, trusted-schema comparison06 and origin comparison08
record its comparisons. `sql-function-access-patch-02.json` identifies the
updated package at `dcdc401313ccd76debcf70a2ce86a335002ef5d1`. The C fixture adds
372 edge observations to its preceding 1,398. A fourth native case runs them;
fixture02 and regression02 pass at this source. The full corpus then exposes
118 window-query failures, with 24,032 passes and 873 existing skips.
`sql-function-access-corpus-failed-01.json` preserves the runner and logs.
Native qualification has not started.


Candidate07 marks all selected inputs of generated window subqueries as used.
The window VM consumes them by position, without the normal outer name-binding
pass that populates column-use masks. It also adds a dialect policy for unused
scalar output pruning. SQLite and Mako's SQLite dialect opt in; custom dialects
keep evaluation, covered by an execution-error regression case.

`sql-function-access-patch-03.json` packages frontend tree
`2c1ee47f707b30b5a2f459cb64b01cb6a048c529`. Candidate07 retains the library
and source. Origin comparison09, cached comparison05, schema-cache comparison06,
trusted-schema comparison07 and edges comparison04 again have no differences
within their recorded scopes. Affected-window fixtures and the full frontend,
corpus and native gates are being rerun before integration.

`sql-function-access-candidate-log-correction-01.json` records an orchestration
mistake: candidate07 reused the candidate06 build-log filename. Candidate06's
original build-log bytes are unavailable. Its source, library archive, original
record and separate passing regression02 evidence remain preserved. Candidate07's
build log has a distinct copy; neither historical record has been rewritten.


The window repair passes all 833 cases in the affected upstream files, including
all 118 earlier failures. `sql-function-access-windows-qualified-02.json` records
the same execution after correcting a result parser that incorrectly required
a skipped-count field even when there were no skips. The parser failure remains
preserved; the tests were not rerun to replace that evidence.

`sql-function-access-fixture-qualified-03.json` passes all 1,770 observations on
both pinned SQLite and the current standalone frontend. Regression03 passes the
936 retained C observations, binding 11, provider 1, ownership 4, strict binding
Clippy, core 1,874 with nine existing ignores, extensions 44, lifecycle 49,
logical-storage 178, dialect 36, CDC 82 and ALTER 15. It freezes 1,026 source
inputs at `2c1ee47f707b30b5a2f459cb64b01cb6a048c529`. The 64 randomized C
scenarios also pass in `sql-capi-pinned-oracle-qualified-12.json`. Full corpus02
and native01 qualification are still required before integration.

The next projection checkpoint has a broader preserved baseline.
`sql-unused-projection-comparison-02.json` records 146 observations, with 56
callback-count differences and identical rows and result codes. Replacing the
callback with one that raises an error exposes 48 success/error differences in
`sql-unused-projection-errors-comparison-01.json`. This separates unused
expression evaluation from count-only changes caused by different join or CTE
plans. These discovery cases are additional open work, not passing access-policy
coverage. Both reference libraries, scripts and frontend identity are recorded.


The corrected full corpus passes 24,150 cases with the same 873 skips in
`sql-function-access-corpus-qualified-02.json`. Native01 then times out in the
270-scenario cached-access process at the unchanged 180-second limit. The
preceding three native cases pass. No cached-access observation count can be
claimed because the test buffered C output until completion.
`sql-function-access-native-rocksdb-failed-01.json` and
`sql-function-access-timeout-preserved-01.json` retain its exact sources,
executables, production library and database history. Masstree was not started.

The test revision partitions the same 1,770 observations into 14 independent
process groups: two origin scopes, six cached-schema kinds, one reopen group
and five generated/default groups. It also streams stdout and stderr before
waiting for the C process. Future timeouts retain completed observations.
There are now 25 native cases including the preceding eleven. The per-test
limit and all semantic assertions remain unchanged.

`sql-function-access-fixture-qualified-04.json` compares both the full and split
C groups against the prior pinned SQLite observations on SQLite and Turso. Every
observation appears exactly once in the split selection. Only the access C
consumer, its data header and the native test module changed.
`sql-function-access-regression-qualified-04.json` records that test-only
inheritance from frontend03 and corpus02, plus the new C fixture and syntax
checks. Native02 now qualifies all 25 cases and 2,706 total C observations
on each engine. Both engines also pass four ownership tests, strict Clippy,
C/C++ headers and the production dependency audit. The aggregate record is
`sql-function-access-native-qualified-02.json`, bound to 1,026 source inputs
and frontend tree `2c1ee47f707b30b5a2f459cb64b01cb6a048c529`.
Partitioning is not a production performance fix or a complete compatibility
claim. The earlier timeout and window failures remain preserved.

The next checkpoint is being developed in a separate frontend checkout while
the qualified patch 0071 source remains unchanged. Projection candidate02 is
tree `7726300e8456cdaff2d5e628adba237ce3c280ef`. It handles ordered scalar
outputs, UNION ALL, single-use nonmaterialized CTEs and unused scheduled scalar
subqueries. The 146-observation comparison drops from 56 to 14 count differences;
the erroring-callback comparison drops from 48 to eight success/error differences.
Neither comparison introduces a new mismatch. Shared CTEs, nested demand and
outer sort elision still need work. Its full SQL regression is running; this
draft is excluded from patch 0071 qualification and integration.

Patch 0071 is now committed as `c5e51e3b7` and integrated as `58cd705af`.
`sql-capi-root-integration-source-06.json` verifies all 1,026 tested source
hashes in the integration. Mainline check55 records a no-op merge at
`ad12db5ee44e65f4ed26704054bb92e2a2c49ccb`.

Projection candidate02 subsequently passed 1,770 access observations and the
complete native Turso corpus, 24,150 passes and 873 existing skips. Candidate03
had a compile error in a slice pattern. Candidate04 corrected it and added a
statement-wide union of shared CTE column demand plus propagation through plain
nested projections. It reduced the original erroring-callback comparison to
two differences. Candidate05 addressed outer sort elision, but the expanded
ordering matrix caught four new window-input mismatches, including two cases
where an expected error disappeared. All candidate source and build records
remain preserved; the failing window behavior was not integrated.

Candidate06 carries tree `b5d6ced660fc5fc6bc1e14540421a20766acb888` and is
packaged as patch 0072 on `feature/turso-sql-projection`. Its traversal preserves
generated window inputs. It also handles single-row aggregate ordering intent,
ordered UNION ALL and shared CTE sorts only when every consumer permits their
removal. The original value and error matrices, 120 CTE/nesting controls and
220 ordering controls contain 632 observations. All rows and result codes match.
The error matrix and ordering controls match callback counts too. Six original
value observations and sixteen CTE controls still have count-only differences.
Those 22 observations remain open discovery evidence.

`sql-projection-fixture-generated-01.json` records the 610 exact observations
selected for the shared C fixture and lists every excluded count-only case.
`sql-projection-fixture-qualified-01.json` checks six groups against pinned
SQLite 3.50.4 and the candidate06 standalone library. The native consumer adds
six fresh-process cases using the same fixture. Draft regression02 now passes
all 1,770 retained access observations, the full 24,150-case SQL corpus with
873 existing skips, core 1,874 with nine existing ignores, bindings 11,
provider 1, extensions 44, lifecycle 49, logical storage 178, dialect 36,
CDC 82 and ALTER 15. `sql-projection-draft-regression-qualified-02.json`
records exact sources, binaries and logs. Packaged regression01 passes the
retained 936 C observations, binding/provider tests, four ownership tests
and strict Clippy. Fixture02 checks all 610 projection observations against
the packaged library and the unchanged pinned reference.

`sql-projection-native-qualified-01.json` records both storage engines.
Each passes 31 fresh-process cases and 3,316 exact C observations, four
ownership tests, strict Clippy, C/C++ headers and the production dependency
audit. Its 1,029 frozen inputs preserve the packaged frontend tree. The
22 count-only differences, earlier distributed timeout and remaining
SQL/application compatibility gates remain open.


## Ordinary aggregate callbacks

Patch 0073 bridges SQLite step/final callbacks through owned native Rust
aggregates. Registration and per-group context have separate lifetimes.
Explicit finalization invokes the finalizer once, including on empty input.
Aborted cleanup invokes it only after a positive context-size request, even
if allocation fails. Finalizer results during cleanup do not replace the
original error. Callback interruption is checked before another step or row.

The shared aggregate fixtures retain 45 grouping/error observations, 25
ownership, 33 replacement, 27 registration/access and 11 typed-value checks.
Their records are `sql-capi-aggregate-fixture-qualified-02.json`,
`sql-capi-aggregate-lifecycle-fixture-qualified-01.json` and
`sql-capi-aggregate-values-fixture-qualified-01.json`. Types include UTF-8,
embedded NUL, empty text/blob and discarded step results. All use pinned
SQLite 3.50.4 and contain explicit reference assertions.

The initial comparisons exposed lost out-of-memory codes and premature
constant-function errors when WHERE or FILTER supplied no aggregate input.
The patch preserves SQLITE_NOMEM, caches constant function results after their
first use and honors explicit per-use evaluation. Five of the 12 new SQL
cases fail before the fix in `sql-capi-aggregate-constant-baseline-01.json`.
Candidate06 then failed one custom-type array decoder case in its full run.
`sql-aggregate-draft-regression-failed-01.json` retains that source and runner.
Candidate07 fixes the decoder guard and passes 24,162 SQL cases with 873
existing skips, core 1,874 with nine existing ignores, binding 11, provider 1,
extensions 44, lifecycle 49, logical storage 178, dialect 36, CDC 82 and ALTER
15 in `sql-aggregate-draft-regression-qualified-02.json`.

The first package gate stopped at strict Clippy after passing its C and unit
checks. Candidate08 adds callback transmute types and simplifies an existing
URI match. `sql-aggregate-package-qualified-02.json` passes the component
checks. `sql-aggregate-native-qualified-01.json` records both engines with
38 fresh-process cases and 3,457 exact C observations each, plus four ownership
tests, strict Clippy, C/C++ headers and production dependency checks.

The later `sql-capi-aggregate-allocation-01.json` adds 32 SQLite controls and
16 ordinary aggregate comparisons. Candidate08 makes an extra cleanup
finalizer call after errors without a positive context-size request. The
shared `sql-capi-aggregate-allocation-fixture-failed-01.json` reproduces exactly
nine failures and seven controls. Candidate09 fixes the two binding files;
`sql-capi-aggregate-allocation-fixture-qualified-02.json` passes all 16 cases.
Its final tree is `2d6b4eb9d9bd62b6db029364ce11e62c8770c987`.

`sql-aggregate-regression-c-qualified-03.json` repeats all 3,316 retained C
comparisons on candidate09. `sql-aggregate-package-qualified-03.json` passes
all 157 aggregate comparisons, binding 11, provider 1, Mako ownership 4 and
strict binding/Mako Clippy and C syntax. The exact binding delta from
candidate08 is retained by `sql-capi-aggregate-patch-03.json`. Core and runtime
sources are unchanged; scalar context initialization also sets the new field.

`sql-aggregate-allocation-native-qualified-01.json` freezes 1,044 source inputs
and repeats all eight affected aggregate process cases and 157 observations
on each engine, plus ownership, strict Clippy, headers and production dependency
checks. The other 31 native cases retain their full-run evidence from
candidate08. The default suite now lists 39 cases. These are separate full-run
and corrective-run records, not a claim that all 39 ran on candidate09.

Window support remains open. `sql-capi-window-comparison-01.json` records
30 reference scenarios and the current stub aborting on registration.
`sql-capi-window-registration-01.json` captures all 16 callback-presence
combinations in SQLite. The earlier 22 projection callback-count differences,
distributed timeout and broader SQL/application/recovery gates remain open.
