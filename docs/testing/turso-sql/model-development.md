# Develop SQL against the logical storage model

For routine edits after frontend and SQLite setup, run `bash ci/sql.sh dev
<test-filter>` inside the build container. Omit the filter for the SQL and C API
component batch. This uses the production adapter over the shared KV mock,
retains one Cargo feature configuration, and fails if no tests match. It reuses
the installed frontend and oracle; patch reconstruction, lint and native tests
belong to checkpoint commands. See [setup and commands](../../../sql/README.md).

Use [fast C fixture comparisons](#fast-c-fixture-comparisons) for C programs
compiled against both SQLite and the Mako adapter.

The mock implements `mako_kv::Backend` and `Session` in
`crates/mako-kv/tests/support/memory_backend.rs`. `Database::new` accepts this
provider through the same interface as the runtime. The path under test is
Turso, the production SQL adapter, logical trees, staged transactions, then
MemoryBackend. No Mako process, native storage engine or RPC is needed.

Recent retained runs separate the costs. The first TEMP-destination backup
regression took 2.94 seconds overall, including 2.72 seconds of compilation and
0.04 seconds executing the failing test. The preceding component checkpoint
passed 114 tests in 34.28 seconds of execution; compilation and lint brought
the command to 127.79 seconds. These are different selections, not a measured
speedup for equivalent coverage. The subsequent native/TEMP destination checks
are recorded in the [backup evidence](catalog-transfer.md#native-and-temp-backup-destinations).

A later native-page backup regression took 2.55 seconds to compile and
0.58 seconds to execute through `dev`. That test uses local native SQLite
files, without a Mako process. The corresponding 120-test adapter/C API
component batch took 16.42 seconds to execute and 47.41 seconds including
builds and strict lint. Two targeted real-Mako checks took 130.88 seconds
including their separate native build. These selections exercise different
contracts; they are scheduling measurements, not equivalent-coverage benchmarks.

The development command's warm check passed
`backup_temp_source_copies_raw_tables_indexes_and_schema` in 1.33 seconds
overall. It also propagated the unfinished TEMP-destination regression's
failure and rejected a filter matching no tests. Bash syntax validation passes.

Patch 0124 moves the existing in-memory backend into
`testing/logical-model/mod.rs` in the pinned frontend. The logical SQL tests,
the allocation-failure target and the new C API tests share this implementation.
Patch 0125 adds the SQL corpus consumer. Patch 0126 validates the model's
structure and enables integrity checks for that consumer. The 126-patch series
reconstructs `c0454f276d7d56d43741e10d73d5b4116e624290`.

The model implements the frontend's backend, catalog, session and cursor
contracts. It provides whole-image snapshots, version validation, savepoints,
rollback, and controlled errors or I/O yields. The extraction preserves its
behavior; the qualification compares the original and extracted implementation
after formatting and removal of the new visibility annotations.

From the repository root inside the build container:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh model
SQL_BUILD_DIR=/build bash ci/sql.sh model logical_storage::logical_statement_rollback_keeps_previous_statement
SQL_BUILD_DIR=/build bash ci/sql.sh model-capi
SQL_BUILD_DIR=/build bash ci/sql.sh model-corpus
SQL_BUILD_DIR=/build bash ci/sql.sh model-corpus sqlite-sqltests/savepoint.sqltest
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-capi
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-c-fixtures
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-corpus
SQL_BUILD_DIR=/build bash ci/sql.sh storage
```

`model` now uses the focused `logical_model_tests` target. It does not compile
the unrelated integration modules. `model-capi` runs public SQLite API calls
against handles backed by the same model. Both commands accept a test-name
filter. `storage` separately checks the SQL tree implementation using its
in-memory `Read` and `Write` provider.

`model-corpus` runs ordinary `.sqltest` files through the same model. With no
paths it runs eight smoke cases for tables, indexes, schema changes, rollback,
triggers, joins, windows and integrity checks. Paths are relative to the frontend's
`sqlite/conformance` directory. The runner supports `:memory:` and isolated
`:temp:` databases, skips physical fixture generation, and enforces query
timeouts. It rejects existing SQLite file fixtures and native MVCC.

| Check | Result |
| --- | --- |
| Existing logical SQL tests in focused target | 226 passed; 22.73 seconds with serial execution and I/O yields enabled |
| New C API tests over the shared model | Three passed; 0.10 seconds |
| Original integration target | Compiles with the shared module |
| Existing statement-mark allocation failures | Six passed using the shared model |
| Corpus adapter tests | Seven passed; 0.15 seconds |
| Five new SQL corpus cases | Passed on the model, native Turso and pinned SQLite |
| Model integrity regression | Six failures reproduced before the correction; all nine integrity tests pass after it |
| Existing corpus slice plus eight smoke cases | All 352 passed on the model in 4.18 seconds |
| Three integrity SQL cases | Passed on the model, native Turso and pinned SQLite; all failed on the previous model runner |
| Shared model consumers after integrity changes | 235 logical/model tests, 31 common tests and 12 C API/model tests passed; six allocation-failure tests passed |
| Patch reconstruction and installed source hashes | Match the qualified source |

These timings exclude compilation. They do not establish an equivalent-coverage
speedup over native Mako tests. The C API cases cover schema/index/savepoint
rollback, statement failure preserving earlier transaction writes, and catalog
errors preserving data. They construct model-backed handles directly; filename
registration and external C fixtures use the production-adapter consumers below.

The original 344-case slice passed 327 cases and reported
`model integrity check disabled` for 17. Some STRICT ALTER operations require
that hook internally. Patch 0126 checks catalog ownership, stored tree kinds,
record encoding and duplicate keys in the active transaction image. It preserves
execution errors and reports structural defects without panicking. Selected-tree
checks exclude unrelated data. The frontend then checks SQL constraints and
index membership. The original 17 cases now pass; the checker does not substitute
an unconditional successful result. Fixture rejection,
native-MVCC rejection and a one-second query deadline also pass their negative
checks. The first adapter build failed on a local variable name and remains in
the evidence alongside the corrected build.

The integrity qualification also retains a test import error and two runner
setup mistakes. The first expected count omitted 31 common tests even though
every test passed. The allocation target required its `allocation_metric`
feature. The corrected run reused the passing results and ran the six allocation
cases with the required feature.

The model shares the frontend's index comparator and uses a store-wide commit
version. SQLite differential checks and independent storage tests remain
necessary. Mako integration tests establish actual conflict behavior, sharding,
durability and recovery. These mocks cover two separate interfaces; they are
not a complete replacement for the Mako service under the production SQL adapter.

`adapter-model` exercises Turso, the production SQL adapter, staging and logical
trees together. Its reusable provider lives in
`crates/mako-kv/tests/support/memory_backend.rs` and implements the public
`mako_kv::Backend` and `Session` contracts. It uses the adapter's existing
`Arc<dyn mako_kv::Backend>` parameter; no production abstraction changed.
The older private model in `crates/mako-kv/tests/staged.rs` and its fault-injection
tests remain intact.

The provider supplies scoped snapshots, catalog aliases, metadata reads,
writer admission, retained readers, connection membership, atomic completion
and injected lost commit replies. Seven KV contract tests cover these behaviors.
Five SQL cases cover tables, indexes, schema changes, reconnect, statement and
savepoint rollback, stale readers, uncertain commit and attached catalogs.
All five take 0.08 seconds after compilation; the recorded build took 1.89
seconds after editing the provider. The full `adapter-model` command took
24.48 seconds including verification of the 126-patch frontend. With the build
environment and cache already configured, use focused Cargo tests during edits:

```sh
cargo test --locked --manifest-path sql/Cargo.toml -p mako-sql \
    --no-default-features --test model failed_statement_and_nested_savepoint
```

Both new test targets pass strict owned-code Clippy. A dependency
audit excludes Mako runtime, RocksDB, Masstree and SRPC from this target.

This provider copies whole images and validates writes against a store-wide
version, so it can reject more concurrent writes than native Mako. It explicitly
supports [reader and idle connection exclusion for catalog aliases](model-readers.md).
It refuses generic reader exclusion, historical HLC reads and checkpoints.
It does not simulate networking, persistence, leases or crash recovery.
Use native tests for those contracts and to compare model behavior with Mako.
A continuation regression initially failed because a read-only transaction
discarded a predecessor's writer eligibility. The corrected model preserves
the predecessor's committed effects for the successor while leaving the
exported base unchanged. The original failed regression and the first lint
failure are retained in the qualification logs.

`adapter-model-capi` calls the public SQLite functions through the production
catalog registry. All four cases pass in 0.05 seconds after compilation. They
cover prepared statements surviving unregister/close, readonly opens, statement
and savepoint rollback, and a lost commit reply that keeps the original C handle
fenced after outcome resolution. External C fixture executables use the separate
`adapter-model-c-fixtures` command.

`adapter-model-corpus` builds the corpus tool with `--no-default-features
--features model` and selects `--backend mako-model`. The default native build
and `--backend mako` remain available. Both providers use the same query
execution, value conversion, deadlines and cleanup. Native mode records its
input history to a file; model mode uses a sink for memory/temp databases and
retains input copies and SQL histories for imported fixtures. An extraction check verifies
that this code differs only in visibility and the log writer's type. The
default native corpus and its tests compile and pass strict owned-code lint.

The original corpus model accepted isolated `:memory:` and `:temp:` databases
and rejected SQLite fixture files and Turso MVCC. Five unit tests passed, including checks
that missing provider contracts and uncertain completion are framework errors.
CLI controls confirm that a one-second deadline, fixture rejection, missing
storage contracts, MVCC rejection and unavailable file cross-checks fail the
run rather than satisfy an expected SQL error. Dependency audits for both new
consumers exclude Mako runtime, RocksDB, Masstree and SRPC. The corpus tool still
includes upstream SQLite oracle tooling.

The eight default smoke cases pass. The same 352-case slice used by the
frontend-only model runs through the production adapter in 4.79 seconds and
initially reported 349 passes and three failures. All three involve records of
1.72 or 2 million bytes that exceeded the original 1 MiB storage limit. They
pass with integrity checks on the pinned SQLite oracle. The
[chunked-record change](record-chunks.md) now passes all 352 cases through this
same adapter in 5.39 seconds. Its native qualification remains separate.
The model made these failures reproducible without starting Mako. The first corpus
build also retains two compile errors, a missing `Sync` bound on the log sink
and a moved runner argument; both are corrected.

The scheduling change also releases reader frontend checks from the BLOB native
campaign. The two use different build directories. Native campaigns remain
serialized because they share ports. Collation work follows the reader frontend
checks instead of waiting for its entire native campaign. The old idle-waiter
states were saved, and the test drivers and bounds were retained.

The retained-reader correction now passes its before/fix/after regression and
548 affected integration cases, 1,895 core tests, 18 binding tests, strict
binding lint and 335 C cases with 2,823 observations. The independent live-writer
draft passes 519 C cases and 3,127
observations. Those production drafts still need further qualification and
integration; patch 0124 changes test support only.

[model-development-logs.sha256](model-development-logs.sha256) records the
qualification evidence and preserved preparation failures. The final source
verification covers all 126 patches. The earlier 123-patch verification overlapped
installation and rejected the new files; it is retained as a failed check.

Cold captured binaries and two regenerable cache archives now reside under the
worktree's ignored `build_sql/cold-artifacts` directory. Their original `/build`
paths resolve through symlinks, and each copied file passed a content-hash check.
`sql-artifact-relocation-path-audit-01.json` records the workspace alias needed
inside a replacement build container. All 72 relocated paths also resolve on
the host. This recovered local disk space while retaining the recorded binaries.

Patches 0127 and 0128 preserve this development path while integrating the reader
rollback and collation changes. The installed frontend reconstructs
`f1ee91800d2c3714856ed06f7ef59ddbd80bc62f`. All 270 composed frontend model cases
and 12 frontend C API/model cases pass. The production adapter's eight cases
also pass. Its C API/model target now has five cases; the new case orders stored
Unicode text through little-endian, big-endian, native and aligned UTF-16
collation callbacks. All five pass in 0.08 seconds after compilation. This test
uses the actual adapter and logical trees over `MemoryBackend`, with no Mako
node or native storage engine.
The unchanged 352-case production-adapter corpus slice passes in 5.29 seconds,
and strict owned adapter/C API lint passes. The development checkout is retained
at `/build/turso-model-support-draft` for subsequent frontend work; immutable
qualification artifacts remain separate.

Patch 0129 uses the same checkout and provider for collation encoding selection.
The C API/mock suite now has six cases. Its new test changes or deletes an
unused UTF-16 registration for each built-in collation, creates a table and an
index, and checks indexed ordering. It fails on patch 0128 and passes all twelve
combinations on patch 0129. All six cases run in 0.18 seconds after compilation.
The eight adapter cases also pass.

The before-fix run exposed a build-cache collision: these C binding targets
write an unhashed `libturso_sqlite3.rlib` into a shared target directory, and a
different frontend checkout had replaced the expected artifact. Rebuilding only
the installed C binding reached the expected SQL failure without clearing the
dependency cache. Keep standalone frontend and installed-adapter C binding
builds sequential, and rebuild the binding when switching to an unchanged
checkout whose artifact was replaced. The failed build remains recorded as
`sql-collation-registry-adapter-before-01.json`.

The installed 129-patch frontend also passes the unchanged 352-case adapter SQL
slice in 6.09 seconds including process startup. Strict owned adapter and C API
lint passes. These results require no Mako node or native storage engine.

## External C fixtures over the production adapter

`adapter-model-c-fixtures` builds a test-only shared library from the
`c_fixture_model` example. It registers initialized catalogs backed by the same
`MemoryBackend` as the Rust tests. The C fixture body and observations are shared
with SQLite and native Mako. Its explicit `sqlite3_open` calls use the existing
wrapper: separate `:memory:` opens get separate catalogs, named opens share a
catalog, and configured attachment names share one backend. SQL text is not
rewritten. This does not implement production private or URI opens.

The default selection passes all 19 binding, ownership and raw-callback cases,
with 113 observations. Their model execution takes 0.40 seconds. The warm CI
command takes 27.45 seconds including source verification, compilation, oracle
validation and controls. The reference library is reused and checked against the
pinned SQLite source, header and library identity on every run. It is built when
absent. The dependency check excludes the Mako runtime, RocksDB, Masstree and
SRPC from this consumer.

A control verifies separate private catalogs, shared named catalogs and rollback
across attached catalogs. Another deliberately ignores the SQL result of an
unavailable checkpoint and emits the same observation as SQLite. The model
tracks unavailable contracts until teardown, so the runner still fails that
case. The check requires this exact failure; a compilation error or missing
observation does not satisfy the control. All eight KV contract tests and the
eight adapter plus six C API/model cases pass. Strict owned lint passes. Four
native-wrapper variants compile with strict C warnings; native execution is
not repeated for this test-support change.

To run the supported collation registration cases:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-c-fixtures \
    --specs scripts/sql/capi_collation_cases.json --suite collation-registry
```

The 69 registration cases pass through the production adapter. Adding the
`collation-index-lifetime` suite reproduces twelve known custom schema/index
failures and passes its two table-scan controls. The combined 83-case selection
runs in 2.65 seconds after compilation, with 71 passes and twelve failures.
Those failures remain required feature work; the runner does not skip them or
accept their errors. During edits, invoke `scripts/sql/build_capi_fixtures.py`
with `--backend model`, a captured model library and the pinned oracle directory
to reuse the build and avoid repeating patch-series verification.

The first CI attempt retains a strict C failure for an unused argument in the
model-only void entry point. The corrected CI run passes, and the subsequent
control run also checks all four native wrapper variants. The
[model evidence manifest](model-development-logs.sha256) records both attempts,
the model consumers, strict lint, and the complete collation comparison.


Patch 0130 uses this same mock runner for all development
comparisons. Its 83 existing registration/index cases pass, including the twelve
previously unsupported definitions. Another 24 DDL/REINDEX cases pass. Of six
new connection/reload cases, four pass and two retain the missing-collation
index-disabling discrepancy described in the [collation record](collations.md#connection-specific-schema-collations).
The full 113-case selection runs in 3.59 seconds after compilation. A whole-suite
run correctly exits with failure for the two open cases. Select
`--suite schema-collation-ddl` for the 24-case DDL matrix, or
`--suite collation-index-lifetime` for the fourteen lifetime cases.

The final maintained patch also passes the unchanged 352-case adapter corpus
slice in 6.00 seconds including process startup. Frontend component tests for
this checkpoint ran from `/workspace/build_sql/turso`, the same canonical source
path used by the adapter, to avoid duplicating builds solely because of a second
checkout path. The editable retained checkout remains `/build/turso-model-support-draft`;
its committed tree and the installed patch tree are identical.


The disabled-index development batch used this loop without starting Mako.
All 137 collation C comparisons, including 24 new cases, match SQLite in 5.11
seconds of model execution. A core edit took 53.49 seconds to rebuild; the final warm library build took
10.01 seconds.
The tests exposed schema-reset and planner-shortcut differences before broader
component checks. These timings separate compilation from execution and do not
claim equivalent coverage to native recovery tests. See the
[disabled-index record](collations.md#disabled-index-planning-state).

## Native integration from the same C fixtures

The normal development loop remains `adapter-model`, `adapter-model-capi`,
and focused SQLite comparisons through `adapter-model-c-fixtures`. Patch 0132's
213 collation cases produce 1,331 matching observations in 7.41 seconds of
model execution. Native qualification runs at integration checkpoints.

`native-c-fixtures` compiles the production library and a reusable cluster
controller once, captures their binaries, then executes the selected fixture
manifest. Adding a C suite no longer requires adding Rust test names or
rebuilding the controller. It shares the existing native test's cluster setup
and exact observation comparison. Each case owns a fresh durable cluster.
The runner stops on failure, enforces a 180-second case limit, and preserves
logs and history paths in a new output directory. Captured binaries and
shared libraries must retain their hashes throughout execution.

Inside the build container with the native link environment configured:

```sh
bash ci/sql.sh native-c-fixtures \
    --specs scripts/sql/capi_collation_cases.json --suite schema-collation-ddl
SQL_STORAGE_ENGINE=masstree bash ci/sql.sh native-c-fixtures \
    --specs scripts/sql/capi_collation_cases.json --suite schema-collation-ddl
```

For another selection from an existing captured build, call
`scripts/sql/run_capi_fixtures.py` with `--controller`, `--manifest` and a new
`--output` directory. Repeat `--suite` to select suites. With one suite,
repeat `--mode` to select its cases. This reuses the compiled SQL library,
controller, C consumers and SQLite expectations. Set `MAKO_KV_HISTORY_ENGINE`
to the captured library's engine. Independent native runs need disjoint
1,000-port ranges through `MAKO_KV_HISTORY_PORT_START`.

The controller builds on both engines and passes strict owned-code Clippy
with existing native test targets. Controls check model-manifest refusal,
unknown selections, non-finite deadlines, successful completion, stop on first
failure, and timeout cleanup of descendant processes. The shared C wrapper
also passes the model catalog/unsupported-contract controls and all four
native wrapper compile variants. Failed opens now print SQLite and retained
Mako storage errors without retrying or changing the returned status.

Native collation qualification is still incomplete. The first Masstree batch
passed five cases, then failed at the first database open in
`schema-collation/5`, before collation registration or SQL execution. Its
frozen history has eleven CRC-valid journal entries and retains the metadata
read's durable abort. Seven fresh diagnostic attempts passed; they do not
explain or close the original failure. A second Masstree batch passed 25
unattempted cases before catalog initialization reported a saved commit with
a participant completion RPC timeout. Its history is also frozen. All 213
RocksDB cases passed using unchanged captured binaries and inputs, in 52.6
minutes of execution including cluster startup and shutdown per case.
No failed history is reopened.
See [the evidence hashes](native-c-fixture-runner-logs.sha256).

The next frontend batch used the mock while those native checks ran. Locale
registration and custom DISTINCT now pass all 222 C comparisons with 1,496
observations in 8.70 seconds, plus 299 affected SQL corpus cases in 7.36 seconds.
No native cluster was needed for either edit/test loop. See the
[locale and DISTINCT checkpoint](collations.md#locale-registration-and-custom-distinct).

An additional indexed-query fault test exposed a panic in the frontend model's
comparison wrapper. The model now returns comparison errors and preserves rows
when a removal fails. The updated backend passes 279 logical tests and nineteen
C API/model tests. These include its shared sort/heap controls and a cursor
state regression. The production adapter's MemoryBackend is unchanged.

## SQLite fixtures through the KV model

`mako-model` now imports existing SQLite fixtures through the same loader as the
native corpus runner. The loader consumes the public KV backend interface.
It preserves typed values, hidden rowids, indexes, views, triggers, sequences,
page size and catalog metadata. It copies the original database and WAL before
opening a private load copy, checks source hashes around import, and refuses
source changes after caching a template.

Each model case receives its own MemoryBackend, including readonly cases. The
template is imported once and its logical objects are copied into these isolated
stores. This avoids the model's conservative store-wide version check creating
conflicts between unrelated cases. Native readonly cases still share their
immutable template through readonly SQL handles.

Use the existing generated defaults for cases that name `:default:` or
`:default-no-rowidalias:`. From the repository root inside the build container:

```sh
MAKO_SQL_CORPUS_DEFAULTS=/build/sql-corpus-default-fixtures \
    bash ci/sql.sh adapter-model-corpus sqlite-sqltests/join/default.sqltest
```

The directory must contain `database.db` and `database-no-rowidalias.db`.
Explicit fixture paths need no defaults setting. `MAKO_SQL_CORPUS_ROOT` selects
the parent directory for preserved inputs and per-case SQL traces; model mode
uses the system temporary directory when it is unset. Memory/temp-only cases
still need no fixture files or directories.

The [reader exclusion update](model-readers.md) enables rollback-journal
fixture imports and preserves their journal mode. The model can switch
between DELETE and WAL. Checkpoints remain unsupported. Corrupt files, WITHOUT ROWID imports and
other unavailable import contracts remain framework errors. Turso MVCC and
SQLite file cross-checks remain unavailable. These limitations do not waive
the corresponding SQLite compatibility requirements.

The new regression covers live WAL input, invalid UTF-8 and embedded NUL text,
indexes, views, triggers, AUTOINCREMENT, metadata, schema rollback, readonly TEMP
state and overlapping writes in independent cases. It also verifies default
fixture rowid variants, source mutation refusal and explicit unsupported errors.
The first run exposed a missing snapshot capture in the shared template-copy
routine. Each copy batch now captures its view before reading or writing.
All eight runner tests pass, as do strict owned-code model lint and the model
dependency audit. No native runtime or engine is linked into this model target.

The unchanged fixture regression that failed before the change now passes in
0.12 seconds. The eight existing smoke cases pass in 0.17 seconds. Both default
fixture variants of `innerjoin-leftjoin-where` pass in 41.37 seconds, including
13.13 and 18.86 seconds to import their 10,011 rows apiece. Templates are cached
within the runner process, so further cases reuse the import. These mock results
do not close the earlier native timeout histories.

The native runner and its test targets also compile and pass strict owned-code
Clippy with the Masstree feature enabled. No native SQL execution was needed
for this test-tooling change. The frontend remains at patch 0134. The
[fixture evidence hashes](model-fixture-logs.sha256) include the original
fixture rejection, the missing-capture regression, final checks and one
test-driver output-directory setup failure.

## Fast C fixture comparisons

After preparing Turso and running `adapter-model-capi` once, run the
following inside the build container. Names come from
[the C suite list](../../../scripts/sql/capi_cases.json).

```sh
export SQL_BUILD_DIR=/build
bash ci/sql.sh dev-c-fixtures client-data
bash ci/sql.sh dev-c-fixtures client-data string-utilities
bash ci/sql.sh dev-c-fixtures
```

The last command selects bindings, owners and raw callbacks. An unknown
suite fails. The development command always uses the frontend installed at
`build_sql/turso`, which is also the dependency linked by Cargo. It reuses
the prepared SQLite library and checks its identity. It runs the same
dependency audit, external C comparisons and positive and negative model
controls as `adapter-model-c-fixtures`. Use the checkpoint command for
patch verification and for alternate fixture specifications.

In one pair of warm runs, `adapter-model-c-fixtures --suite client-data`
took 28.270 seconds and `dev-c-fixtures client-data` took 2.612 seconds.
Cargo reported 0.33 and 0.32 seconds respectively. Both matched all
14 observations in four cases. The development run omitted reconstruction
of the 172-patch series. These wall times apply to this selection on the
development host. The [manifest](dev-c-fixtures-logs.sha256) records the
commands, model libraries, comparison reports and controls.

## Fast SQL corpus checks

After preparing the frontend, run the eight default SQL cases with
`bash ci/sql.sh dev-corpus`. To reproduce the [query-plan checks](corpus-replay.md),
run the following inside the container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-corpus \
    turso-sqltests/explain-query-plan-json.sqltest \
    --filter the-json-tree-matches-the-text-rows \
    --filter descending-index-json-ranges-show-column-value-order
```

This uses the production SQL adapter, logical trees and in-memory KV
backend. The SQL files come from the same installed checkout that Cargo
links. It requires no running Mako service or standalone SQLite oracle.
Use `adapter-model-corpus` with the same arguments to verify the pinned
series at a checkpoint. Both commands use one runner job and the same
snapshot exclusions.

| Warm run on the same two cases | Wall time | Cargo build |
| --- | ---: | ---: |
| Original checkpoint command | 26.723 s | 0.44 s |
| Development command | 0.669 s | 0.42 s |
| Checkpoint command after the change | 26.299 s | 0.38 s |

The development command reused the installed 173-patch series. The two
cases took 33 ms in the runner. These times measure a focused edit
cycle on this host. Fixture imports and execution can dominate larger
selections.

The development command reads the runner's JSON summary. Both an unmatched
filter and a skipped-only selection failed, even though the runner itself
returned success. A date-type mismatch and an unavailable recovery
checkpoint also failed. The eight defaults passed, as did all 16 UTF-16
C fixture cases and their expected positive and negative controls.
The [manifest](dev-corpus-logs.sha256) records both commands, the initial
console-based draft and the final structured checks.
