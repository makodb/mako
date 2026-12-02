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
cases. Logical storage coverage remains required.

`sql-trusted-schema-reference-01.json` adds 55 pragma parsing/qualification
scenarios, 12 retained-program scenarios and 12 nested-view/trigger scenarios.
Changing trusted_schema invalidates retained programs even when the value stays
the same. Persistent views and triggers enforce access checks before WHERE 0 or
WHEN 0 can remove their bodies. TEMP objects retain the reference exemption.
