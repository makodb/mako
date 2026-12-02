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
