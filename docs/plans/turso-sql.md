# Turso SQL processing over Mako

Use Yesquel's separation of SQL processing from transactional storage. Turso
parses, plans, and executes SQL. Mako owns distributed key-value data,
concurrency control, sharding, replication, durable commit, and recovery.
Replace Turso's persistent table and index backend above its pager. Ordinary
SQL tables must use Mako transactions directly.

The existing RocksDB-compatible API remains supported. Both APIs will share
one supported transaction interface and the existing Mako runtime. New logic
is Rust. The target is full SQLite SQL compatibility and compatibility
with the supported application API. We exclude [nine application functions](../testing/turso-sql/c-api-symbols.md#unsupported-application-functions)
because Turso's SQLite C binding lacks them. Keep these symbols unexported
and documented as unsupported on both engines.

The [serialization checkpoint](../testing/turso-sql/serialization.md)
adds the correct `sqlite3_serialize` ABI and raw record export over the shared
KV model. Nine API cases pass, including SQLite integrity checks of the output.
Eight fresh serialization histories pass across RocksDB and Masstree.
The [deserialization checkpoint](../testing/turso-sql/deserialization.md)
adds connection-local images. Backup and both image APIs still need full
qualification.

Status: implementation active; phases 0 and 1 passed. Transaction, storage,
recovery and compatibility closure remain in progress.
Branch: `feature/turso-sql`.
Mako baseline: `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.
Turso source baseline: `a574b02af3fd637a620b62525c6b62250c887654`.
The Turso revision is pinned in `dependencies/turso/pin.toml`; the unmodified
core and SQL regression suites passed with Mako's toolchain. See the
[baseline evidence](../testing/turso-sql/baseline.md).

## Development loop and test scheduling

The December 13 review found avoidable waiting between frontend development
and native qualification. Keep the full compatibility goal, but distinguish
implemented behavior, model-tested behavior, Mako integration and final
compatibility. Broad qualification must not become a prerequisite for trying
an unrelated frontend correction.

Two engine-free SQL test implementations already exist. Turso's
`testing/logical-model/mod.rs` implements `Backend`, `Catalog`,
`Session` and cursors with an in-memory transactional model. It supports
snapshot copies, version checks, savepoints and injected failures or yields.
`crates/mako-sql-storage/tests/trees.rs` supplies an in-memory implementation
of the logical tree package's `Read` and `Write` contracts. These test different
boundaries; neither alone tests their composition with the real Mako adapter.
The container commands are `bash ci/sql.sh model`, `model-capi`, `model-corpus` and
`storage`. The model command verifies the integrated patch
series; work on an unintegrated draft uses focused Cargo tests in that draft.

There is also a KV transaction model in `crates/mako-kv/tests/staged.rs`.
It implements `mako_kv::Backend` and `Session`, but is private to those tests
and does not implement every contract used by the SQL adapter. The production
`mako_sql::Database::new` already accepts `Arc<dyn mako_kv::Backend>`. No new
production abstraction is needed to substitute a test provider.

The reusable provider in `crates/mako-kv/tests/support/memory_backend.rs` now
exercises the production SQL adapter through `bash ci/sql.sh adapter-model`.
It is test-only and builds without native engine features. The initial seven KV contract
cases and five SQL cases cover scoped snapshots, catalog aliases, retained
handles, tables, indexes, schema changes, statement/savepoint rollback,
attached-catalog atomicity, conflicts and lost commit replies. Keep the older
staging model's fault-injection tests intact. The new provider uses whole-image
snapshots and conservative store-wide write validation. Catalog alias
reader and idle connection exclusion use separate Mako registries.
Checkpoints still return unsupported errors.
[Bounded model scans](../testing/turso-sql/rebuild-cost.md) reduced a
50-case development run from 227.72 to 25.14 seconds with the same SQL.

The same provider now supports `adapter-model-capi` and `adapter-model-corpus`.
Four public C API cases and five corpus adapter checks pass. The corpus's
default eight smoke cases pass. Its first 352-case slice reported 349 passes
and three large-record failures in 4.79 seconds. Records of 1.72 or 2 million
bytes exceeded the storage package's 1 MiB limit and passed the pinned SQLite
oracle. The [chunked-record change](../testing/turso-sql/record-chunks.md)
now passes all 352 cases through the production adapter in 5.39 seconds.
It stores large keys and values in bounded KV chunks, with transactional format
promotion, accounting and reclamation. Targeted native qualification passes on both engines;
the 32 MiB Mako transaction budget and full SQLite size compatibility remain open.

Compare shared contract histories with native Mako at an integration checkpoint.
The [reader exclusion checks](../testing/turso-sql/model-readers.md)
cover pending writers and retained readers under rollback journals.
Use native Mako for lease maintenance and recovery. `adapter-model-c-fixtures` now runs external C fixtures
through the production registry and KV model. Unavailable model contracts fail
the runner even when a fixture accepts their SQL error. Do not replace unsupported
operations with unconditional success or try to simulate networking, replication
and crash recovery here.

Use the following cadence for subsequent development batches:

- Use `bash ci/sql.sh dev <test-filter>` for the edit/test loop after setup.
  It tests the production adapter and C API over MemoryBackend in one Cargo
  invocation, reusing the installed frontend and SQLite oracle. Omit the filter
  for the affected component batch. Keep patch reconstruction, lint and native
  qualification at the checkpoints below; an unmatched filter is an error.
- Reproduce and fix frontend behavior with focused model, core or standalone
  C API tests. Compare SQL results and errors with the pinned SQLite oracle.
  Expand to the affected component suite after the focused test passes.
  If that suite finds a failure, rerun the failing test first after correction.
  Repeat the whole suite only when the correction affects behavior beyond that
  selection; a representation-only correction does not need another broad run.
- Use `bash ci/sql.sh dev-corpus <path> --filter <pattern>` to rerun
  individual SQL cases on the KV mock. The [focused SQL checks](../testing/turso-sql/model-development.md#fast-sql-corpus-checks)
  include empty and skipped selections. Use `adapter-model-corpus` for
  patch verification and `mako-corpus` for native integration.
- Use `bash ci/sql.sh dev-c-fixtures <suite>...` for external C comparisons
  after setup. This keeps the same model controls and checks the pinned
  oracle. The [timing comparison](../testing/turso-sql/model-development.md#fast-c-fixture-comparisons)
  shows both paths on the same four cases. Keep
  `adapter-model-c-fixtures` for checkpoint verification and custom specs.
- Share the logical model between test consumers. Patch 0124 extracts its
  implementation to `testing/logical-model/mod.rs`; all 226 existing model
  tests, three new C API tests and six allocation-failure cases pass. The
  original integration target also compiles with the shared module. Patch 0125
  adds `--backend model` to the SQL corpus runner. Patch 0126 validates model
  structure and enables its integrity hook. The 344-case existing slice and
  eight SQL smoke cases now pass. Nine corruption/contract tests, the existing
  logical and C API consumers, and six allocation-failure cases pass. External
  C fixtures now use `adapter-model-c-fixtures` with the production adapter.
  Run shared contract cases against model and production providers to detect
  divergence.
- Run targeted native checks when a change affects storage contracts, schema
  persistence, transaction ownership or the Mako adapter. Batch the broad
  RocksDB/Masstree, restart and distributed suites at coherent integration
  checkpoints. Full qualification remains required before declaring support
  complete.
- Separate compilation ownership from native test execution. Reuse captured
  binaries for native runs; future scheduling should block a frontend build
  only for actual shared build or resource conflicts. The reader queue now
  runs alongside BLOB native execution. Reader native tests still wait for
  that campaign to release shared ports. Collation work now waits for the
  reader frontend checks rather than its native campaign. Original idle
  waiter records were preserved; test drivers and expectations are unchanged.
- Keep one active frontend development checkout and reusable build cache;
  capture immutable source and binaries for qualification checkpoints. Record
  regressions once and consolidate status instead of creating a new broad
  campaign for each small change. Continue periodic mainline merges.

Representative retained measurements, not a full project time breakdown:
`sql-capi-function-determinism-final-logical-model-03.log` reports 177 model
tests in 2.63 seconds after a 0.39-second warm build. The completed RocksDB
half of `sql-writer-blob-schema-native-01.json` contains 338 cases and totals
2,935.6 seconds across cases, builds, fixture setup and lint. The standalone
BLOB comparison ran 335 C cases in 36.83 seconds, with 116.08 seconds for the
whole recorded workflow. These are different suites, so they establish the
cost of each workflow rather than an equivalent-coverage speedup.

Patches 0124 through 0126 and the focused test commands are integrated. The
maintained series reconstructs `c0454f276d7d56d43741e10d73d5b4116e624290`. See the
[model development commands and evidence](../testing/turso-sql/model-development.md).

## Current work

The [implementation milestones](turso-sql-implementation.md) now cover the
14 native Mako contracts and 48 production functions used by the SQL
compatibility layer. Run `bash ci/sql.sh formal-native` once with each
storage engine for the focused C, SQL and distributed recovery histories.

The [application and storage specification](../../sql/verification/README.md)
covers all 135 exported application functions. Run `bash ci/sql.sh formal`
to check contract coverage, the logical storage and transaction proofs, the
production STO protocol composition and the semantic mutations. The
[verification record](../testing/turso-sql/formal.md) separates proof results
from implementation conformance. The C probe confirms authorizer refusal and
the loss of SQL NULL in `sqlite3_get_table`. Full C implementation refinement
and the SQL compatibility and native recovery tests remain separate work.

[SQLite's original Tcl regressions](../testing/turso-sql/sqlite-tcl.md)
now run against the production adapter on the shared KV mock. The first
50-file survey matched 2,294 of 2,921 stock assertions, with 200 failures
specific to the model path, 386 control gaps and 41 incomplete model
assertions. Fifteen files passed end to end. Use `bash ci/sql.sh dev-tcl`
for the smoke selection and supply original filenames for focused replays.
Prioritize the six model differences in `index.test`, the diagnostics in
`alterdropcol2.test` and the missing testfixture helpers before expanding
the survey. Native Tcl qualification and the remaining suite are open.

The shared KV contract now exposes a lease-free identity for a confirmed catalog
base. It includes each owner's process incarnation, storage epoch and captured
generation. Three model cases, the protocol codec case and two fresh native
histories cover equivalence, publication, completed-reader release and participant
restart. The native checks caught both use of a capture-only operation after
confirmation and counter reuse across restart; both are corrected. The affected
model selection passes 28 tests and strict KV lint. That checkpoint included mainline through
`5f36c3724663a60540a3df29ffc55f6249da082b`.

Patch 0143 integrates the logical `sqlite3_backup_*` API, resumable imports and
source stream resumption. Eighteen C API model cases pass, including one-page
progress, cancellation, external source changes, retained source readers,
uncertain completion, free allocation, empty sources and attached destinations.
The destination holds a scoped writer reservation through completion. Imports
block ordinary access and publication until all trees finish, and restore every
batch on failure. The component suite passes 188 tests and strict owned SQL,
C API and storage lint in 80.85 seconds. Two fresh RocksDB histories pass for
restart persistence and rollback-journal reader exclusion.

The 143-patch series reconstructs
`e1e43e777cec52b6b6dfc5f0a38d280c05f370ca`, tree
`97448752f6cebe7ee3ab679b0f5c73bb8e1b2bd1`. See the
[catalog-transfer and backup evidence](../testing/turso-sql/catalog-transfer.md).
Patch 0144 preserves backup progress across certified commits from the source
connection. KV publication receipts use original participant leases and physical
generation counts; per-backup observers retain only a bounded chain of identities.
The copied prefix is refreshed while the destination keeps its writer reservation.
An intervening external publication breaks the chain and restarts the copy.
The native check caught a physical/scoped counter mismatch; the corrected provider
passes both local-update and publication-identity histories. See the same evidence
page for the model checks and the retained failed histories.

Patch 0145 adds source WAL rollback notifications, including rollback to the
savepoint that started the transaction. Empty/read-only rollbacks and nested
savepoint undo retain progress. Source-triggered restarts now keep the original
destination writer; a failing-before ownership test exposed its earlier release.
The 28-case SQLite oracle, 26 backup model tests, 104 affected component tests,
strict owned lint and four fresh native histories pass. The native cases cover
both WAL and rollback-journal sources, local/external changes and reopen.

The adapter now preserves image identities when a source transaction finishes
with an open cursor, including its committed overlay and later certified
successors. Foreign writes remain invisible until the held source view ends;
recapturing the changed source restarts the backup. The 16-case SQLite comparison,
29 backup API model tests, 107 affected component tests and four fresh native
histories pass. This change uses the existing 145-patch frontend.

Patch 0146 adds TEMP and native-pager backup sources. Raw B-tree traversal feeds
the existing logical importer without parsing schema SQL or calling application
collations. TEMP writer contention preserves destination ownership; source
changes restart the copy. Five new C API model cases and two native-source model
cases cover compact rows, raw indexes, empty images, cancellation, source refresh
and held readers. The 114-test component gate and two fresh Mako histories pass,
including TEMP-to-Mako backup followed by reopen. Public Mako C API opens still
require registered names; native file/memory source checks use the core API.

Patch 0147 adds native and TEMP backup destinations. Raw records build a private
native image whose pages replace the destination within its pager transaction.
Cancellation retains old data, schema descriptions reload after commit, and
auto-vacuum pointer maps are rebuilt before subsequent native writes commit.
All 119 component tests pass; the focused file test and strict owned lint pass
after correcting a test-only lint issue. Two fresh RocksDB histories pass for
TEMP round trips, source ownership and reopen. The file test covers ordinary,
full and incremental auto-vacuum images, growth past a pointer-map boundary,
rollback, reopen and SQLite integrity checks. The frontend reconstructs commit
`0d18fe9640114b569f882d2240565e0927e4deab`, tree
`25d204f5b29458e0ec39f2d9d21f5474ab992612`.

Patch 0148 copies native pages directly when neither endpoint uses a codec.
It preserves free pages, record layout and auto-vacuum pointer maps, journals
the original destination pages and installs the header last. One regression
covers ordinary and incremental auto-vacuum images, exact cancellation,
foreign source commits and held read snapshots. All 120 component tests and
strict owned lint pass; two fresh RocksDB integration histories pass.
The frontend reconstructs commit `98e4a624071cf13af8a6f8ac754a3382928a114a`,
tree `e6cf8b6f3b2e0e42cb9d48b43565a08dc070c8d9`.

Patch 0149 adds private C API opens and URI selection of registered Mako
catalogs. Private memory and temporary databases work before Mako registration;
URI modes preserve read-only access and reject escalation. Named URI memory
handles share data until the final owner closes. Temporary filenames stay out
of public metadata, and close_v2 retains the backing files through statement
finalization. Private connections accept private attachments; persistent
attachments require an external catalog connection and cannot create local files.
All 126 SQL/C API component tests, strict owned lint, the frontend provider test
and two fresh Mako C API histories pass. The [private-open checkpoint](../testing/turso-sql/private-opens.md)
records reference cases and remaining limitations. The frontend reconstructs
commit `5539be5322a17c2ff9e1feb904c49489846ae711`, tree
`f8c79f5f51159a669212124be2c6f4ffdaa3ca3f`.

After merging mainline `a265ba514` in `4a706d258`, the 126 component
tests and two fresh RocksDB histories passed. The initial native build ran
out of disk space before starting a test. The next fetch found no newer commits.

Patches 0150 and 0151 implement connection-local database images, buffer
ownership and primary result codes. The [image tests](../testing/turso-sql/deserialization.md)
cover 11 mock-backed cases, eight fresh native histories across both engines
and public C/C++ consumers. The maintained frontend reconstructs commit
`cc48853060b273fc3342a686f3cdd22cc6436940`, tree
`f2af893979521c2024b6531930f08305c1f4960e`. The [C API inventory](../testing/turso-sql/c-api-symbols.md)
still finds 138 missing functions and three missing globals.

Patch 0152 retains configured Mako attachments when an idle main catalog is
replaced by a private image. [Mixed transaction tests](../testing/turso-sql/deserialization.md#registered-attachments-after-main-replacement)
cover writer reservations, statement and transaction rollback, savepoints,
lost replies and a restart of both participants. Six fresh cases pass per
engine. The frontend reconstructs commit
`2dd48e905d3637d606ce6e0dc724fab45848d82c`, tree
`cb1c882b943721e8cdea1b7aec83701729926623`. Mainline remains current at
`a265ba514ee41fbb06e44e810f2631162b1a0ab1`.

Patch 0153 resolves [registered attachments on private connections](../testing/turso-sql/private-attachments.md)
at ATTACH time. A private main pager coordinates writes across catalogs on
one backend. Seven mock tests and eight fresh cases per engine passed,
including a two-participant restart. The frontend reconstructs commit
`d0ce46f425453c1ef6d36bcca6c05091c9b5d6fe`, tree
`2d4a5e7d2dce8e60026889a617845cf4f7c6a78f`. A fresh fetch found no
newer mainline commits.

Patch 0154 implements [URI attachment access modes](../testing/turso-sql/private-attachments.md#uri-access-modes).
The original open flags limit each ATTACH. A URI can narrow access to
one catalog while other catalogs stay writable. Per engine, 11 C API
cases and 13 adapter tests passed in fresh processes. The frontend
reconstructs commit `2663bebbf493b89534875e86dbbc6cd77fde3782`, tree
`03df998580077e774df36d8356f07350beea7198`. Mainline remains current at
`a265ba514`.

The [prepared index recovery test](../testing/turso-sql/prepared-recovery.md#crash-of-the-prepared-index-participant)
kills a participant while it holds prepared index changes. The surviving
coordinator resolves the original transaction. Both processors observe the
same committed row and the index passes integrity checks. All nine distributed
target cases pass per engine.

The [before-prepare checkpoint](../testing/turso-sql/prepared-recovery.md#crash-before-the-first-prepare)
adds a test-only pause after registration. Both engines recover Abort if
the index participant dies there, and Commit if it dies after the decision
and local installation. Four shared KV checks pass per engine. Mainline
remains current at `a265ba514`.

Patch 0155 handles [transport loss before SQL COMMIT](../testing/turso-sql/prepared-recovery.md#transport-loss-before-sql-commit).
An I/O failure during commit admission now triggers a full rollback. The
in-memory KV tests cover confirmed and uncertain rollback. Both engines
passed all three index crash cases. The 259 logical storage tests and 152
SQL and C API component tests passed. The verified frontend tree is
`9518a54092715a698566d6b0e94d7e3039c15cc6`.

The [interrupted migration test](../testing/turso-sql/distributed.md#destination-restart-during-index-migration)
exposed a startup race between the RPC listener and registration of the
migration worker. Retrying requests that could not be enqueued lets the
original move complete. Both engines recover a split unique index and
refuse the stale WAL connection before it returns any rows.

Both engines passed [index owner loss during a scan](../testing/turso-sql/distributed.md#losing-an-index-owner-during-a-scan)
and [reader and writer interruption](../testing/turso-sql/distributed.md#interrupting-a-reader-and-a-writer).
A short prefix cannot silently become a complete scan. Cancellation matches
the pinned SQLite control on both engines and the KV model. All 153
component tests passed.

The [attached catalog recovery tests](../testing/turso-sql/distributed.md#attached-catalogs-on-separate-owners)
pass on both engines. One transaction updates both catalogs on separate
owners. The same transaction ID resolves Abort before prepare and Commit
after the durable decision in the respective crash histories. Both SQL
processors agree after recovery and after another write. Mainline is
current at `a265ba514`.

[Application function registration](../testing/turso-sql/function-registration.md)
now covers `sqlite3_create_function` and `sqlite3_create_function16`. The KV
model and both production engines match SQLite on the eight new cases.

[Statement completion and interrupt state](../testing/turso-sql/statement-state.md)
now match SQLite on the KV model and both engines for UTF-16 input and
interrupts before and during execution.

[Result column metadata](../testing/turso-sql/column-metadata.md) now exposes
source database and column names, plus all five UTF-16 metadata accessors.
The model and both engines match 228 SQLite observations on the focused
selection.

[UTF-16 result values](../testing/turso-sql/wide-values.md) now cover
column and callback text, explicit byte orders and byte counts. The model
and both native engines match SQLite on 222 focused observations. The
[value property tests](../testing/turso-sql/value-properties.md) cover
`sqlite3_value_encoding`, `sqlite3_value_numeric_type` and byte counts
after switching between BLOB and text. The [database name tests](../testing/turso-sql/database-names.md)
cover `sqlite3_db_name` and `PRAGMA database_list` across detach and slot reuse.
The [transaction state checks](../testing/turso-sql/catalog-transaction-state.md)
cover `sqlite3_txn_state` on the model and both engines, including TEMP,
attachments, retained readers, writer reservations and rollback.
[Connection controls](../testing/turso-sql/connection-controls.md) in
patch 0169 add the last insert rowid setter, EXPLAIN mode and automatic
checkpoint threshold. Both engines passed 43 selected C cases. The
[C inventory](../testing/turso-sql/c-api-symbols.md) counts 164 of 278
reference functions.

[Replica membership during an indexed scan](../testing/turso-sql/replication.md#removing-a-voter-during-an-indexed-scan)
now covers follower removal, commit and rollback, and cold restart of the
remaining voters. Both engines passed all 10 replication and 16 distributed
tests.

[Grouped corpus filters](../testing/turso-sql/corpus-filters.md) reduced
fixture imports from four to two for six join cases. The KV model passed
all six. Both native engines passed eleven focused cases before the probe
deadline. [Reusing the tree path](../testing/turso-sql/cursor-seek-path.md)
brought both left joins under the original query limit on both engines and
rowid configurations. The unmatched right join still times out on both.
The [automatic checkpoint threshold and VACUUM planner refresh](../testing/turso-sql/threshold-and-stats.md)
now pass the 50-case model suite. Both engines passed 47 focused cases
and the three reduced planner cases. [One validation pass per rebuild](../testing/turso-sql/rebuild-cost.md)
brought the 50-case model run to 17.57 seconds. RocksDB passed all three
original large cases. [Bounded integrity scans](../testing/turso-sql/integrity-pages.md)
now bring all three cases under the original deadline on both engines.
Each engine passed nine related native histories and four distributed
checks. [Temporary indexes on preserved tables](../testing/turso-sql/outer-join-cost.md)
now cover full and right joins with eligible equality keys. All 1,544
right/full join cases passed on the shared KV model. Both engines passed
ten unchanged full joins and 13 controls. [Reusing row IDs](../testing/turso-sql/right-rowids.md)
in patch 0167 brought the rowid-alias variant of
`where-random-checks-right-join-unmatched-rows` under the original deadline
on both engines. Mainline remains current at `a265ba514`.

[Preserving index order](../testing/turso-sql/right-index.md) in patch
0168 brought both fixtures under the same query deadline on both
engines. All 1,544 right/full join cases passed on the shared KV model.

[New record writes](../testing/turso-sql/fresh-payload.md) now avoid
50,004 reads during setup of the large matched-row index case. The full
case passed the unchanged 90-second deadline on both engines with
`SQL_CORPUS_OPTIMIZE=1` compiler settings. Default debug runs still timed
out. The 1,544 right/full join cases passed on the shared KV model.
Both engines passed the distributed and replication suites after this
storage change. The broad native corpus and recovery gates remain open.

[C header compatibility](../testing/turso-sql/header-types.md) in patch
0170 aligns all 164 shared function declarations with the pinned SQLite
build on the tested target. [Keyword and pattern utilities](../testing/turso-sql/string-utilities.md)
in patch 0171 bring both native builds to 169 shared function declarations
and exports. All 184 selected SQL cases passed on the KV model. [Connection
client data](../testing/turso-sql/client-data.md) in patch 0172 passes
95 cases on the KV model and 59 on each native engine.
[UTF-16 diagnostics](../testing/turso-sql/error16.md) in patch 0173 also
align the primary and extended codes for a null connection. The KV model
passed 160 cases and each native engine passed 46.
[Aggregate callback counts](../testing/turso-sql/aggregate-count.md)
in patch 0174 include window inverse calls and cleanup after errors.
The installed model passed 52 cases and each native engine passed 28.
[Prepared statement mode changes](../testing/turso-sql/stmt-explain.md)
in patch 0175 preserve bindings and the original SQL when switching
between execution, EXPLAIN and EXPLAIN QUERY PLAN. The model matched
117 cases and each engine matched 14, with eight additional schema and
transaction checks on each provider. [Dynamic strings and variadic formatting](../testing/turso-sql/string-builder.md)
in patch 0176 add 13 functions. Both native libraries matched all 411
observations in 13 C cases. The installed model passed 39 of 40 cases.
The previous library reproduced the remaining instruction-limit failure.
[Instruction limits](../testing/turso-sql/instruction-limit.md) in patch
0177 fix that failure and enforce a separate budget on each compiled
program. The model passed 213 cases and each native engine passed 31.
SQLite's default lookaside pool changed 21 of 512 thresholds in a separate
width sweep. Persistent prepares matched all 512. Keep the allocator and
plan differences open.
[Legacy preparation](../testing/turso-sql/legacy-prepare.md) in patch 0178
adds `sqlite3_prepare`, `sqlite3_prepare16` and `sqlite3_expired`. The model
passed 306 cases and each native engine passed 46. Both libraries now
export 191 shared functions. The C inventory lacks 87 functions and
three public globals.

[Error positions](../testing/turso-sql/error-offset.md) in patch 0179 add
`sqlite3_error_offset`. The eight new C cases cover 60 observations,
including UTF-16 input, stored triggers, first schema load and DDL from
another connection. The KV model passed 314 cases and each native engine
passed 86. Both libraries now export 192 shared functions. The inventory
lacks 86 functions and three public globals.

[Wildcard resolution](../testing/turso-sql/wildcard-diagnostics.md)
in patch 0180 fixes ambiguous star positions and merged values for
qualified wildcards across outer joins. The five new cases matched all
105 observations on the model and each native engine. The model passed
149 C cases and 31 of 32 additional depth controls. Each engine passed
40 cases. Patches 0178 and 0179 reproduced the same failed schema control.

[CREATE TABLE preparation](../testing/turso-sql/create-table-tail.md)
in patch 0181 fixes all 24 differences in the unchanged 528-observation
schema fixture. The five new cases matched 141 observations on the KV
model and each native engine. The model passed 282 cases across three
runs. Each engine passed 45 cases.

[SELECT resolution](../testing/turso-sql/select-resolution.md) in
patch 0182 matches 202 preparation and 22 execution observations on the
model and each native engine. The model passed 222 C fixture cases and
209 SQL corpus cases. Each engine passed 52 C fixture cases.

[Collation lookup](../testing/turso-sql/collation-use.md) in patch 0183
fixes all 61 differences across the original 128 preparations. Five new
C cases matched 245 observations on the KV model and each engine. The
installed model passed 429 C cases across three selections. Each native
engine passed 57 cases. The 17-file model selection passed 374 SQL
cases. The broader name filter passed 679 of 682. Two cases with setup errors
passed on rerun with generated databases. The remaining upstream
locale expectation differs from pinned SQLite and Mako, which both
require registration.

[Key collation requests](../testing/turso-sql/key-collation.md) in
patch 0184 reduce differences from 143 to 17 in 444 preparations.
The new fixture matched 308 observations on the KV model and both
engines. The model passed 434 C cases and 513 SQL cases. Each native
engine passed 62 C cases. All 40 nested callback probes matched.

[Predicate collation checks](../testing/turso-sql/predicate-collation.md)
in patch 0185 resolve all 260 differences across 772 preparations.
All 670 new C observations matched on the KV model and both engines.
The model passed 443 C cases and 513 SQL cases. Each native engine
passed 71 C cases.

[Positional sort and grouping terms](../testing/turso-sql/positional-terms.md)
in patch 0186 resolve all 288 differences across 420 new C observations.
The installed KV model passed 224 C cases and 513 SQL cases. Both native
engines passed the positional cases at the buffered writer checkpoint.
Patch 0187 fixes a missing ZeroBlob diagnostic in the simulator. Cargo
check and the focused simulator regression passed.

[Buffered writers](../testing/turso-sql/buffered-writers.md) can now
overlap after all DML has been staged. Patch 0188 restores parser thread
safety for borrowed catalog callbacks. Patch 0189 separates the writer
count that blocks COMMIT from statement journal ownership. The KV model
and both native engines pass all 24 admission cases. Each engine passed
101 C cases and four distributed recovery and restart tests. The new
shared test exercises lost replies on MemoryBackend and loss of the
prepared index owner after durable Commit on Mako. Twelve out-of-order
ABORT histories still differ from pinned SQLite 3.50.4. The model agrees
with both builds of upstream correction `793922f2568b80cc` in all 184 cases.

The [two failure schedules](../testing/turso-sql/buffered-writers.md#losing-the-index-owner-before-prepare)
now cover participant loss before prepare and after durable Commit.
Both engines resolve the original transaction twice, verify exact index
keys from both owners and preserve subsequent key reuse.

[Model reader exclusion](../testing/turso-sql/model-readers.md) now
supports Reserved catalog alias writers, pending admission and retained
reader release. All 18 KV tests, 159 component tests and nine corpus
runner tests pass. The same three-connection SQL history passes on the
mock and both native engines. DELETE-mode fixture import now works
without a journal mode change.

[Idle connection checks](../testing/turso-sql/model-readers.md#idle-wal-connections)
now cover twelve journal changes on MemoryBackend and both engines.
Only the exact bound membership is exempt. The mock passes 20 KV tests,
160 component tests, nine corpus runner tests and 434 SQL cases.

The [journal-mode C tests](../testing/turso-sql/journal-busy.md) now
match SQLite for 18 cases and 98 observations on the model and both
engines. Patch 0190 fixes statement state and callback selection after
refusal. [Patch 0191](../testing/turso-sql/journal-busy.md#holding-a-pending-reservation)
preserves the original writer reservation while waiting for readers.
The expanded comparison matches all 20 cases and 109 observations on
the mock and both engines. The shared history covers reset, drop and
interruption. The mock resolves a lost rollback reply by original ID.

[Attached journal changes](../testing/turso-sql/journal-busy.md#attached-catalogs)
now share a Mako transaction through statement completion. Patch 0192
passes all 32 journal C cases and 205 observations on the mock and both
engines. The native fault test resolves a lost final commit reply through
both catalogs. Fresh connections verify the durable modes separately.

[Split-owner journal recovery](../testing/turso-sql/journal-busy.md#separate-storage-owners)
now covers loss of the attached owner before prepare and after durable
commit. RocksDB and Masstree pass both cases and both existing attached
DDL and DML controls. Both owners agree on the recovered headers and rows.

[Mixed journal modes](../testing/turso-sql/journal-busy.md#mixed-modes-and-repeated-attachments)
now cover repeated attachment of one physical catalog, exclusive peers,
callback retry and cancellation. Patch 0193 preserves catalog order on
reprepare. All 57 journal C cases and 410 observations match SQLite
on the mock and both engines. Lost rollback tests resolve the original
attempt and check that an uncertain outcome prevents replay.

[Journal size limits](../testing/turso-sql/journal-size-limit.md) are
connection-local per open database. Patch 0194 also fixes which database
owns the outer read for table-valued PRAGMAs. The six new C histories
match all 65 observations on the mock, RocksDB and Masstree. Mako retains
control of its own recovery log.

[Legacy table renames](../testing/turso-sql/legacy-alter.md) now follow the
connection's SQL and C settings. All 337 observations in 24 histories match
SQLite on the mock, RocksDB and Masstree, including schema text, live
dependencies, rollback and reopen.

[Two-owner rename recovery](../testing/turso-sql/legacy-alter.md#two-owner-recovery)
passes before prepare and after durable commit on both engines.
[TEMP view and trigger binding](../testing/turso-sql/legacy-alter.md#temp-dependencies)
now follows the original table when renaming a persistent table.
All 453 observations match SQLite on the mock and both engines.

[Renaming a TEMP table](../testing/turso-sql/legacy-alter.md#renaming-a-temp-table)
preserves explicit references to other catalogs and rejects conflicting
trigger targets. The expanded suite matches 581 observations in 40 cases
on the mock, RocksDB and Masstree.

[Foreign key configuration](../testing/turso-sql/foreign-config.md)
now distinguishes `SQLITE_DBCONFIG_ENABLE_FKEY` from `PRAGMA foreign_keys`
inside an open transaction. The mock and both native engines match 56
observations across six cases, including deferred failure and repair.

[Trigger and view controls](../testing/turso-sql/object-config.md) now
apply per connection. All 142 observations across 12 C cases match SQLite
on the mock and both native engines, including INSTEAD OF writes, active
readers, cross-schema triggers and foreign key cascades.

[Schema trust](../testing/turso-sql/trusted-schema.md) is now configurable
through both SQL and C. The mock and both native engines matched all 74
observations in six C cases and all 1,770 statements across 596 callback
scenarios with the C setting.

[Double-quoted strings](../testing/turso-sql/dqs.md) now follow separate
connection settings for queries and schema expressions. Seven cases match
SQLite across 185 observations per backend. A connection with both options
off can still load stored expressions created with legacy quoting.

[ALTER TABLE quoting](../testing/turso-sql/alter-dqs.md) now passes the
eight original comparisons and three more for name capture, TEMP shadowing
and undo. The mock and both engines match 243 observations. Two-owner
recovery of a column rename also passes before prepare and after durable
commit on RocksDB and Masstree.

[DROP COLUMN](../testing/turso-sql/alter-dqs.md#dropping-columns) now
preserves legacy literals in table and index expressions. Six more cases
match SQLite on the mock and both engines. Two-owner recovery preserves
the old or new row layout according to the commit decision.

[Nested VALUES expressions](../testing/turso-sql/dqs.md#nested-values-expressions)
now follow DQS_DML in single-row inserts and triggers. All four new
cases match SQLite on the mock and both engines.

[Views and triggers](../testing/turso-sql/alter-dqs.md#views-and-triggers)
now preserve quoted strings during column changes in 17 additional
cases. The two-owner checks recover both the rewritten schema and
trigger writes after a durable commit, or undo both before prepare.

[TEMP views](../testing/turso-sql/alter-dqs.md#temp-views) now resolve
column renames against the source catalog and retain their visible schema
version. The mock and both engines match SQLite after rollback and retry
with same-named tables in main, TEMP and attached catalogs.

[Defensive mode](../testing/turso-sql/defensive.md) now suppresses schema
version assignments while preserving write checks. Journal mode OFF
returns the current policy. Both TEMP catalog aliases follow the same
write checks as the main catalog. Ten C cases match SQLite across 207
observations each on the mock, RocksDB and Masstree.

[Writable schema](../testing/turso-sql/writable-schema.md) now supports
catalog DML, RESET and repair of missing or invalid table definitions.
Sixteen C cases match SQLite on the mock and both engines. Two new
two-owner recovery histories verify catalog and row changes together
before prepare and after a durable commit.

[Catalog names and definitions](../testing/turso-sql/writable-schema.md#catalog-names-and-definitions)
now match SQLite on 20 more C cases across the KV model and both native
engines. They cover case folding, inconsistent names and owners, and
repair after loading the wrong statement type or incomplete index SQL.
All six two-owner recovery histories pass on both engines.

Next, address four remaining mock differences in a separate seven-case
probe. Three index edits block repair when SQL is NULL, the owner is
missing or a column does not exist. Incomplete view SQL is accepted on
reopen. Check the immediate and deferred index loaders and rollback.
Full SQLite compatibility and recovery qualification remain open.

Compatibility remains partial. Codec-converting destinations still rebuild
physical allocation. Shared-cache table locking and remaining URI/VFS behavior are open.
Native file-source changes currently restart even for local
commits; preserving their progress and native MVCC sources remain open.
Large records are buffered and staged
as complete records; copied-byte budgets do not bound all storage I/O yet.
Provider allocation counts are not physical SQLite page counts. Async retries,
allocation failure and full native compatibility still require qualification.

Logical SQL `VACUUM` now rebuilds catalogs, tables and indexes through the
original admitted Mako transaction. It applies deferred connection-wide format
requests, advances the schema version, preserves retained readers and publishes
the format cache only after known commit. Prepared tree descriptors retain
resolved custom collations and refresh after schema changes. All 23 adapter
model tests and 35 selected SQL cases passed at the initial integration; the
14 new SQL cases also passed on pinned SQLite. Four fresh native histories
passed across RocksDB and Masstree,
including retained readers, attachments, rollback-policy geometry and restart.
The storage prerequisite passed 76 integration tests, two unit tests and strict
lint. The lifecycle correction now passes all 25 adapter model tests and 255
frontend logical tests. Progress callbacks run during bulk work and retain
their cadence across I/O. Four further native histories pass across both
engines: WAL consumes pending page-size requests after interrupted rebuilding
or query-only rejection, while transaction and active-statement rejection
preserve the request. Six pinned SQLite histories establish those controls
and progress-callback state.

Logical `VACUUM INTO` now exports one Mako snapshot into a standalone SQLite
file. Metadata and rows share the original read transaction; the target retains
registered collations and rebuilds pointer maps before commit. The 138-patch
frontend includes this path. All 34 adapter model tests, 257 logical frontend
tests and 1,900 core tests pass, along with 15 existing export SQL cases. Four
native histories pass across RocksDB and Masstree, covering a concurrent writer,
readonly export after restart and cancellation cleanup. SQLite opens and mutates
the exported auto-vacuum files without integrity errors. Forty SQLite reference
histories establish metadata and admission behavior. Integrity-reference and
KV transaction budgets remain limits. See the
[vacuum checkpoint](../testing/turso-sql/vacuum.md).

The destination I/O follow-up honors URI VFS selection, checks the selected
backend's file and registry identity, and converts short database/WAL writes
into I/O errors. Its 24 injected failures preserve the source and permit a fresh
export. All 40 adapter model tests, 257 frontend logical tests, 1,902 core tests
and 15 export SQL cases pass, along with four fresh native export histories
across RocksDB and Masstree. A deferred-completion control and an incomplete
checkpoint control also pass. See the
[destination I/O qualification](../testing/turso-sql/vacuum-destination-io.md).

Cancellation during destination index construction now stops after the first
comparison and preserves the interrupt error. Source interrupts, progress
handlers and the original statement deadline reach destination helpers and
sort comparisons. The shared regression passes over the KV model and in six
fresh histories across RocksDB and Masstree. All 44 adapter model tests,
257 frontend logical tests and 1,905 core tests pass, with nine existing core
ignores. Next address the missing backup and serialization application APIs
through the same mock-first workflow. Callback reentry and broader async failure
interleavings remain qualification work; they do not block development of those
APIs. See the
[cancellation qualification](../testing/turso-sql/vacuum-cancellation.md).

Logical auto-vacuum now persists NONE/FULL/INCREMENTAL policy, reclaims FULL-mode
free units at commit, and implements bounded incremental steps with zero-column
results and SQLite reset/rollback behavior. All 18 adapter model tests, 66 storage
tests, 251 selected frontend logical tests and 1,900 core tests pass. Six fresh
restart histories pass across RocksDB and Masstree. The 13 pragma cases pass
against pinned SQLite and, with eight smoke cases, through Mako's mock provider.
The logical vacuum work above builds on these policy and incremental-operation
checks. Full compatibility remains open. See the
[auto-vacuum evidence](../testing/turso-sql/auto-vacuum.md).

The production-adapter mock now uses the shared SQLite fixture importer. Each
case gets an isolated KV store, while the native runner keeps its immutable
readonly-template reuse. Eight runner tests pass, including WAL input, raw text,
metadata, default rowid variants and source mutation refusal. The fixture smoke
and eight existing SQL smoke cases pass. Both previously rejected
`innerjoin-leftjoin-where` fixture variants now pass through the mock in 41.37
seconds, including 31.99 seconds of initial import. This does not close their
historical native timeouts. Rollback-journal exclusion and unsupported import
formats remain explicit framework errors. See the
[fixture development path](../testing/turso-sql/model-development.md#sqlite-fixtures-through-the-kv-model).

Patch 0134 adds the UTF-16 v2/v3 preparation APIs with SQLite tail-pointer,
length-limit and schema-reprepare behavior. All sixteen standalone and
production-adapter mock comparisons pass across 192 observations; the mock takes
0.49 seconds. Conversion allocation failure, guard-page and C/C++ declaration
checks pass. UTF-16 database encoding, legacy preparation and
lossless malformed SQL input remain open. The encoding audit records the
required metadata, record, scalar and collation changes before enabling that
setting. See the [preparation and encoding evidence](../testing/turso-sql/prepare16.md).

Patch 0133 makes Mako and the SQLite C API require registrations for locale
names and adds custom collations to DISTINCT and distinct aggregates. It also
uses registered comparators for compound ordering and preserves REINDEX name
lookup after removal. All 222 C comparisons match SQLite through the mock,
covering 1,496 observations. The 299 affected SQL corpus cases, 279 logical
models, binding/core checks and fifteen production adapter/C API model cases
pass. See the [locale and DISTINCT evidence](../testing/turso-sql/collations.md#locale-registration-and-custom-distinct).

The native 132-patch collation batch passes all 213 RocksDB cases, with two
retained Masstree startup failures.
The second identifies a participant completion RPC timeout after saved Commit.
Its history is frozen, with no SQL replay or outcome assumption. Diagnose the
runtime failure while continuing the remaining frontend/API work with the mock.
Full SQLite compatibility and native recovery qualification remain incomplete.

Runtime RPC wait errors now identify the original request action, transaction,
endpoint and timing budget, and distinguish deadline expiry from reply-channel
loss. The retained saved-Commit failure points to the participant's nested
coordinator decision lookup. A focused socket test verifies that its diagnostic
survives the outer completion response. Fresh coordinator-restart histories
exercise scoped writes and certified reads while a peer stays alive; they do
not close the original failures. See the
[startup RPC investigation](../testing/turso-sql/startup-rpc.md).

Patch 0132 adds the UTF-8/UTF-16 collation creation and factory APIs. Callbacks
can register comparators, replace themselves and execute nested SQL without
holding compiler locks. All 213 C cases match SQLite through the production
adapter over the KV model, covering 1,331 observations in
7.41 seconds of model execution. All 76 new cases also pass on
standalone Turso. The frontend passes 1,910 core tests with nine existing
ignores, twenty binding tests, 270 logical models, twelve frontend C API model
tests, fourteen production adapter/C API model tests, strict binding lint and
C/C++ header consumers. The maintained tree is `d2b8854018781afacb020ff769c8fbd55ed443ce`.
The native collation batch now uses a reusable manifest-driven controller and
captured binaries. The first Masstree selection stopped at a database-open
failure before SQL execution; its history is frozen and the cause remains open.
The remaining native comparisons run independently of frontend development.
See the [native fixture workflow](../testing/turso-sql/model-development.md#native-integration-from-the-same-c-fixtures).
Preserve the earlier frozen reader restart failure too. UTF-16 database encoding
remains open compatibility work. See the
[factory API evidence](../testing/turso-sql/collations.md#collation-registration-and-factory-apis).

Patch 0131 keeps missing-collation index failures in connection-local planning
state and retries compilation using the remaining indexes. Registration alone
does not clear the failure. Reloading or recreating the index does; unrelated
local DDL preserves it. Writes maintain the index, and SQLite's count and
single-table unique-key lookup shortcuts retain their exceptions. All 137 C
comparisons pass through the production adapter over the KV model in 5.11
seconds, including all 24 new cases and the two failures retained at patch 0130.
The maintained frontend tree is `d7f0960f4687c24591fffcde1d825513b621b63b`.
It passes 1,910 core and twenty binding tests, 270 logical models, twelve frontend
C API/model tests, fourteen production adapter/C API model tests and binding
lint. Nine existing core tests remain ignored. All 24 new cases also pass on
standalone Turso. Extend attachment/encoding checks next, before native collation qualification.
See the [disabled-index evidence](../testing/turso-sql/collations.md#disabled-index-planning-state).

Patch 0130 resolves stored collation names separately for each connection and
supports custom table, primary-key and secondary-index collations. New DDL still
rejects unknown names; REINDEX uses the connection's registration. Its 113-case
comparison retained two WITHOUT ROWID index failures, now fixed by patch 0131.
The previous checkpoint passed 270 logical models, twelve frontend C API/model
tests, 1,910 core tests with nine existing ignores, twenty binding tests, strict
binding lint and all fourteen production adapter/C API mock tests.

Patch 0129 adds separate C collation registrations for UTF-8, UTF-16LE and
UTF-16BE, including cached fallback selection, alias invalidation and context
ownership. Changing an unused encoding preserves built-in table/index behavior.
All 148 focused C cases match 569 SQLite observations; 270 logical-model,
12 frontend C API/model, 20 binding and 1,900 core tests pass, with nine existing
core ignores. The production adapter passes eight mock cases and six C API mock
cases, including a regression that fails on the previous frontend. The patch
series reconstructs `de2b4e9e3b348b2de20973fccf76192a1b689150`.
At that checkpoint, custom schema/index collations, missing collation
registration/needed APIs and native collation qualification remained open. See the
[collation evidence](../testing/turso-sql/collations.md#separate-registrations-by-encoding).

The last native C inventory has 134 exported functions on both engines.
It still lacks 144 reference functions and three globals; seven backup and
serialization entry points still abort. There are 41 declaration differences
to review in that inventory. The collation declaration correction needs the next
native inventory check. These gaps remain required work. See the
[current C inventory](../testing/turso-sql/c-api-symbols.md).

Header-only patch 0120 declares the already exported `sqlite3_busy_handler`.
Strict C/C++ consumers and the type inventory match SQLite's declaration, and
the maintained 120-patch series reconstructs
`e9b8d1b8a41b4451881cadfd2fe11db759669205`. All 126 exported functions now have
public declarations. This does not change the missing API or stub counts.

Patch 0121 integrates zero-BLOB bindings and lazy values. The 121-patch series
reconstructs `ac1c36c6a6529ae7359318d9adb8fc71c522192e`. Its frontend passes
1,327 C observations under the unchanged memory limits, 1,894 core tests,
18 binding tests, 733 integration cases, seven allocation tests and 24,496 SQL
cases with 874 skips. Strict binding lint passes; core lint retains its 104
baseline findings. Both Mako engines pass 36 selected native cases and 13,988 C
observations each, plus strict owned lint. Six selected corpus cases pass on
each engine. CLI and corpus output preserve ordinary BLOB encoding and propagate
allocation failures. Two patch-format failures and eight corpus setup errors
remain retained with their corrections. The new C inventory declares all 128
exported functions. See the [zero-BLOB evidence](../testing/turso-sql/zero-blobs.md).

Patch 0122 integrates 64-bit text bindings and callback results. The 122-patch
series reconstructs `76ddf8aed5b1e79ec22fc547c474822bd495c360` and exactly matches
the qualified source. It preserves UTF-16 input and ownership after conversion
failure, callback inspection of original input, and BOM-copy cleanup rules.
The corrected frontend passes 12,105 focused C observations, six core tests,
18 binding tests and strict binding lint. Four typed header consumers and
166 sanitizer-enabled fixtures pass; database libraries are uninstrumented.
Both Mako engines pass 100 selected native cases and 786 C observations each,
including both full participant restart policies and strict owned lint. The
terminal audit verifies the source, archives, binaries and captured observations.
The 182-case C regression selection retains exactly two baseline rollback
failures across 43,452 observations. Those failures remain open. See the
[text API evidence](../testing/turso-sql/text64.md).

Patch 0123 integrates four signed-length UTF-16 input APIs. The maintained
123-patch series reconstructs `aa1036249a0b68b301f0ae9654fb4fdc9c558b56` and matches all
qualified source hashes. The wrappers share text64 conversion and ownership.
They pass 16,674 focused C observations, six core tests, 18 binding tests and
strict lint. Three additional fixtures match 684 allocation-failure, reentry and
storage observations. Four typed header consumers and 288 sanitizer-enabled
fixture runs pass; database libraries remain uninstrumented. Both Mako engines
pass 90 selected native cases and 929 C observations each, including both full
runtime restart policies and strict owned lint. The terminal audit verifies all
cases and captured source, binary and archive identities. See the
[UTF-16 evidence](../testing/turso-sql/text16.md).

The isolated pager rollback correction now admits successor writes while old
RETURNING statements remain open. A file-backed comparison then exposed lost
autocommit writes when the old statement closed. The corrected draft passes
146 C cases with 536 observations, including reopen, multiple rollback
generations, live readers and deferred foreign-key errors. An intermediate
change-counter regression and all earlier failures remain preserved.
The callback correction also rejects virtual-table mutations from invalidated
writers. It passes 545 selected integration cases, 1,895 core tests, 18 binding
tests, strict binding lint and all 536 focused C observations. The draft remains
unintegrated. The full standalone SQL selection passes 24,496 cases with
874 skips, and 292 sanitizer-enabled C fixture runs pass. The database libraries
remain uninstrumented. Another 54 cross-database cases match 270 observations
and pass 108 sanitizer-enabled fixture runs. They are now maintained in an
independent draft; native coverage remains pending. The original native campaign
has finished on both engines. Each passes 242 of 247 cases, including both
restart histories, and retains the same three BLOB context timeouts plus two
paused-reader failures after a finished writer is reset. The terminal audit
verifies all ten failed histories and 2,270 captured C observations per engine
against 2,279 expected observations. It records compatibility failure. A separate
draft releases the diagnostic mutex during BLOB schema loading. It now passes
all 335 standalone C cases and 2,823 observations, including the three former
timeouts. Six allocation-failure cases, 18 binding tests, PostgreSQL compilation
and strict binding lint pass; core lint matches its 104 baseline findings.
All 670 sanitizer-enabled C fixture runs pass, with database libraries still
uninstrumented. Native validation is running. A fresh diagnostic reproduces the reader
failure and reports that its logical transaction has not begun. The model now
reproduces that failure before the completion-flag fix and passes afterward.
The reader correction passes 548 affected integration cases, 1,895 core tests,
18 binding tests, strict binding lint and all 335 C cases with 2,823 observations.
Its frontend quality and standalone SQL corpus checks also pass.
Patch 0127 now integrates the reader and preceding rollback corrections.
The reader candidate passes all 335 C cases and the fixture-manifest check on
each native engine. The original restart RPC deadline remains unresolved.
See the
[rollback follow-up](../testing/turso-sql/writer-rollback.md#pager-rollback-follow-up).

An independent live-writer prototype releases statement-journal ownership before
delivering buffered RETURNING rows while retaining the open-writer COMMIT guard.
Its maintained fixture adapters pass all 320 checks against the isolated upstream
SQLite release/debug builds. The prototype now includes the qualified reader
correction and passes all 519 C cases with 3,127 observations. Its broader
core, corpus and native qualification remains open. The retained-reader
qualification is recorded below.
The pinned SQLite oracle is unchanged. The mainline fetch for that checkpoint found
`origin/mako-dev` at `5f36c3724663a60540a3df29ffc55f6249da082b`, already included in
this branch.

The collation draft now propagates comparison errors through values, records,
expressions, aggregates, sorting, hash equality and fallible cursor operations.
It passes 551 affected integration cases, 1,904 core tests with nine existing
ignores, both Sorter allocation regressions and six journal allocation faults.
PostgreSQL and SQL-function benchmark compilation pass. The core lint results
match the 104 existing diagnostics. A write-failure test initially expected every
comparison OOM to abort an explicit transaction. A pinned SQLite fault-injection
comparison shows that statement journaling can preserve prior writes; the test
now checks the matching statement-specific behavior.

The C binding now converts a single UTF-16 collation registration's arguments
using SQLite's byte-order, alignment and malformed UTF-8 rules. All 50 Unicode
and malformed-text cases match both SQLite reference builds, compared with ten
matches before the change. The combined C selection passes 79 cases and 204
observations, plus 20 binding tests and strict binding lint. A public C API
allocation test fails on the old implementation and passes after the change,
checking both conversion buffers and subsequent connection use.

Patches 0127 and 0128 now integrate the reader correction and collation work
while preserving the shared model. The maintained 128-patch series reconstructs
`f1ee91800d2c3714856ed06f7ef59ddbd80bc62f`. All 270 composed logical/model tests,
12 C API/model tests and 24,496 standalone SQL cases pass, with 874 existing
SQL skips. The production adapter passes eight SQL tests, five C API/model tests,
the 352-case SQL slice and strict owned lint against the KV model. Multiple
registrations by encoding, UTF-16 database encoding, custom schema/index collations, missing registration and collation-needed APIs, native
MVCC infallible ordering and native Mako qualification remain open. See the
[collation evidence](../testing/turso-sql/collations.md).

RocksDB has completed the BLOB correction campaign: 336 of 338 cases pass,
including both restart policies. Strict owned lint passes. The two known
retained-reader cases fail, and all 2,823 C observations are captured. The
engine checkpoint verifies both failed histories and records compatibility
failure. Masstree qualification is running; a separate audit will verify the
whole campaign after it finishes.

The latest logical catalog work passes all 191 model cases. It preserves an
existing writer while emitting actual catalog-row callbacks and avoids duplicate
callbacks during schema retry. A full model run also exposed a selected-table
integrity contract error. Mako storage now has a separate selected-tree operation;
all 55 storage tests and strict owned lint pass. Full-database ownership checks
retain their original contract. The isolated adapter routes selected checks and passes all 12 targeted native
private-schema/corruption cases across both engines. Strict lint found one
needless borrow in a new test; a fresh provider copy removes it. The combined native qualification and subsequent cache correction are recorded
below; the qualified provider changes are now integrated.

An isolated candidate combines these changes and tracing with the corrected
checkpoint, logical rollback and compound ordering drafts. Both sets of appended
tests survive the one merge conflict. Combined standalone qualification passes 24,485 SQL cases, 684 selected
integration cases and 146 tracing modes. It preserves an old cancellation-test
expectation failure and a driver count failure alongside the oracle and occurrence
audits that resolve them. The original native candidate finishes 209 cases per
engine: each passes 194 and fails the same 15, with no new case timeouts. All 30
failed histories remain preserved. The later correction and integration are recorded below. See the
[trace evidence](../testing/turso-sql/trace-v2.md) and
[selected-tree integrity evidence](../testing/turso-sql/selected-integrity.md).

Native testing reproduces five failed-DDL schema-cache mismatches. A fresh
frontend copy retains the failed description for preparation and keeps the
valid transaction schema separate for commit publication and savepoints.
All five before cases fail; the correction passes them and all 213 logical
model cases. The correction now passes all 45 selected native cases on each
engine, including every mode that failed previously. The original native campaign
preserves every failure. PostgreSQL compilation and strict binding lint pass; core lint
retains its existing findings. Six additional native failures stop at an
unregistered derived attachment name in the fixture. A fresh copy corrects that
setup and passes those modes in the corrected 45-case selection on both engines.

A separate frontend draft adds SQLite-compatible `synchronous` settings and
table-valued reads while preserving Mako's configured commit durability. Five
initial regressions and a 218-case model run pass. Two further regressions expose
and correct early reprepare of a cached getter; all seven focused cases pass.
The final candidate matches the pinned SQLite release and debug libraries on
all 208 observations. It also passes 1,882 core tests, 18 binding tests, all 727
selected integration cases, 24,489 SQL cases, checkpoint and allocation checks,
PostgreSQL compilation and strict binding lint. Core lint preserves its 104
baseline findings. All 13 native cases pass on each engine, covering the C
modes, restart durability and original commit identity after a lost reply.
Production and consumer builds and strict owned lint pass. The 118-patch series
and qualified provider changes are integrated; a fresh replay reconstructs
`c541a2b411f03dfa6946a0368e3029d71684fb95` and matches every captured frontend
source hash.
See the [synchronous-control evidence](../testing/turso-sql/synchronous.md).

The next frontend change adds an opt-in recovery-checkpoint callback for
logical catalogs. Six regressions fail before the change and pass afterward;
all 226 logical models pass. Both SQLite references agree on 47 C observations
for databases without a public WAL. PostgreSQL compilation and strict binding
lint pass, and core lint preserves its baseline. The adapter now passes all
twelve selected native cases and 47 C observations on each engine, including
restart and original commit identity. Strict SQL/C API, shared-KV and runtime
lint pass. A fresh corpus runner passes eighteen affected occurrences per
engine, including the original foreign-key deferral failure. The 119-patch
series reconstructs `6be6c532dbc3f1bb76ece20c13fd287d80220a31`; its nineteen
provider/backend files are integrated with verified source hashes.

Logical checkpoints report unavailable SQLite frame counts, without converting
Mako recovery-log positions. The implementation remains experimental. Historical
backend RPC failures, migration during maintenance, malformed/rejected replies
and the full compatibility gates remain open. See the
[checkpoint qualification](../testing/turso-sql/recovery-checkpoints.md).

The RocksDB discovery selection has now completed across four retained
segments. The occurrence audit covers all 601 selected files and 25,342
unique `(file, test name, occurrence)` keys: 22,973 passes, 198 failures,
55 errors and 2,116 skips. The repeated prefixes agree in every observed
outcome. These are discovery results across captured segments, not a passing
qualification of the current candidate. Snapshot filters and skips still
limit executed coverage. The final segment contributes 4,187 passes, 131
failures, nine errors and 2,061 skips; its source and 4,329 retained logs verify
unchanged. The audit is `sql-full-mako-remainder-audit-10.json`.

Attempt09 stopped at disk preflight before executing SQL and contributes no
observations. Verified inactive binaries reside on the larger artifact
filesystem, with their original paths preserved by symlinks. All failures,
source captures, runners and histories remain retained.
The [first grouped follow-up](../testing/turso-sql/corpus-filters.md)
reports partial results independently of the original discovery audit.

A [replay of all 253 occurrences](../testing/turso-sql/corpus-replay.md)
passed 68 on the shared KV model. RocksDB passed one further case among
26 that require native checkpoint support. Correcting inter-statement
indentation in the corpus runner fixed two JSON plan cases on the model
and both engines. The 182 remaining cases cover Turso MVCC and date/time
extensions, corrupt fixtures, WAL frame counts and page allocation.
The model passes still require native qualification.

The final segment's journals identify six lateral-query timeouts at the
unchanged 90-second limit and three legacy-view fixture import errors.
Read-only inspection with both SQLite references reproduces the malformed
view error. Enabling permissive schema parsing on private, read-only copies
allows inspection of the original view text and the table's value 42 without
changing the files. Import must preserve that malformed view row; executing
its text as CREATE VIEW would fail again. The diagnostic records are
`sql-corpus10-error-details-01.json`, `sql-corpus10-error-details-02.json` and
`sql-legacy-view-fixture-inspection-01.json`.

The importer now preserves view catalog rows through the shared transactional KV
interface in an unpublished namespace. It loads ordinary tables and data first,
then opens a fresh SQL connection before restoring triggers. The original three
legacy-view cases pass on both engines without changing their fixture or SQL
expectations. Review also reproduced lost page-size settings for view-only
fixtures; initializing the format in the catalog transaction fixes both failures.
All six selected corpus occurrences and both runner unit tests pass on each
engine, with strict corpus lint and immutable source checks passing. Earlier
compile and test-inspection failures remain recorded. This is a corpus importer
change, with no new production SQL API. See the
[fixture import evidence](../testing/turso-sql/corpus-fixtures.md#preserving-legacy-view-catalogs).

Checkpoint support now has an isolated shared-KV implementation using Mako's
existing durable shard checkpoints. RocksDB histories pass. Masstree's first
run failed on a subsequent metadata-read RPC timeout; the same captured binary
passes fresh histories, but the original cause is unresolved. Managed membership
changes, prepared intents, and unknown commits now pass on both engines. A
separate Masstree recovery GET timeout remains open despite fresh passing
histories. Final strict KV and runtime library lint pass. SQLite checkpoint
mode and counter behavior now passes its scoped frontend and native adapter
checks, as recorded above. A reduced corpus failure
reaches `PRAGMA wal_checkpoint` inside the foreign-key deferral test and
reports that logical-storage checkpoints are unimplemented. The same captured
runner and unchanged fixture reproduce it on a new private history in
`sql-corpus-fk-defer-before-01.json`. This is coverage for the bridge, not a
separate established foreign-key defect. See the
[checkpoint contract and gates](../testing/turso-sql/recovery-checkpoints.md).

The C checkpoint API has a separate frontend draft. Build12 matches all 60
differential modes in 261 observations, including fresh WAL visibility,
paused readers, callbacks, reset and schema reprepare. It passes 1,882 core
and 18 binding tests, strict binding lint and four header checks. Core lint
adds no findings to its 104-diagnostic baseline. The broader run exposed an
execution guard that rejected the checkpoint's own resumption after I/O.
The ownership correction passes all five suspension tests and 488 other
integration tests, including direct API fault, crash and multiprocess cases.
The corrected build's native SQL run reports 24,464 passes with 873 skips.
All 60 C modes also pass with fixture ASan, UBSan and leak detection; the
linked database libraries are uninstrumented. Ten new direct API fault and
multiprocess cases pass with all 52 prior cases. Allocation injection then
reproduced lost parameter bindings during schema reprepare. The fix registers
replacement dependencies before resetting statement state; the same fault
now preserves bindings and permits reset and retry. Stage04 retains the
nineteen-file draft and failing-before evidence. Native provider checks
complete on both engines with five failures: two projection cases per engine
and a RocksDB DDL timeout. All other selected checks and both owned lint runs
pass. The original failures are preserved; library sanitizers remain open. Persistent
Mako SQL checkpointing is still unsupported.
Mainline fetch 85
finds `ad12db5ee` already included; no merge is required.

The Mako continuation also exposes a record-limit cleanup defect. Reduced
INSERT and UPDATE cases return clean errors in autocommit but panic inside
BEGIN or SAVEPOINT after exceeding the then-current 1 MiB record limit. The
provider advances its write-generation marker before rejecting the record,
which the frontend interprets as a write without statement rollback coverage.
`sql-record-limit-before-02.json` retains four reduced failures and two
autocommit controls. Twelve model tests then reproduce eight INSERT/UPDATE
panics and four REPLACE cases that lose or change the old row. An isolated
frontend fix adds statement rollback protection for logical SQL writers.
All twelve cases, 187 earlier model cases and 293 other focused tests pass.
Eighteen additional provider-error and interrupted-write scenarios now pass
with all 202 logical-storage tests. Native fixtures reproduce four failures
per engine before the correction, then pass all nine record cases per engine
with the combined candidate, including row and index preservation. All eight
original failed histories are retained. Broader native checks expose five
aggregate-error regressions: the added storage safeguard undoes earlier rows
that SQLite keeps. Two model reproductions fail, and both SQLite references
agree. A revised guard distinguishes logical mutation failures from ordinary
SQL errors. Both reproductions, all 204 logical-storage tests and another 293
lifecycle, transaction-error, extension and BLOB tests pass. Actual allocator
faults then reproduce six process aborts during statement-mark stack growth.
Reserving that space before creating the backend mark makes all six recover
cleanly; all 208 isolated logical tests pass. The policy and allocation
corrections together pass 210 logical tests and 293 other regressions. A fresh
combined candidate contains thirty changed files. Its standalone run passes
24,478 SQL cases with 873 existing skips, 602 integration tests, six actual
statement-frame allocation faults and the checkpoint allocation regression.
Core and binding tests, C differential checks, PostgreSQL compilation and
strict binding lint pass. The core lint audit retains the same 104 baseline
diagnostics, with none added or removed. Source hashes remain unchanged. Its
focused native run passes 56 of 57 cases on each engine, with source hashes
unchanged. All nine record cases, all eight aggregate-error modes, grouped
DDL, callback-error, rollback-reader and projection checks pass. The original
full DDL test reaches its 180-second deadline after 168 matching observations
on RocksDB and 132 on Masstree, out of 192. Both failures remain inherited in
the completed broader native run. Other frontend allocation failures,
larger-record support and the unresolved native timeouts remain open. See the
[rollback correction](../testing/turso-sql/logical-write-rollback.md).

The corrected broader run completes with source hashes unchanged. Of the
197 remaining cases per engine, RocksDB passes 195 and times out in two;
Masstree passes all 197. Both strict owned lint checks pass. Serial full-DDL
diagnostics pass all 192 observations in 124.13 seconds on RocksDB and 54.95
seconds on Masstree, using the same captured executables and 180-second limit.
The two earlier full-DDL timeouts remain inherited failures. The run's
`scoped_checks_passed` result is false. The corpus was active during part of
this run, so these timings are not idle performance baselines. The terminal
record is `sql-corrected-native-regressions-02.json`; socket observation
finishes with 1,129 samples in `sql-native-socket-observations-02.json`.

The native checkpoint run also exposes an existing compound-sort regression.
The integrated parent and checkpoint draft both evaluate an unused UNION ALL
expression that SQLite skips. Dropping the compound's redundant order leaves
copied arm orders behind. A separate draft has seven failing SQL reproductions
and seven passing boundary controls, with expectations verified against both
SQLite reference builds. The correction passes all fourteen cases, 610 C
projection observations, 24,478 frontend SQL tests and the focused Rust checks.
All six original projection groups now pass on both Mako engines, with 610
observations per engine. The combined candidate passes all 24,478 standalone
SQL cases, 508 integration cases and the checkpoint allocation regression;
the later corrected candidate includes the rollback fix above, but its
unresolved native timeouts still prevent qualification. See the
[compound order correction](../testing/turso-sql/compound-order-elision.md).

The earlier combined native run also finds a fixture-setup failure with a
saved Commit reported as pending after SRPC reply error 107. The rollback-reader
fixture aborts before its third observation. All 70 history files are preserved
in `sql-rollback-reader-unknown-commit-01.json`. Read-only WAL inspection finds
the Commit decision and both participants' Commit completion records. Recovery
on a separate copy resolves the original Commit twice around inspection of
the expected empty table. No SQL is replayed; the failed reply's cause remains
open.

That earlier run also finds window-allocation and window-access setup failures
after 27 and 31 matching observations. Both histories are copied and verified
in `sql-native-setup-failures-01.json`, which also retains the corrected
candidate's DDL timeout. The window-allocation failure reports a saved Commit
and an RPC deadline; its WAL contains both participants' Commit completions.
The last transaction visible in the window-access WAL has Abort completions
on both participants. These records do not explain the original setup errors.

Two instrumented 24-observation DDL runs complete and match expectations.
The second records 1,103 file-sync calls; their interval union spans 62.94
seconds of its 75.42-second run, with calls up to 4.19 seconds. A separate
two-writer file-sync control completes 128 calls in 1.80 seconds, with a
maximum of 0.12 seconds. Tracing and concurrent work differ between these
runs. They provide storage-latency context, not a cause for the original RPC
failures or a replacement for the timed-out tests. The records are
`sql-rocks-ddl-sync-profile-01.json`, `sql-rocks-ddl-sync-profile-02.json` and
`sql-durable-sync-control-01.json`. Recovery of the two window-failure copies
now succeeds after the saved endpoints become available. Both original IDs
resolve consistently around read-only inspection, without SQL replay.

The earlier run also finds a Masstree catalog-initialization failure before
any rollback-reader observation. Its WAL contains the coordinator's Commit
and local completion plus the other participant's PrepareWriter. A fresh copy
recovers the original Commit and reads the expected empty catalog. All four
saved-history recoveries pass with original files unchanged. The initial
recovery setup failures remain preserved. The corrected broader native run
completes after those recoveries, using a new artifact directory and the
same deadlines. Those fresh results do not explain the historical RPC failures. See the [recovery evidence](../testing/turso-sql/saved-transaction-recovery.md).

The separate `sqlite3_trace_v2` draft now matches 78 of 81 differential modes,
with 1,113 observations in the matching modes. Its C handle owns the actual
internal schema statement. ALTER rebuilds catalog objects through that
statement, exposing tables and explicit indexes after their row callbacks
return. Nested queries, rollback, temporary triggers and configured attachments
match the SQLite references. Interrupted native writers now roll back their
transaction. Reopened-schema tracing, CHECK validation's helper query and the
standalone C binding's default ATTACH feature gate remain open.

Broader checks of build15 caught two regressions: schema reload lost inherited
domain defaults for existing short records. The correction retains those
defaults while resolving column types. Build16 passes all 171 cases in the two
affected SQL files and the 81-mode C comparison above. Its full regression
suite then catches four catalog rename failures: automatic indexes installed
after explicit indexes reverse SQLite's index enumeration order. The captured
runner reproduces those failures. The full run ends at 24,460 passes and four
failures, retaining 873 skips. Build17's ordering correction then passes
all 24,464 SQL cases, 1,882 core tests, 18 binding tests and 204 integration
tests. PostgreSQL compilation and strict binding lint pass, while core lint
retains the same 104 baseline findings. The 81-mode C comparison still has
78 matches. Build15 and build16's failures remain recorded. Build18 adds actual
schema-loader statement ownership and fixes the original reopen case, eight
of nine lifecycle modes and the reentrant view case. Interrupted prepare has
the wrong result code, and index publication is delayed. Additional probes
reproduce automatic and expression-index visibility gaps; the standalone
WITHOUT ROWID case stops at its existing feature gate. Build19 fixes the interrupted-prepare result and ordinary/expression index
visibility. It matches 91 of 96 modes in 1,237 observations. The two new
automatic-index cases differ before their roots load; the later regression
result is described below. These drafts have not been integrated or qualified against
native Mako storage. Build19's functional checks pass, but two new core lint
findings keep its qualification false. Build21 fixes those findings, separates
automatic-index definitions from root installation, preserves legacy statement
error diagnostics and enables standalone ATTACH/WITHOUT ROWID by default.
It matches 102 of 103 modes in 1,292 observations. Its broader checks pass
24,464 SQL cases, 1,882 core tests, 18 binding tests and 204 integration tests.
Core lint matches the existing 104 findings and strict binding lint passes.
Targeted quick_check support is a prerequisite for the remaining ALTER CHECK
helper case. Build22 matches 25 of 26 new target/argument comparisons, with a
numeric table-valued argument still failing. Build24 corrects that conversion
and adds actual pragma statement owners. Build25 matches all eight new helper
lifecycle modes after correcting terminal busy state and exec whitespace.
Build27 consumes the actual targeted check after schema reload. Build29 adds
schema-retry profiling, actual main catalog reads and retained connection
diagnostics. Its broader run passes 24,471 SQL cases, 1,882 core tests,
18 binding tests and 204 integration tests; strict binding lint passes and
core lint retains its 104 baseline findings. The preceding diagnostic
expectation and lint failures remain recorded. Both SQLite references support
the corrected WITHOUT ROWID ALTER error expectation.

Build30 separates a failed native main DDL description from the surviving
schema used for commit publication and savepoint snapshots. Five publication
and rollback scenarios match, along with the two exact main lifecycle modes.
The broader build30 run passes 24,471 SQL cases, 1,882 core tests, 18 binding
tests and 204 integration tests, with unchanged core lint findings and passing
strict binding lint. Build32 extends deferred caches and actual catalog reloads
to TEMP and attached databases. All 29 rollback, publication and reload
scenarios now match both SQLite references, alongside the original 103 trace
modes, 11 ALTER validation modes and three peer retry modes. Build31's three
edge-case failures and source remain preserved. Build32's broader run stopped
at one new clone-assignment lint.
Build33 corrects it and passes the same focused modes. Its broader run passes
24,471 SQL cases, 1,882 core tests, 18 binding tests and 204 integration tests,
plus strict binding lint and PostgreSQL compilation. Core lint retains the
104 baseline findings; source hashes remain unchanged. Logical catalog reloads and rollback-cache timing remain open. These
standalone results do not qualify the changes against native Mako. See the
[tracing evidence](../testing/turso-sql/trace-v2.md).

The corrected broader native run also times out in the original function-access
origin case after 199 of 264 matching observations. Its history, binary identities,
output and sampled socket metadata are preserved in
`sql-corrected-origin-timeout-01.json`. The 180-second deadline is unchanged;
partial matches do not qualify the case. A window-access case also reaches its
32 matching observations and success marker, but the enclosing native process
times out. That separate history is retained in
`sql-corrected-window-access3-timeout-01.json`. Only 28 files remain after
interrupted cleanup, so this second copy is incomplete; its limits are recorded
in `sql-corrected-window-access3-history-limit-01.json`. Both timeout causes
remain open. Fresh instrumented serial runs of the same captured cases
complete in 100.54 and 81.00 seconds, with all 264 and 32 observations matching.
The measured file-sync interval unions span 57.91 and 36.38 seconds; directory
deletion is brief in these fresh runs. These profiles do not establish the
cause of the earlier timeouts. They are retained in
`sql-corrected-native-outlier-profile-01.json` and
`sql-corrected-native-outlier-profile-analysis-01.json`.

The broader RocksDB-backed Mako corpus reached 9,254 passes, 23 failures,
40 errors and 53 skips before its four-hour discovery bound. That earlier segment stopped within
`parenthesized-joins.sqltest`; the four-segment audit above now covers the full
selected file inventory. The
terminal audit verifies the frozen sources, captured runner, fixtures and logs.
It also corrects the driver's counters, which missed ANSI-colored status
markers. `sql-full-mako-discovery-05.json` retains the original result;
`sql-full-mako-discovery-audit-05.json` records the verified counts and every
failure, error and skip. The retained continuations complete discovery;
functional failures still require fixes without changing expectations or
treating skips as passes.

Initialization diagnostics now retain the underlying storage message alongside
the SQL description, error kind and transaction identity. The regression first
failed because that message was lost; all five C API unit tests and strict
owned lint pass after the fix. The patch was applied only after the corpus
became terminal and its source audit passed. Records are
`sql-initialization-diagnostics-01.json` and
`sql-initialization-diagnostics-applied-01.json`. This improves diagnostics;
the historical initialization failures still need root-cause fixes.

The current frontend checkpoint, `8f233f15a316f3c356fe762394adbc07881d08d2`,
adds `sqlite3_bind_value`. It copies protected and unprotected values, preserves
their current type and bytes, and leaves source destructors and JSON subtypes
behind. All 17,707 selected C observations match, including table writes and
subsequent reads after releasing the source. Binding tests, strict lint,
C/C++ headers and C fixture sanitizer checks pass. The native selection has
50 checks and 17,726 observations per engine, split into verified groups.
Both engines pass that complete selection, including every parent binding
control, plus strict owned lint. All 108 terminal rows and the artifact audit
pass. The 115-patch series and four provider changes are integrated. The parent
initialization failure remains open. The broader corpus result is recorded above.

Parent `a2cd264f8d164fe71ed36cd6f08e257bf9a28c75`
adds `sqlite3_bind_blob64` and corrects destructor calls when text/BLOB bindings
reject a statement or parameter. Its 4,098 C observations match SQLite,
including 3,784 new observations. Eighteen binding tests, strict lint, four
C/C++ header checks and eight C fixture sanitizer runs pass. The linked database
libraries remain uninstrumented. SQL/core sources are unchanged. Its native
selection has 30 checks and 4,098 observations per engine. RocksDB passes all
30 checks; Masstree passes 29 checks and 4,097 observations. The default callback
control failed with BUSY during catalog initialization, before callback SQL.
Both engines pass strict owned lint. Its failing result and 52-file history are
retained. Thirty fresh diagnostic attempts pass with the captured library, but
the original cause remains unresolved. The latest checkpoint repeats all of
these controls; a later pass does not close this runtime issue.

Parent `2cfc23fb3f3275be656abac91b52cb111aedb564`
fixes VALUES syntax diagnostics. All 4,473 selected C observations match SQLite.
The full frontend SQL suite passes 24,464 cases with 873 existing skips; 50
parser, 187 logical-storage and 54 depth-limit tests pass. Strict parser,
frontend and C binding lint and PostgreSQL compilation pass. Its native
selection has 24 checks and 4,473 observations per engine. Its first native
run stopped after three passing build steps because four test names were
mapped incorrectly. No selected case ran. The corrected runner verifies all
24 names against the captured binary. Both engines now pass all 24 checks,
4,473 observations and strict owned lint with the original deadlines. All 56
terminal rows and the artifact audit pass. The failed record remains available.

Parent `ff493c1ca28dbde1dbdc9e8f2292e9ecd89794b1`
adds `sqlite3_result_blob64` and fixes the existing text/BLOB setters' destructor
order when they reject an oversized input. All 14,769 selected C observations
match, including 1,395 new observations. Binding tests, strict binding lint,
C/C++ headers and six C fixture sanitizer runs pass. The SQL core is unchanged.
Both native engines pass its 85 selected checks and 4,134 C observations per
engine, plus strict owned lint. All 178 terminal rows and the source/binary
audit pass. The subsequent VALUES native run also passes both engines.

Parent `1ab26e4ea710a520547fd9a1c50e1ddff3c2e728` adds
`sqlite3_result_zeroblob` and `sqlite3_result_zeroblob64`. All 13,374
selected C observations match SQLite, including 321 new zero-BLOB observations.
Binding tests, strict binding lint, C/C++ headers and C fixture sanitizer checks
pass. The database libraries remain uninstrumented. This addition leaves the
SQL core unchanged. It materializes BLOB bytes, so SQLite's deferred allocation
behavior remains a compatibility gap. Both native engines pass all 11 selected
checks and 1,702 observations per engine, plus strict lint. The terminal record
has 30 passing rows, and its source/binary audit passes.

Its parent, `f6a1b088ed9a2e37090c19e9537666b7ea1807a4`, preserves Mako readers'
views and saves local table/index cursor positions
before rollback restores pages. It builds on `20e7a1ee0`, which fixes callback
error rollback, failed DML change counts, named-savepoint cleanup and
`SQLITE_IOERR_NOMEM` reporting. It includes the preceding
`sqlite3_result_error_code` and `sqlite3_result_value` implementations, raw-byte
and JSON value preservation, and callback schema retries.

All 32,106 selected C observations match SQLite. The new 120-case rollback
probe originally had 72 mismatches, including 36 crashes; all now match both
reference builds. Its C sanitizer checks pass with the linked database
libraries uninstrumented. Regression checks pass 2,367 Rust tests, all 24,455
frontend SQL tests with 873 existing skips, and 24 PostgreSQL scalar-subquery
cases. Twelve existing Rust tests remain ignored. One unchanged test fails
before SQL because its explicitly requested `io_uring` backend is unavailable
in this container. That failure is retained. FTS and PostgreSQL compile, strict
C binding lint passes, and core lint adds no findings to its 104 existing ones.

Native Mako qualification remains incomplete. The merge checkpoint finished
302 selected checks and 45,385 C observations on RocksDB. Masstree passed 301
checks and 45,378 observations; one initialization failed after a saved Commit.
Recovery of a copied history returned Commit twice, and an unchanged fresh
recheck passed its seven observations. The original timeout remains unresolved.
The later result API run passed scalar ownership, then exceeded its deadline
in the error-code fixture. Its partial output and history are retained.

Native qualification of parent `20e7a1ee0` passes all 325 selected checks and
59,729 C observations on each engine, plus strict owned lint. Its terminal
record has 658 passing rows, and the audit verifies source, library and binary
identities. Smaller fixture groups preserve every original scenario with the
same deadline per group. The reader
checkpoint has a separate provider with 89 suites and 468 modes. Its planned
native selection is 115 checks and 4,230 C observations per engine. Both engines
pass that complete selection and strict owned lint. All 238 terminal rows pass;
the audit verifies source, library, binary and log identities. The zero-BLOB
run started after this audit.
The two full 61-case main/TEMP callback probes each retain one local-storage
difference: direct ROLLBACK returns BUSY with a paused RETURNING statement.
The inventory at that checkpoint had 152
missing reference functions, three missing globals and eight aborting stubs.
Nested connection-wide allocation-failure handling remains open. Mainline fetch
64 found `ad12db5ee` already included; no merge was required.

The maintained series now includes all 26 runtime frontend commits and four
provider changes. The 115 patches reconstruct tree
`0a83f22b6078b5b31b6847f94523fd5f5190e3e6` exactly. Integration verifies the
original 89-patch checkout, applies the incremental patch without resetting it,
and verifies the resulting source and provider hashes.
`sql-runtime-integration-land-01.json` records the checks, backups and retained
parent failure. The latest native selection repeats every parent binding mode
with the same expected observations. The parent audit remains failed, and the
initialization issue and earlier native liveness failures remain open.

Revalidation on `ff493c1ca` matches all 484 cold-view and 484 primed-view
observations; their previously recorded failures were stale. Both modes are
included in the passing native BLOB-result selection. The original value-length probe
also matches. The remaining schema probe has 24 diagnostic-tail differences.
SQLite's own release/debug builds differ in two instruction-limit observations,
so their allocation thresholds need separate accounting.

The VALUES parser checkpoint fixes all 13 differences in the 92-case
syntax probe. It rejects ORDER BY/LIMIT at the keyword after a final VALUES term
and reports a stray closing bracket at the correct byte. Both SQLite reference
builds agree on all 92 observations. Six new SQL regressions fail against the
archived parent and pass after the fix; three valid controls pass throughout.
Native qualification of that selection now passes both engines. This checkpoint
does not close the instruction-budget or schema-error-position gaps.

Full compatibility is incomplete. The
[runtime-limit record](../testing/turso-sql/runtime-limits.md) records source
identities, regression failures and remaining gaps.

Patch 0074 implements application window callbacks and synchronous SQL writes
from callbacks. Its frontend tree is
`8ed1d505880df60aab80229667f3494f227862bc`. Finalizers run before commit.
Statement rollback invalidates persistent write cursors while local result
buffers can finish. Logical statement marks stay alive until their retained
child statements finish.

Both RocksDB and Masstree pass 63 fresh-process C API cases and all 4,309
SQLite comparisons, including 836 window observations. Ownership tests,
strict Clippy, C/C++ headers and the production dependency checks pass.
The changed transaction paths also pass 305 native SQL, eight replication,
eight distributed and 36 SQLite differential cases on each engine.
The frontend separately passes 24,162 SQL cases with 873 existing skips,
179 logical-storage tests, 48 extension tests, 49 lifecycle tests and 1,874
core tests with nine existing ignores. See the
[window checkpoint](../testing/turso-sql/window-callbacks.md) for source
identities, failures found during development and the passing records.

The first full-Mako discovery was interrupted after 122 reported passes and
no reported failures. Its runner could execute 61 cases before reporting the
first failure even with one job. Patch 0075 bounds dispatch and passes 313
runner tests with no new Clippy diagnostics against the pinned baseline.
The interrupted run remains partial evidence. See the
[runner checkpoint](../testing/turso-sql/runner-dispatch.md).

Read-only corpus fixtures now share an immutable imported namespace through
fresh connections. Writable fixtures still receive private copies. Both engines
pass the expanded isolation tests, strict runner Clippy and eight unchanged
generated-default SQL executions across two layouts. They copy zero fixture
objects after import. The previous runner copied 22,767 objects for every read-only case.
See the [fixture reuse checkpoint](../testing/turso-sql/readonly-fixture-reuse.md).

The bounded full-Mako run reported 130 passes before a grouped aggregate hit
its unchanged 90-second deadline. Positioned cursor reads were repeatedly
seeking the same row. Two native restart regressions exposed authority bypasses
when validation used private metadata or metadata on a different owner from
the row. The candidate now asks the shared KV provider to validate every
original participant before reusing an untouched active record. Other sources
keep full seeks. Both engines pass the seven direct cursor tests, all 152
shared KV contracts, strict adapter/KV/runtime Clippy and six unchanged
aggregate executions. The current source also passes 305 native SQL tests,
36 differential histories, eight replication and eight distributed histories
per engine. The C API passes its 63 cases and 4,309 observations on each engine.
The first Masstree KV attempt had an unexplained participant-completion timeout;
its saved Commit resolves on a copied history and a full recheck passes, but
transport liveness remains open. See the
[cursor work](../testing/turso-sql/cursor-record-reuse.md).

The next full RocksDB run reached 822 passes and stopped on an ANALYZE query
plan mismatch. Patch 0076 fixes a statistics loader that required Turso's unused
native pager to be initialized. All 181 logical models pass. Both Mako engines
pass the two new current/reopened-frontend histories, all seven unchanged stat1
SQL cases and strict adapter Clippy. See the
[statistics checkpoint](../testing/turso-sql/analyze-statistics.md).

The next full-Mako run reached 950 passes and stopped on
`btree-interior-divider-page-size.sqltest`. Mako's logical allocation units and
SQLite's physical B-tree page counts differ: the 96-row case uses 49 units
versus 43 pages. The capacity contracts need further design and qualification.
Original and unbounded diagnostic runs on both engines are retained in
`sql-physical-page-counts-result-01.json`; this is not a disk-exhaustion failure.
The original corpus failure remains open.

Continue the full SQL corpus over actual Mako storage after the bounded run
recorded above. Cover all upstream directories and owned SQL regressions
on RocksDB with failure reporting throughout the run. This lets discovery
continue past the known page-count mismatch without changing its expectations
or marking it passed. Preserve each failure and its native history. Bound the
run by time and available disk space; an interrupted run remains partial.
Reduce and fix the semantic failures, and resolve the physical-metric contract
separately. Unexecuted cases and capability skips do not count as passes.
Qualify the complete selection on both engines before closing corpus coverage.
Existing frontend corpus results and selected Mako slices remain separate
evidence.

Application API patches 0077–0085 are now integrated, with frontend tree
`0c979dc7e84359b42eec4bb0c6c57a5217afa2dc`. They implement sleep, reallocation,
serialized C calls, binding ownership, result-parameter evaluation, column/table
metadata, schema-cache rollback and retry, and aggregate-error statement journals.
The C attachment configuration API captures mappings for future connections and
keeps existing connections alive after registration handles close.

The permanent C fixtures contain 125 modes and 698 expected observations.
RocksDB initially matched 117 of 121 modes; three BLOB opens were unsupported
and a deferred-FK failure lost its extended code. Masstree also had two grouped
test timeouts. The extended-code fix now passes on both engines. Splitting the
fixture modes into separate tests preserves the 180-second deadline and passes
all 39 affected Masstree metadata/ownership modes. All 53 focused checks and
strict C API Clippy pass. Failed histories and timeout logs remain retained.
See the [metadata checkpoint](../testing/turso-sql/c-api-metadata.md).

The final integrated metadata source now also passes the older native C API
suite on both engines, with 63 cases and 4,309 observations per engine. Logical
BLOB support is being qualified in isolated drafts. The frontend matches 30
reference modes and passes 1,881 core tests, 184 logical models, both binding
profiles and five checkpoint tests. The Mako provider passes its 34 C checks on
each engine, five SQL transaction histories and two participant-restart histories
per engine. Two older frontend tests have had their intentional SQLite divergences
replaced with the verified SQLite expectations; all 44 BLOB integration cases
now pass. Strict adapter and C API Clippy also pass on both engines.

The next isolated frontend draft stores TEXT as bytes and checks UTF-8 only
when an API requires a Rust string. It fixes the sixth Mako SQL history: raw TEXT
written through a BLOB handle can be read after commit by a fresh BLOB handle
and by SQL. All six scoped BLOB histories pass on each engine. Two SQL regressions
and 42 C observations also match SQLite. The subsequent Unicode, pattern,
JSON-quote and formatting changes pass all five extended SQL cases, 130 formatting
queries and 176 C formatting observations. These include malformed bytes,
character and byte precision, padding, quoting and C character-code arguments.
The first full core run exposed a numeric whitespace regression and five obsolete
byte-rejection expectations. After correction, all 1,881 core tests pass with
nine existing ignores. All 184 logical models, 44 BLOB integration cases and the
direct raw-text integration case pass, as do 20 statement integration cases and
the C binding suites with 18 and six tests. The final C comparison matches 42 raw
text observations, 176 formatting observations and 14 callback/expanded-SQL
observations. The PostgreSQL frontend, server and CLI now compile with checked
string conversion. Its 178 frontend unit tests, 45 server tests and 63 embedded
tests pass. One primary-key constraint-name failure also occurs on the unchanged
BLOB base and remains open.

The JSON draft now preserves bytes in documents, values, keys, paths, aggregate
labels and table-valued iteration. It passes 171 new reference queries and all
1,365 existing JSON cases. The core run passes 1,880 tests and fails one obsolete
JSON key replacement expectation; SQLite confirms that the raw byte must remain.
After correcting that expectation and formatting the changed code, all 1,881
core tests pass with nine existing ignores; all JSON cases still pass. The new
Mako history for JSON expression indexes, uniqueness and rollback passes on
both engines, together with all six BLOB histories on each.

The next checkpoint fixes optional Serde reads with typed binary byte buffers.
Valid and raw TEXT round-trip through JSON, bincode and CBOR. Legacy bincode
strings still load; legacy CBOR text tags require the documented conversion.
The full core run with Serde passes 1,884 tests with nine existing ignores.
The 184 logical models and both C binding profiles pass. An obsolete JSON
integration assertion was updated after 16 SQLite reference queries confirmed
raw key bytes; all 44 BLOB integration tests then passed. Rust and PostgreSQL
consumers compile. Both engines repeat the seven scoped SQL histories. The
SQL/C comparisons pass, including all JSON and formatting cases. Clippy adds
no diagnostics to the existing 105-finding baseline; it is not a strict pass.
The repeated-prefix byte-search probe falls from 4.12 seconds to 0.30 seconds
at 512 KiB in single runs. This is a scaling check, not a release benchmark.
Checkpoint 06 retains this source and the provider archive. Native C fixtures
now include the raw TEXT, formatting and callback probes; their combined run
is still pending. Broader recovery and compatibility gates remain open.

The [BLOB and raw-TEXT candidate](../testing/turso-sql/blob-raw-text.md) now
implements reopen within the same transaction. All 27 standalone C traces
match SQLite. The combined frontend passes 1,884 core tests, 184 models and 48
BLOB integration cases with I/O yields. Both engines pass the 22 scoped SQL
histories in total and their CLI raw-TEXT restart checks. The 89-patch replay
reconstructs candidate tree `34e900f08fe52536ad58029c6c9ac5409ab10c06` exactly.
The full frontend corpus passes 24,208 cases with 873 existing skips. Both
engines pass the direct cursor checks after participant restart. All 188 native
C fixture checks pass on each engine. The older suite also passes all 64 checks
and 4,309 C observations on each engine. All 27 new reopen modes pass on both engines. The worktree
now includes all 89 patches and the provider changes. The two consumer test
compilation fixes pass in the raw-TEXT draft and are included here; root-source
checks pass on both engines, including strict owned Clippy and production
dependency checks. The following fixture-import fix now preserves raw TEXT
bytes in this worktree and passes the complete corpus-unit suite and strict
corpus Clippy on both engines, after a retained failure at the old UTF-8 check.
The retained BLOB symbol inventory recorded 159 missing functions and three
missing globals against the pinned reference build, nine aborting stubs, and
43 declaration differences. The current inventory is linked above.

The next [isolated draft](../testing/turso-sql/runtime-limits.md) addresses
`sqlite3_limit`. Twelve probe groups against
pinned SQLite 3.50.4 retain boundary and connection-isolation observations;
the integrated frontend aborts in every group at the unimplemented API.
The expanded thirteen-group survey now matches ten groups: connection state,
columns, compound SELECTs, variables, function arguments, LIKE/GLOB patterns,
trigger depth, attachments, and SQL text length on cold and initialized
connections. Another 68 boundary and 16 saved-schema observations match SQLite.
Parser tests, the PostgreSQL frontend check and strict binding Clippy pass.
The fifth draft also passes core, logical-storage, BLOB and binding regressions.
Both engines match 237 selected observations across the first native run and
one unchanged Masstree trigger rerun. The first Masstree trigger case failed
before SQL execution because catalog initialization timed out after saving
Commit. Its copied history resolves to Commit twice, but the timeout remains
unexplained. A sixth draft fixes two retained reprepare failures by preserving
leading and trailing SQL whitespace. All 20 new observations match SQLite.
The expanded native set passes all 22 selected checks and 263 observations on
each engine, along with strict owned SQL/C-API Clippy. The frontend corpus
passes 24,208 cases with 873 existing skips. The public header also includes
the missing declaration exposed by the new consumer, which compiles and passes
against the corrected header.
The expression-depth draft now matches all 630 observations in its initial
expression/query/schema set. It keeps SQLite's semantic height separate from
Turso's stack guard, preserves construction error tails, and checks used CTEs
and cached views during planning. Stored-view expansion preserves reduced-leaf
heights; internal schema depth checks apply only when emitting an actual catalog
change. The expanded expression set now matches all 1,170 observations. View
creation passes all 484 observations; cold/primed window queries retain eight
differences. Broader DDL tests retain 24 error-tail differences.

Function-aware singleton IN now retains the parser's choice in the AST, using
connection-specific registrations. Stored views preserve that choice across
function flag changes. The standalone frontend passes all 1,620 function
observations, 198 flag-change observations and 396 primed peer observations. Native testing exposed an
unwanted schema reload after an expression-limit error. The logical retry path
now returns that error without replacing cached views. Both engines pass the
12 focused peer/schema/savepoint checks after the fix. The earlier broad native
run remains failed, with 33 of 35 checks passing per engine and two peer failures.
After the retry fix, all 184 logical models pass. A subsequent Sync bound on
the borrowed parser callback restores Parser's Send/Sync properties and fixes an
async-consumer build regression. The new thread test, parser/PG checks and both
native production builds pass. Nine cold peer schema-load differences remain.
Row-value lists now account for SQLite's internal VALUES
query and fixed row-wrapper height. All 816 cached-view cases pass. Parser-time
row-width validation and rejection of view parameters reduce the broader set
to 90 differences among 4,284 observations. The remaining differences involve
explicit multi-row VALUES and enclosing queries over stored views.

Parameter numbers and counts now use the connection limit during parsing,
including discarded expressions and unused CTEs. CREATE VIEW rejects parameters
before name checks, including IF NOT EXISTS. All 550 new observations covering
variables, views and error ordering match SQLite. A separate row-arity probe
matches 800 of 810 observations; ten scalar-subquery diagnostic differences
remain. A parser allocation regression fails before the fix and passes afterward. The
updated frontend passes all 46 parser tests, five view-parameter SQL tests,
PostgreSQL compilation and strict AST/parser/C-binding Clippy. Both native
backends pass all 10 focused checks and 2,006 observations, with production and
fixture builds and strict owned SQL/C API Clippy passing. The same source passes
1,884 core tests, all 17 stack-depth regressions, 184 logical-storage tests and
all 24,215 frontend SQL cases with 873 existing skips. Core Clippy retains
its unchanged diagnostic baseline. These results qualify this parser checkpoint;
the full Mako corpus and remaining compatibility gates are still open.

The following CAST/COLLATE checkpoint gives COLLATE its fixed SQLite height,
defers CAST's own construction check, and counts FROM subqueries against the
enclosing scalar expression's resolution budget. Both new parser regressions
fail before their fixes. All 1,456 observations for direct queries, FROM,
CREATE VIEW and cached views match SQLite; 34 of 364 enclosing-view observations
still differ. The expanded VALUES probe now has 46 differences among 1,417
observations, down from 70. A larger probe covering mixed constant and
nonconstant row segments records 143 differences among 2,327 observations.
Existing parameter and row-value checks retain their previous results.
Both native engines pass all 14 selected checks and 3,462
observations, including the four new passing modes. Production and fixture
builds and strict owned SQL/C API Clippy pass. The frontend passes 48 parser
tests, PostgreSQL compilation, strict AST/parser/C-binding Clippy, 1,884 core
tests, 17 stack tests, 184 logical-storage tests and all 24,215 SQL cases with
873 existing skips. Core's baseline of 105 diagnostics remains unchanged.
`sql-runtime-limits-checkpoint-08.json` retains the full patch, provider files
and the two-line formatting delta between focused and broader qualification.
The runtime-limit draft remains outside the integrated frontend patch series.

Checkpoint 10 preserves the original expression budget while planning
stored views. Name binding, WHERE/HAVING splitting, LIMIT/OFFSET, RETURNING and
shared GROUP BY subqueries retain that budget; aliases keep their source
expression's budget. A Rust regression fails before the fix. All 5,330 expanded
view observations now match SQLite, as do the older CAST/COLLATE, row-value and
VALUES suites: 14,788 focused observations in total. Both native engines pass
17 selected checks and 12,064 observations each, builds and strict owned
SQL/C API Clippy. The frontend passes 50 parser tests, PostgreSQL compilation,
1,884 core tests, 18 stack tests, 184 logical models, fuzzer compilation and
strict AST/parser/C-binding library Clippy. Two older simulator text-decoding
callers are repaired separately and verified by its build and relevant tests.
The final source passes 24,215 frontend SQL cases with 873 existing skips;
core's existing lint diagnostics are unchanged. The complete draft is retained in
`sql-runtime-limits-checkpoint-10.json`. The runtime-limit patch remains outside
the integrated series, and the full Mako corpus and compatibility gates remain
open.

Checkpoint 11 adds scalar subqueries in window-function arguments, including
correlated arguments, navigation functions and JSON aggregates. Planning checks
argument widths after resolving subqueries and preserves SQLite's scalar
column-count errors. A second fix keeps unnamed internal window columns from
hiding public result columns in views and derived tables. It retains original
expression names without overriding column-name pragmas.

The draft passes 68 focused SQL tests, all 24,283 frontend SQL cases with 873
existing skips, and 89 C API comparisons. Both Mako engines pass ten selected
native checks with 6,049 observations each. Their builds and strict owned SQL/C
API Clippy also pass. The final production source passes 26 statement-metadata tests,
PostgreSQL compilation and strict C binding Clippy. Core lint diagnostics remain
unchanged. `sql-runtime-limits-checkpoint-11.json` retains the patch, provider
files, failed intermediate attempts and qualification records. The runtime-limit
patch remains outside the integrated series.

Checkpoint 12 fixes names returned for window-query columns. Result columns
keep their table or view names, repeated rowid aliases keep their original
names, and parenthesized columns honor the naming pragmas. Three new Rust tests
failed before the fix; all 29 metadata tests now pass. All 157 C comparisons and the full
24,283-case frontend corpus pass with 873 existing skips. Each Mako engine passes
ten selected checks and 6,117 observations, plus strict owned SQL/C API Clippy.
PostgreSQL compilation and C binding Clippy pass; the core lint baseline is
unchanged. The original 20-case naming probe now has one remaining difference,
for unnamed derived-table numbering. The expanded metadata probe also retains
four scalar-subquery declared-type differences. The archived runtime-limit draft
is still outside the integrated series.

Checkpoint 13 preserves scalar-subquery source metadata through nested queries,
views, CTEs, UPDATE RETURNING and schema reprepare. Recursive CTE inputs report
no database name and derive their declared types from every SELECT arm. The
change preserves the recursive queue's execution affinities. All 35 Rust
metadata tests and 18 stack tests pass. The 173 scalar-origin C comparisons and
157 window controls match SQLite. The full frontend corpus passes 24,283 cases
with 873 existing skips. Both Mako engines pass twelve selected checks and
6,290 observations each, plus strict owned SQL/C API Clippy. PostgreSQL
compilation and C binding Clippy pass; the existing core lint diagnostics are
unchanged. The expanded window metadata probe now differs only on unnamed
SELECT numbering. The archived runtime-limit draft remains unintegrated.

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

The parent-query draft now retains those root heights and models SQLite's
simple SELECT and eligible UNION ALL flattening. It waits for the complete
outer query before validating nested window inputs. Stored window definitions
retain full expression copies, and generated inputs follow SQLite's terminal
and argument order. All 35 metadata tests and 49 depth/stack tests pass. The
original window matrix, expanded parent matrix and scalar-origin controls
match all 17,873 SQLite observations. The full frontend corpus passes 24,283
cases with 873 existing skips. PostgreSQL compilation and strict AST/C binding
library Clippy pass; core's 105 baseline diagnostics are unchanged.

A further 24-query probe finds 65 differences in 2,520 observations. These cover
named-window scalar budgets, correlated scalar inputs, subtype argument
deduplication, joined predicates, implicit scalar LIMIT and compound-query
limits and predicate pushdown. Both Mako engines now pass all 42 selected
native checks and 23,990 C observations each, plus strict owned SQL/C API
Clippy. The two earlier fixture-build failures remain recorded. Prototype 02
archives the exact source and qualification.

A separate named-window probe finds 97 depth differences in 1,995 observations.
A callback probe finds 15 differences in 19 cases, including incorrect rows
when Turso combines windows whose sort keys contain scalar subqueries. The next
pass will preserve separate window calls and match callback evaluation order,
then address the remaining depth cases. Runtime API integration and full SQLite
compatibility remain open. Mainline fetch 22 confirms `ad12db5ee` is already
included; no merge is needed.

The third window prototype fixes the original nineteen callback cases. It
keeps scalar-key windows separate, preserves call identities through rewrites,
evaluates window output scalars after inner layers, and sorts direct output
aliases by their selected values. Fifteen Rust regressions failed before the
change; all nineteen now pass, as do their C comparisons. All 49 depth/stack
and 35 metadata tests pass. The full frontend corpus passes 24,283 cases with
873 existing skips, including 2,496 window cases. The 17,873 existing C controls,
PostgreSQL compilation and strict AST Clippy also pass.

`sql-window-codegen-prototype-03.json` archives this incomplete draft. Core
Clippy initially finds two introduced cleanup issues; an existing UPDATE
diagnostic also has changed source text because of the new metadata field.
The subsequent cleanup removes all three issues. Audit 19 retains 104 baseline
diagnostics, introduces none, and removes the existing UPDATE warning. The expanded
callback matrix retains eight differences in 37 cases, covering aliases inside
expressions, wrapped aliases, correlated sort keys and empty inputs. Eighteen
additional Rust regressions reproduce eight failures, with 29 of the 37 cases
passing. The named-window depth
probe now retains 30 differences, down from 97; the separate depth-edge probe
still retains 65. There is no new native Mako qualification for this prototype,
and runtime API integration remains open. Mainline fetch 23 again finds
`ad12db5ee` already included.

The fourth prototype fixes five alias cases and both empty-window cases. Direct
output aliases retain their selected values, including parentheses, COLLATE and
computed projections; aliases within larger ORDER BY expressions remain separate
expressions. Scalar projection and sort-key subqueries run after row filtering.
Eight additional controls cover ordinary SELECT, VALUES, aggregates and LIMIT;
three ordinary SELECT failures also pass after the timing fix. The Rust and C
suites each pass 44 of 45 cases. One correlated sort failure remains.

`sql-window-codegen-prototype-04.json` preserves the exact source and provider
files. All 49 depth/stack tests, 35 metadata tests, 17,873 existing C comparisons
and 2,496 window SQL cases pass. The full frontend corpus passes 24,283 cases
with 873 existing skips. PostgreSQL compilation and strict AST Clippy pass;
core audit 20 introduces no diagnostics and retains 104 baseline diagnostics.
A further 17-case probe finds ten correlation and scalar-placement differences,
including the known failure and three queries with wrong rows. Its alias
controls pass. Sixteen distinct queries are added to the regression suite,
bringing it to 61 cases. The expanded Rust baseline passes 51 and fails ten.
The next pass retains each scalar query in its window
layer and moves only the correlated column inputs. Native Mako qualification,
runtime API integration and full compatibility remain open. Mainline fetch 24
confirms `ad12db5ee` is already included.

The fifth prototype fixes the correlation cases. Scalar subqueries stay in the
window layer that consumes them, and only their bound outer columns move through
the generated inputs. IN left operands and aliases of scalar/window expressions
retain their selected values. Two existing SQL regressions exposed a further
buffering error: scalar queries read the next input row instead of the current
window result. Saving those column values for output fixes both regressions.

The exact source `3a255c56a4fb9cbaa38c700b81154bdebbb2aa75` is preserved in
`sql-window-codegen-prototype-05.json`. All 63 callback regressions, nine new
operand/aggregate SQL cases, 74 C comparisons and 2,505 window SQL cases pass.
The final source also passes 49 depth/stack tests, 35 metadata tests, 17,873
existing C controls and 24,292 frontend SQL cases with 873 existing skips.
The explicit PostgreSQL unsupported-error test passes. Core audit 22 introduces
no diagnostics and retains 104 existing diagnostics; strict core Clippy remains
open. The displaced helper lint and stack-tracing attributes are restored.

Native qualification of this source passes on both Mako engines. Each engine
passes 43 selected checks, 24,064 observations and strict owned SQL/C API Clippy.
The final qualification record verifies the archived frontend, provider and
native library identities. This gate covers the selected window, depth, scalar
origin and view-budget cases; the remaining runtime limits are still open.

Expanded named-window probing finds 138 differences in 2,730 observations.
A separate set of 21 SQL regressions passes 15 and fails six before the next fix.
The failures include errors in unused definitions and incorrect error priority
between function arguments and window keys. PostgreSQL 16.15 oracle checks
confirm that it validates unused definitions, unlike SQLite, so the correction
must preserve that dialect distinction. The earlier edge probe retains 65
differences. Runtime API integration and full compatibility remain open.
Mainline fetch 27 confirms `ad12db5ee` is already included.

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

An isolated CTE/source-expansion checkout now retains lexical CTE definitions
without planning their expressions merely to make names visible. Actual FROM
uses plan each definition in its captured scope. Cycle checks use definition IDs
so an inner WITH can shadow an active outer definition. A separate expansion
pass checks source names, stars, USING, index hints and CTE column counts in
window subqueries. Stored views still resolve their own expressions eagerly.

Tree `fee11cc71769c1e9ed15868a04d180602d4a3451` passes 81 new SQL cases,
391 existing CTE cases, 54 depth/stack tests, 35 metadata tests, 63 callback tests
and two PostgreSQL controls. Its full frontend corpus passes 24,403 cases with
873 existing skips. Further boundary comparisons expose nine failures in twelve
cases, including clause order and discarded frame offsets. The follow-up passes
all 93 new SQL cases and all 391 existing CTE cases. Its full frontend suite
passes 24,415 cases with 873 existing skips; broader depth, metadata, callback
and three PostgreSQL controls pass. A private helper rename removes the only
introduced core lint diagnostic. The exact rename and formatting proof links
those checks to final tree `079d03524c2c4adfbed2bf83f8a5cfe6a337d8e2`, whose
rebuilt C library matches all 20,770 selected observations. Core lint still has
104 baseline diagnostics and does not pass strictly.

Native qualification first stops at disk exhaustion during compilation, before
any tests. An unchanged retry after compiler-cache cleanup passes all 118 result
rows across both engines. Each engine passes 55 selected checks and 26,887 C
observations, with production/fixture builds and strict owned SQL/C API Clippy.
Final source hashes match. The archived source-expansion checkpoint retains the
full patch, provider files and evidence. The original qualified source and
provider remain unchanged. Mainline fetch 34 confirms the latest commit is included.

Value-length work uses an independent checkout. Its 34-case C baseline has
25 differences after short aliases separate value limits from result names.
Checks for literals, scalar results, concatenation, blob allocation, records,
columns, aggregate output and formatting now match all 225 focused C observations.
The callback cases preserve later input evaluation after an aggregate length
failure and the exact callback error text. Before the formatting changes, the
value draft passes 31 executor tests, 2,620 window cases and 75 ordered-set cases.

Formatting now checks accumulator growth and conversion scratch buffers before
allocation. It preserves append order and replaces the old width and precision
caps with the connection bound. The final formatting draft passes 40 unit tests,
308 SQL tests and 176 existing C formatting observations. Core lint introduces
no diagnostics but retains 104 baseline findings; strict C binding lint passes.
The next draft fixes literal initialization across resets, independent prepared
statements, trigger subprograms and reprepare. C diagnostics retain SQLite's
step/reset behavior and clear on successful reprepare before callbacks can
observe or replace them. Trigger compilation checks source-preserving trace
labels against SQLite's 70-byte initial buffer. Later label overflow retains an
earlier SQL diagnostic while changing its result code to SQLITE_TOOBIG.

All 1,134 focused lifecycle and trigger observations now match SQLite. The 225
value/formatting controls and 128 existing C binding/callback/abort observations
also match. The basic C assertion program passes. The final source also passes
289 Rust tests, 1,025 trigger/foreign-key SQL cases, the PostgreSQL frontend
check and strict C binding lint. Core lint retains 104 existing findings with
none added. The two large trigger fixtures now have 99 modes; all partitions
preserve the original 990 observations. Native qualification then exposes a
missing Mako dialect delegation that recurses until the process exhausts its
stack. The stopped run retains all 71 completed result rows and three failing
histories. Explicit delegation removes those crashes in focused reruns.

Five literal retry diagnostics expose unnecessary recompilation after data
rollback. Reprepare counters confirm the cause. The draft now expires prepared
programs only when a restored main, temp or attached schema changes. Two new
regressions fail before the fix. The final draft passes all 186 logical-storage
tests and 158 transaction/lifecycle/reset controls, with no new core lint
findings. Native rerun 02 now passes all 284 selected checks and 29,148 C
observations on each engine, plus strict owned lint. The original crashes and
failed literal histories remain preserved with the passing rerun.

The metadata-length draft now checks result names, declared types and origins
on prepare and reprepare. Failed reprepare retains the old program and bindings.
EXPLAIN columns report no declared table type. All 1,744 focused C observations
match SQLite, including 375 new metadata observations and the original length
fixture. The draft also passes 367 Rust tests, PostgreSQL compilation, strict C
binding lint and 24,428 frontend SQL tests with 873 existing skips. Core lint
adds no findings but still fails strictly with 104 existing findings. The source
is `e6234dcc7662d532d7ba91160e4d4d44ba156982`; its Mako qualification is pending.

The next binding probe exposes 48 differences in 198 observations. Oversized
text/blob bindings are accepted, and lowering the limit after binding fails to
reject them at execution. The binding draft now matches all 198 observations
and the prior 1,744 controls. Twelve additional destructor-reentry observations
match. Its broader Rust run passes 322 tests but finds two extra statement-hook
notifications; the unchanged metadata parent reproduces both failures. A
correction keeps engine transaction accounting while notifying application
statement completion only for application roots. Both hook regressions now
pass, along with all 324 selected Rust tests and PostgreSQL compilation. A
C binding borrow-style lint finding is corrected. The final source passes
strict C binding lint, 1,954 C observations, the existing C controls and the
24,428-case frontend corpus with 873 skips. Source hashes prove that the last
C-only edit leaves the reused core and PostgreSQL checks applicable.

The hook commit is `9fb45d0e33f84bb489a71888e0c4d6e323c67ec4`; the binding commit
is `dde7621fe56cd32a44fd04b499a2b24c7da20213`, with combined frontend tree
`e49ddc7082faeb818b0eaf94cdf62ba28dfbea36`. The independent provider registers
70 suites and 414 modes. Combined native qualification selects 291 cases per
engine and is in progress. A separate result-callback probe retains 30 differences in 78
observations, including error persistence and result destructor timing.
Configurable lookaside, allocator pressure and other
ownership/allocation paths remain open. Runtime integration and the remaining
compatibility and recovery gates are still open. Mainline fetch 37 confirms
`ad12db5ee` is already included; fetch 39 reconfirms it.

The next work covers window expression depths, cold schema loading, VALUES
syntax and row/schema diagnostics. Unnamed SELECT numbering also remains.
Instruction and value limits remain incomplete. The independent stack guard
still rejects some input that SQLite accepts at its default expression-depth
limit.

The previous native checkpoint passes all 27 selected RocksDB checks and
1,383 C observations. Masstree passes 25 checks and 1,365 observations, but catalog initialization fails before
the column-limit case can run. Participant 1 times out after a saved Commit.
The failed history is retained; a copy resolves Commit twice, and an unchanged
fresh column case passes all 13 observations. The original native run remains
failed and the timeout remains unexplained. A second case encounters ENOSPC
during a schema change after two observations. Its history is retained.
Recovery on a copy returns UnknownCommit because registration is unavailable. The
original outcome remains unresolved. The unchanged fresh case passes after
obsolete compiler caches are removed. Both engines pass strict owned Clippy.

The same frozen source passes 1,884 core tests, all 17 stack-depth regressions, 184 logical-storage models and the full frontend corpus
of 24,208 cases with 873 existing skips. Parser, PostgreSQL and strict owned
frontend checks pass. Core retains nine ignored tests and its unchanged
105-message Clippy baseline. The earlier failed stack expectation remains in
the evidence record.

Value/record sizes, expression depth and instruction budgets remain unfinished.
The draft is not integrated. Its complete patch, provider changes and evidence
are saved in `sql-runtime-limits-checkpoint-05.json`. Every qualification in this
checkpoint uses the same frontend source. The latest mainline fetch,
`sql-limits-mainline-05.json`, still finds `ad12db5ee` already included in the
feature branch.

The earlier [reference investigation](../testing/turso-sql/window-callbacks.md#open-compatibility-work)
found BUSY for every independent writer. The
[buffered writer checkpoint](../testing/turso-sql/buffered-writers.md)
now passes those admission tests. The pinned release and the corrected
upstream build still disagree on out-of-order ABORT cleanup.
Broader recursive-destructor, callback-count and cleanup behavior still needs
qualification.

The earlier distributed local-participant timeout is still unresolved. The
new diagnostic runs and current passing recovery suite do not establish its
cause or a fix. Remaining phase 2–7 work includes cursor/cancellation behavior,
large records and reclamation, participant loss and interrupted migration,
application/extension compatibility, sanitizers, performance and packaging.
No compatibility inventory row is fully qualified.

Continue fetching and merging `origin/mako-dev` at stable checkpoints. Record
new mainline revisions and repeat checks affected by each merge. The current
mainline and integration identities are recorded with each checkpoint rather
than inferred from an earlier passing build.

## Architecture and ownership

```mermaid
flowchart TD
    App[SQL applications] --> Turso[Turso parser planner and executor]
    Turso --> SQL[Mako SQL catalog records and ordered cursors]
    SQL --> KV[Shared transactional KV client interface]
    Rocks[RocksDB compatible applications] --> Facade[mako-rocksdb]
    Facade --> KV
    KV --> Runtime[Mako distributed transaction runtime]
    Runtime --> Storage[Storage adapters sharding Raft and recovery]
```

Yesquel reused SQLite's query processor and implemented its storage operations
through transactional ordered maps. Its `dtree.cpp` provides an example of the
replacement boundary. Reuse that separation, not its old SQLite version or its
entire distributed tree implementation. Mako already supplies distributed
transactions and ordered storage. [Yesquel paper][yesquel-paper],
[Yesquel storage implementation][yesquel-code].

Turso has a `CursorTrait` and supports alternate cursor implementations, but
the trait exposes a concrete `Pager`. Its transaction, savepoint, and DDL
operations also call its pager or MVCC store directly. The implementation
therefore needs a persistent storage abstraction beyond the cursor trait.
[Turso cursor interface][turso-cursor], [Turso executor][turso-executor].

| Responsibility | Owner |
| --- | --- |
| Parsing, planning, bytecode, expressions, functions, SQL constraints and triggers | Turso |
| SQL catalog, logical table/index IDs, record interpretation, comparison rules, cursor adaptation | Mako SQL adapter with Turso types where appropriate |
| Transactional reads and writes, read consistency, savepoint storage effects, commit outcome | Shared Mako transaction interface |
| OCC, distributed prepare and decision, fencing, routing, migration, persistence, Raft | Existing Mako runtime and components |
| Sort buffers, ephemeral indexes, connection-private temporary data | Local execution storage, with correct SQL rollback semantics |

Turso's persistent MVCC store, WAL, page cache, checkpointing, and file locks
must not govern Mako-backed user data. Existing Turso storage can remain for
temporary execution and differential tests. Temporary state must never become
the sole copy of committed SQL data or schema.

Multiple SQL connections share runtime resources and own distinct transaction
sessions. Opening a connection must not start another shard server. Support
embedded SQL processing first. Multiple application processes must reach the
same distributed transaction service without opening its live RocksDB files.
The gateway's existing auto-commit sessions are not a SQL transaction transport.

## Shared transaction interface

Start from `Backend` and `Session` in
[`mako-rocksdb/src/backend.rs`](../../crates/mako-rocksdb/src/backend.rs), and
reuse the production coordinator adapter in
[`mako-rocksdb/src/runtime.rs`](../../crates/mako-rocksdb/src/runtime.rs).
Promote the reusable client contract into a small `mako-kv` package if the
phase 0 dependency inventory confirms that split. Preserve existing Rocks API
signatures and behavior through adapters or re-exports.

This is a client transaction boundary. The existing `mako-storage-api` serves
physical storage participants and must not become a route around distributed
coordination. The SQL adapter must not manipulate private STO write sets,
native rows, Raft records, or routing state directly.

The shared contract needs:

- Explicit session ownership, begin, commit, abort, stable transaction identity,
  and resolution of uncertain outcomes.
- Point reads, absence reads, puts, deletes, and read-your-writes behavior.
- Ordered, bounded cursor pages with seek and reverse traversal. Retain the
  transaction and routing context across pages, including empty ranges and EOF.
- A defined read-consistency guarantee before results reach the SQL executor
  or application. Document when a transaction must abort and restart.
- Savepoint marks, rollback-to, and release for staged effects, with cursor
  invalidation and continued use of the outer transaction.
- Typed failures, capacity limits, cancellation, and explicit resource cleanup.

Keep engine workers on their owning threads. Turso may suspend and resume an
operation; an affine Mako transaction must remain on its worker. Resumption
must complete the original operation without submitting it twice. Cancellation
after possible commit must preserve outcome resolution and fencing.

## Decisions that must be resolved early

### Read consistency and transaction outcomes

The Rocks facade provides OCC transactions and relaxed historical HLC reads.
SQL needs a certified fixed view before returning rows. Determine what the
runtime guarantees on every read, across
shards, and across successive scan pages. Certification at final commit alone
does not prove that rows already returned by `sqlite3_step` form a consistent
view. A transaction-local cache alone does not establish that guarantee either.

Choose and qualify a read model before exposing general SQL results. If the
runtime needs a consistent read view, incremental validation, or retained
history, implement it in Mako's transaction layer with the corresponding proof
and history tests. Buffering one statement may help a restricted prototype,
but does not by itself solve multi-statement read transactions. Do not import
Turso's transaction manager or serialize all writers to avoid this work.

One SQL transaction uses one Mako transaction across its tables, indexes, and
attached logical databases within the same Mako cluster. Integrate Turso's
implicit autocommit statements, explicit transactions, deferred constraints,
and active-statement lifetime rules. Read-only transactions must also finish
with the required consistency checks.

Specify `BEGIN DEFERRED`, `IMMEDIATE`, and `EXCLUSIVE` individually. SQLite's
locking promises cannot silently become ordinary optimistic transactions.
Normal independent writers should remain concurrent; any explicit stronger
reservation mode must have a documented, tested implementation.

Map definite conflicts and aborts separately from unknown commit outcomes.
Persist or otherwise recover the outcome identity before losing the SQL
session that owns it. Never report a definite rollback or automatically rerun
SQL after possible submission. Automatic retries also need restrictions around
returned rows and side-effecting user functions.

### Savepoints and statement failure

Support both named savepoints and the internal statement savepoints used for
constraint failure. A failed statement must preserve earlier successful work
when SQLite requires it. `ABORT`, `FAIL`, `IGNORE`, `REPLACE`, and whole
transaction rollback have different effects.

A provisional design is a savepoint-aware mutation overlay above a retained
Mako read transaction. Rollback restores staged mutations and cursor state;
retaining extra read dependencies is conservative but may cause additional
conflicts. Validate this design against Mako's existing mutation and read paths
before adopting it. If participant changes are necessary, specify them at the
shared boundary. Do not implement rollback by committing compensating writes.
SQL-visible state such as schema caches and deferred foreign-key counters must
roll back with the storage effects.

### Records and ordered indexes

Use logical database and tree IDs rather than persistent SQLite page numbers.
Represent rowid tables as signed integer keys and SQLite-compatible record
payloads. Indexes and `WITHOUT ROWID` tables require ordered composite records.
Keep the logical layout versioned and separate from Mako's internal metadata.

The first comparison experiment must cover integer/real equivalence and order,
NULL, text and blobs, ascending/descending columns, composite prefixes, unique
constraints, and collations. SQLite record bytes are not an order-preserving
KV key encoding.

Prefer direct ordered KV records when a proven encoding preserves the required
comparison. Arbitrary collation callbacks may require an adapter-owned ordered
tree whose nodes are Mako KV objects and whose comparisons use Turso's SQL
comparison routines. Choose using correctness tests and measured operation
counts. A custom tree must reuse Mako transactions for node changes and remain
free of its own distributed commit or replication protocol. Reject unsupported
collations explicitly during a prototype; retain them as compatibility work.

Catalog, tree allocation, schema versions, rows, and index changes share the
transaction. Read schema versions as dependencies and invalidate stale prepared
statements. IDs need safe allocation and lifetime rules across drop/recreate,
rollback, migration, and recovery. SQL DDL should use logical namespaces inside
configured Mako tables rather than require dynamic column-family creation.
Range placement must avoid putting every SQL record on a single shard.

### Bounds and compatibility

The Rocks facade has no savepoint API. Direct RocksDB keys are limited to
1 MiB; optional Masstree retains its 1,024-byte native key limit. Values are
limited to 16 MiB and batches to 4,096 operations and 32 MiB. Historical
iterators page within their HLC boundary; ordinary scan collections remain
bounded. Durable prepare records have a separate encoded limit.
See the [current API contract](../mako-book.md#rust-rocksdb-compatibility).

SQL scans must page without silently ending at an API collection limit.
Large records, composite keys, and transactions need an explicit strategy.
Chunking a value cannot make a transaction exceed the durable prepare limit
safely. Prototypes may reject over-budget statements atomically; broader
compatibility requires qualified changes to the underlying limits or storage
protocol. Never split a SQL transaction into independently visible commits.

Maintain a compatibility inventory separating upstream Turso gaps, adapter
gaps, Mako resource limits, and deliberate distributed extensions. The inspected
Turso baseline has incomplete window functions, generated columns,
`WITHOUT ROWID`, and C APIs. [Pinned compatibility document][turso-compat].
Those remain work for this project; keeping them in an inventory does not make
them compatible.

Apply the application API scope above when qualifying SQLite compatibility.
Pin the SQLite version used as the differential oracle. Track storage-facing
APIs separately: backup/restore, incremental blobs, serialization, `VACUUM`,
integrity checks, `ATTACH`, pragmas, extensions, and application bindings.
Mako's native distributed data layout will differ from SQLite's file layout;
import/export must translate it if file interoperability is required by those
APIs. Never return successful no-ops for unsupported storage operations.

Raw Rocks API writes into SQL-owned catalog, row, or index namespaces can break
SQL constraints. Enforce namespace ownership in both API paths and test
rejection of unauthorized raw writes. Cross-API row interoperability
requires a documented encoding and invariant-preserving access API; it is not
implied by sharing a transaction runtime.

## Phases and exit checks

The phase order is deliberate. Resolve backend separation, read semantics,
and index comparison before broad feature work. Each phase can span several
small patches. A phase finishes only when its exit checks have recorded results.

### Phase 0 Baselines and dependency inventory

- Pin a reproducible Turso source revision and SQLite oracle. Check toolchain,
  Cargo feature, native dependency, and license requirements inside Docker.
  Keep the Mako Rust toolchain pin unless a specific incompatibility requires
  a separately recorded toolchain change.
- Record the unmodified Turso test baseline and the relevant Mako Rocks API
  and upper-layer baseline. Keep pre-existing failures distinct from regressions.
- Inventory durable storage access from Turso connection/database setup,
  cursor creation, execution, transaction completion, savepoints, catalog,
  recovery, and specialized index methods. Include paths outside `CursorTrait`.
- Choose a reproducible dependency mechanism: reachable pinned source plus
  tracked patches or pinned fork commits. Avoid floating `main` dependencies.

Exit: reproducible commands and source hashes, a storage call-site inventory,
an initial compatibility inventory, and a buildable dependency strategy.

### Phase 1 Separate Turso execution from persistent storage

- Add a backend contract for sessions, cursors, logical tree/catalog operations,
  and transaction lifecycle. Split pager-specific cursor methods from logical
  record operations rather than satisfy them with dummy pagers.
- Implement logical sessions for an instrumented model backend. Retain native
  WAL/MVCC state machines behind existing backend selection and shared cursor
  operations. Keep ordinary table/index opcodes and SQL compilation reusable.
  The [extraction audit](../testing/turso-sql/storage-boundary.md) records why
  native storage retains its existing implementation instead of a second
  adapter around its transaction state machines.
- Exercise create table, insert, indexed lookup, update, delete, commit, and
  rollback against the model. Route schema writes through the same backend.
- Inventory any remaining direct durable pager or MVCC calls. Keep temporary
  storage explicit and separate from persistent table selection.

Exit: ordinary SQL reaches the model backend, existing Turso backend tests
still pass, and no persistent user-data operation bypasses backend selection.
If the change spreads through the executor, revise this boundary before adding
Mako integration. A virtual table or VFS demonstration does not pass this phase.

Checkpoints:

- 1a complete: optional pager capability for logical cursors, with native core
  and SQL regressions passing. See [evidence](../testing/turso-sql/cursor-capability.md).
- 1b complete: backend-owned sessions, catalog metadata and transaction
  lifecycle route ordinary table/index SQL to an instrumented model backend.
  See [evidence](../testing/turso-sql/logical-backend.md).
- 1c complete: named savepoints, shared reader lifetime and
  cancellation, with model regressions for schema/counter restoration and
  resumed operations. See [evidence](../testing/turso-sql/logical-lifecycle.md).
- 1d complete: audit and close unmapped persistent dispatch paths,
  including attachment, maintenance and extension entry points. Retain native
  dispatch with its existing state machines. See the
  [extraction audit](../testing/turso-sql/storage-boundary.md).

### Phase 2 Shared Mako client contract and SQL transaction semantics

- Extract the reusable Rocks session adapter with unchanged existing behavior.
  Keep its model tests independent of physical engines and Turso.
- Resolve and test the read-consistency model, including results observable
  before commit, absence reads, phantoms, and reads across participants.
- Add bounded cursor continuation, savepoint effects, cancellation, and outcome
  resolution. Preserve worker affinity and migration routing protection.
- Define SQL error/state transitions and explicit transaction modes. Audit the
  transport needed by external SQL processes; reuse the distributed coordinator
  rather than the auto-commit gateway or a second transaction implementation.
- Update core proofs and negative controls if a transaction invariant changes.

Exit: shared contract tests, existing Rocks API tests, and affected protocol
checks pass. Model histories cover savepoint rollback, paged reads, uncertain
commit, dropped sessions, and resumed I/O without duplicate effects. Any new
core guarantee also needs real-adapter qualification, not only a model result.

Phase 2 checkpoints:

- 2a passed: generic transaction identity, outcomes, errors, sessions and affine
  coordinator ownership now live in `mako-kv`. Column-family and Rocks
  write-option adaptation remain in `mako-rocksdb`, with its existing adapter
  entry point preserved. The [type/session checkpoint](../testing/turso-sql/mako-kv-types.md)
  and [runtime checkpoint](../testing/turso-sql/mako-kv-runtime.md) passed model,
  concrete Rocks/Masstree, production dependency/symbol and bounded upper gates.
- 2b in progress: the [concrete read histories](../testing/turso-sql/read-histories.md)
  reproduce mixed point, absence and empty-range observations across participants
  before commit rejects the attempt. Local Rocks scan pages retain their local
  snapshot. The [pinned SQLite oracle comparison](../testing/turso-sql/read-view.md)
  also proves that incremental validation alone misses fixed-snapshot timing:
  a later participant can advance the view without invalidating earlier reads.
  The [capture/check model](../testing/turso-sql/read-view-model.md) now passes
  exhaustive histories, formal proof and semantic negative controls. Rocks now
  implements retained capture/check with native metadata-race and storage
  conformance tests. The distributed path now captures all configured owners,
  keeps idle views alive and completes read-only views through saved decisions.
  Two-shard native histories pass, including stale upgrades and lost commit
  replies. Native schedules now also cover partial installation, participant
  restart, remote Raft leader loss and migration with an open view. Runtime,
  engine regression and production binary gates passed; the failure-schedule
  checkpoint passed all 78 bounded upper stages in 203.938 seconds. Masstree support followed in the
  retained-view and writer-counter checkpoints recorded below. Initial phase 2c
  work used the qualified Rocks path, preserving the engine order in phase 4.
  Do not expose SQL rows on commit-time certification alone.
- 2c passed on Rocks: savepoint-aware staged effects now pass ten model cases,
  including 16,807 short histories, and three native two-shard histories.
  See the [staged session checkpoint](../testing/turso-sql/staged-sessions.md).
  Its bounded upper gate passed all 79 stages in 202.800 seconds. The cursor
  follow-up now passes thirteen model cases and all twenty native KV histories,
  including active-reader lease maintenance and maximum-key scan requests.
  That follow-up passed all 79 upper stages in 210.467 seconds. The
  [queued command checkpoint](../testing/turso-sql/queued-sessions.md) now passes
  twenty shared-session model cases and three new native cases. Its bounded
  gate passed all 79 stages in 202.980 seconds. The
  [saved-abort cleanup checkpoint](../testing/turso-sql/unprepared-cleanup.md)
  now qualifies lost participant leases, pending pin release, delayed execution,
  coordinator restart and lost registration replies. Its final bounded gate
  passed all 79 stages in 205.076 seconds. The
  [automatic cleanup checkpoint](../testing/turso-sql/cleanup-worker.md) now
  passes all 28 KV histories, 30 Rocks API integration cases, six optional
  Masstree regressions and the production executable audit. Its bounded gate
  passed all 79 stages in 207.817 seconds. SQL transaction-state mapping follows.
- 2d in progress: the [first frontend checkpoint](../testing/turso-sql/transaction-state.md)
  adds SQLite transaction-state oracles and logical commit with retained readers.
  It covers writer visibility, explicit COMMIT with open readers, lazy pre-read
  savepoints and readers closing during pending commit. The
  [cleanup and schema follow-up](../testing/turso-sql/state-cleanup.md) preserves
  readers on failed or abandoned writes and defers savepoint materialization
  through schema preparation. The [reprepare follow-up](../testing/turso-sql/reprepare.md)
  keeps an older statement within its sibling's active snapshot. The
  [cleanup error follow-up](../testing/turso-sql/cleanup-errors.md) preserves both
  the operation error and a failed cleanup. The
  [native ownership checkpoint](../testing/turso-sql/owned-read-view.md) adds
  bounded Rocks snapshot exports independent of transaction/worker lifetimes.
  It passed 32 storage tests, four adapter histories, 28 KV histories, 30 Rocks
  API cases and all 79 upper stages in 206.895 seconds. The
  [read-lease contract](../testing/turso-sql/read-lease.md) passed all 88 upper
  stages in 221.594 seconds, including 196 protocol scenarios and 61 proof
  obligations. The [shard read-handle integration](../testing/turso-sql/read-view-rpc.md)
  passed four native cases, 28 KV histories, 30 Rocks API cases, six optional
  Masstree regressions and all 88 upper stages in 225.449 seconds, including
  199 protocol scenarios. The [client ownership checkpoint](../testing/turso-sql/read-client.md)
  passed 36 KV histories, 30 Rocks API cases, six optional Masstree regressions
  and all 89 upper stages in 222.163 seconds. It includes eight new durable
  two-shard histories and a known-commit/read-failure case.
  [Staged/queued retention](../testing/turso-sql/staged-retention.md) passed 28
  model cases, 12 relevant durable two-shard histories, three shared Rocks/KV
  cases and all 89 upper stages in 213.217 seconds.
  [Private write admission](../testing/turso-sql/staged-admission.md) preserves
  concurrent disjoint staged writers through flush, while OCC still rejects
  point and range conflicts. All 46 KV histories, three shared Rocks/KV cases
  and 89 upper stages passed. The successor checkpoint below adds later write upgrades.
  Distributed retained-view completion, transaction
  modes, cursor invalidation and full outcome mapping remain open.
  [Sequential SQLite comparisons](../testing/turso-sql/sql-differential.md) now
  cover statement conflict policies, deferred foreign keys, trigger rollback,
  AUTOINCREMENT and atomic record-limit rejection on native Mako. The
  [schema rollback checkpoint](../testing/turso-sql/schema-rollback.md) now
  invalidates persistent cursors after DDL rollback, preserves local sort
  results, and retains read cursors through row-only rollback.
  [Unfinished-writer rollback](../testing/turso-sql/writer-rollback.md) now
  preserves buffered RETURNING rows, aborts suspended writes and discards
  obsolete statement marks. [Interrupt histories](../testing/turso-sql/interrupt.md)
  now distinguish read and write cancellation, preserve cleanup failures and
  retain pending commit outcomes.
  [Successor writers](../testing/turso-sql/successor-writers.md) now preserve SQL
  cursors across completed transactions and later writes, reject stale views,
  and keep new outcome identities. Strong transaction modes follow.

#### Completed-reader write upgrades

[Physical publication accounting](../testing/turso-sql/publication-count.md)
counts each newly published row version. [Completed-export facts](../testing/turso-sql/successor-facts.md)
bind the confirmed source outcome to its own publication count and check every
original owner. The verified relation rejects foreign publications and overflow;
lost authority fails the export.

[Successor writers](../testing/turso-sql/successor-writers.md) now capture and
admit a new transaction through shared KV, then validate the old exports again
before returning it. SQL replaces its source only after admission and savepoint
setup succeed. The new transaction owns allocations and uncertain outcomes.
Old bounded KV continuations cannot move into it, while SQL cursor positions
continue according to the pinned SQLite lifecycle histories.

Focused model and durable two-owner histories cover commit, abort, no-op writes,
foreign changes, capture/admission races, pending writers, unknown outcomes,
owner loss and repeated successors. Existing concurrent writers remain enabled.
The SQL cases also cover savepoint rebinding, sorted results, schema rollback
and resolution without replay. Explicit reservation modes are covered below.

#### Reserved transaction modes

The [bounded reservation contract](../testing/turso-sql/writer-reservation-contract.md)
now passes 12 decision/registry tests, 15 proof obligations and seven semantic
negative controls. The full upper gate passes 101 stages. It specifies shared
and reserved claims, prefix overlap, exact origins, frozen prepare/uncertainty,
partial acquisition and recovery.

[Durable claim metadata](../testing/turso-sql/writer-journal.md) now persists one
claim with prepared redo. Old record and checkpoint encodings remain readable;
older readers reject the new tags. Bounded format tests, Rocks checkpoint/reopen
histories, MemoryLog/LocalLog/Raft contracts and the existing native SQL/KV gates
pass.

[Native participant ownership](../testing/turso-sql/native-writer-claims.md)
now binds claims to every captured owner, renews them with participant progress,
freezes before prepare, restores before admission and releases after confirmed
physical completion. Native contention and capacity preserve the original
reader; uncertain cleanup keeps the original identity. The final runtime run
passes 66 tests and the upper gate passes 102 stages. Existing Rocks, KV, SQL,
CLI and recovery regressions pass. Public KV modes and SQL syntax remain pending.

[Late admission replies](../testing/turso-sql/writer-admission-time.md) now have
an elapsed-time check. A history that expires both original participants and
admits a competing writer rejects the delayed old response. All 67 native
tests and the complete upper gate pass for that correction.

[Scoped public KV admission](../testing/turso-sql/kv-scopes.md) now checks immutable
table/prefix ownership before private overlay access and native I/O. Direct SQL
reads capture their view before data access; direct mutations acquire claims,
including absent deletes. Staging preserves typed refusals and Reserved ownership
through savepoint rollback. Mode-aware successors acquire their final mode before
exposure. Legacy whole-table SQL sessions take overlapping claims. Ordinary
writers retain concurrent OCC behavior.

The [bounded promotion contract](../testing/turso-sql/writer-promotion-contract.md)
now supports provisional strengthening, exact-token confirmation and reversal
that restores Shared ownership. Each new promotion replaces the claim serial;
old confirmation or reversal tokens cannot affect a later attempt. Provisional
claims cannot prepare or be restored as final durable ownership. Eight registry
histories, exhaustive decision checks, three semantic negative controls and the
complete 106-stage upper gate pass.

The [native and public KV binding](../testing/turso-sql/native-promotion.md) now
promotes the original captured participants, reverts partial acquisition before
returning typed refusal, and confirms every owner before exposing Reserved.
Participants retain replacement IDs before replies, and unknown promotion or
cleanup keeps the original attempt's resolution identity. Private writes and
savepoints survive refusal; savepoint undo retains a successful reservation.
Pending promotion cannot mutate or lock. The delayed final-confirmation history
also enforces the existing lease budget. All 80 native runtime/claim tests,
24 recovery tests and the complete upper gate pass. The full KV, Rocks, SQL,
SQLite differential and CLI regressions pass as recorded in that checkpoint.

The [SQL IMMEDIATE binding](../testing/turso-sql/immediate.md) now carries explicit
reservation intent through Turso and scopes all adapter transactions to their
catalog namespace. A fresh failed BEGIN cleans up its candidate; refusal over
an existing reader keeps the old view and distinguishes BUSY from BUSY_SNAPSHOT.
Ordinary writers retain concurrent OCC behavior. The callback is synchronous,
matching the current KV client, so a suspended BEGIN cannot strand an accepted
promotion.

The native lifecycle histories match the pinned SQLite 3.50.4 oracle. BEGIN
IMMEDIATE over an unfinished autocommit INSERT RETURNING preserves its writer.
Nested BEGIN acquires ownership before reporting the nesting error, and
contention takes precedence over that error. The same prepared fresh BEGIN can
retry after BUSY without reset. Further cases cover savepoint undo, zero-row
writes, retained-source successors, namespace isolation, dropped connections
and uncertain completion. The checkpoint also fixes the numeric extended
BUSY_SNAPSHOT code to 517.

Reservations now use the original transaction, participant lease, captured owners
and authority epoch. Prepare retains the final mode durably; a known terminal
releases it only after required physical acknowledgements. Unknown completion
keeps it fenced for exact-ID resolution. Lease expiry, restart, migration and
leader changes must not admit a conflicting writer while an older prepared
transaction can still publish.

The [WAL-compatible logical policy](../testing/turso-sql/wal-policy.md) now
reports `wal` and implements EXCLUSIVE using the same scoped writer reservation
as IMMEDIATE. Journal queries and idempotent requests preserve transaction state.
Native pager controls that do not configure Mako now fail explicitly. Mako owns
durability; the SQL policy introduces no SQLite WAL or page storage.

The [reader-exclusion contract](../testing/turso-sql/reader-exclusion-contract.md)
adds bounded scoped readers and Pending/Granted gates. Existing readers finish
while pending exclusion blocks new ones; exact completed-source capabilities
support retained readers. Recovery restores exclusion before reopening admission
and waits for older reader holders to drain. The
[native scoped-reader binding](../testing/turso-sql/scoped-readers.md) now owns
those claims through participant capture, exported views and in-flight users.
Public SQL KV capture sends the fixed scope to every original owner. Native
access checks enforce it. Lost replies and unknown cleanup keep the original
transaction identity, and borrowed exports hold recovery closed until they finish.
The [durable exclusion binding](../testing/turso-sql/durable-exclusion.md) now
persists granted exclusion with Reserved ownership and redo. Recovery restores
both before admission opens, and only confirmed physical completion releases
them. Format, native, recovery, public KV, Rocks, SQL, CLI and upper qualification
pass. The [production request binding](../testing/turso-sql/exclusion-requests.md)
now implements all-owner requests and exact completed-source transfer. Full
qualification passes 111 native, 24 recovery, 69 public KV, 32 Rocks and 49 SQL
histories, six SQLite differential cases and the CLI suites. Its upper gate passes
114 stages in 241.496 seconds, with 271 protocol, 59 workspace and 30 sharding
tests. All 5373 frozen source inputs still match.
The [logical pre-commit callback](../testing/turso-sql/precommit.md) now preserves
explicit transactions and savepoints on BUSY, rolls back automatic writes after
the busy handler declines, and resumes pending commit I/O without readmission.
All 54 model tests, 1870 core tests and 23360 SQL corpus cases pass, along with
native SQL, differential, linked KV and CLI qualification. The
[persisted rollback policy](../testing/turso-sql/rollback-policy.md) now binds this
callback and EXCLUSIVE to native reader exclusion. Its 12 focused native
histories, pinned SQLite oracle and CLI creation/reopen history pass. Full
qualification passes 22 storage tests, 61 native SQL histories, six SQLite
differential cases, 69 linked KV histories and the CLI suites. All 5386 frozen
inputs match; unchanged runtime and upper-gate inputs retain their prior results.

Mainline `2991e626d82d9723db8754462be891f95d588bc7` is merged after that
checkpoint. The SQL workspace now also selects its patched RocksDB 0.25.0
wrapper. Locked Linux dependency metadata confirms the local wrapper and the
unchanged registry `librocksdb-sys` 0.19.0+11.8.1. All 17 byte-store tests pass,
including repeated invalid column-family listings. The metadata and test logs
are `logs/sql-rocks-listing-merge-metadata-02.{json,log}` and
`logs/sql-rocks-listing-merge-store-01.log` under `/var/tmp/mako-turso-sql-build`.

Rollback policy can now be selected when a database is created. The pinned SQLite probe distinguishes
a fresh failed EXCLUSIVE, an established reader that keeps Pending after BUSY,
and an existing writer that does not strengthen its reader lock. Explicit COMMIT
BUSY retains the writer, while autocommit RETURNING completion BUSY rolls back
the statement and permits a caller-driven restart. The frontend now supplies
those commit-admission lifetimes. The adapter persists the database's policy and
binds native exclusion to SQL write state. Existing readers
that retain Pending across read-only completion need to keep their candidate
until the last reader closes. Mode changes also need distributed connection
ownership because SQLite can refuse leaving WAL while idle WAL peers remain
open. [Connection-local rollback variants](../testing/turso-sql/rollback-variants.md)
now support PERSIST and TRUNCATE with SQLite's modified-transaction behavior.
Full qualification passes 23 storage tests, 66 SQL histories, six SQLite
comparisons, 69 linked KV histories and the CLI suites. All 5394 frozen inputs
match. The subsequent [MEMORY checkpoint](../testing/turso-sql/memory-policy.md)
adds the connection-local MEMORY setting with the same rollback/exclusion rules.
Both engines pass 68 SQL histories, six SQLite comparisons and CLI qualification.
The [connection membership checkpoint](../testing/turso-sql/connection-leases.md)
exports a finite, maintained lease from the original scoped transaction.
After known completion it retains no data snapshot, epoch pin, worker lane or
active log permit. The [connection-exclusion checkpoint](../testing/turso-sql/connection-exclusion.md)
binds original sources to durable prepare and recovery. The
[runtime transition checkpoint](../testing/turso-sql/journal-transitions.md)
then connects that ownership to Turso's journal callback and schema probes.
Both engines pass all 92 native SQL histories, six differential cases and the
CLI suites; the pinned oracle asserts 96 transition histories. Cached mode,
durable policy and WAL membership have separate lifetimes. The
[journal-options checkpoint](../testing/turso-sql/journal-options.md) adds OFF,
case-insensitive prefixes, empty strings and numeric requests. Both engines
pass 100 SQL histories, six differential cases and the CLI suites. Its SQLite
oracle asserts 215 histories. OFF retains Mako's durable transaction contract;
SQLite's undefined OFF rollback paths have separate Mako atomicity tests.
The same checkpoint fixes per-transaction thread creation in shared KV after
a long-lived SQL database exhausted Masstree thread registrations. Persistent
coordinator threads preserve per-attempt native cleanup and saved outcome
identity. Both engines pass 85 KV histories in each dependency graph, and all
65 Rocks API cases pass. Distributed frontend recovery and original-outcome
resolution are next.
See [SQLite transaction modes](https://www.sqlite.org/lang_transaction.html#deferred_immediate_and_exclusive_transactions).

### Phase 3 SQL catalog records and indexes

Implementation uses comparison-aware logical B-trees over transactional KV
objects. A node stores short inline ordering keys or references to long keys;
record values live separately. SQL comparison remains in Turso, so physical
byte-key order does not substitute for SQLite collations. Tree generations make
clear/drop publication atomic and permit bounded later reclamation. No SQLite
page format, VFS or Turso WAL participates in durable SQL storage.

The [first storage checkpoint](../testing/turso-sql/logical-trees.md) implements
the generic tree/catalog algorithms and failure rollback. All 16 storage tests,
strict Clippy and 89 upper stages passed. The native integration below connects
these algorithms to Mako sessions and Turso records.

The [first native SQL adapter](../testing/turso-sql/native-sql.md) now runs in the
separate `sql` workspace. Ten SQL histories plus the child entry point pass over
durable Rocks participants, including concurrent disjoint writers, retained
readers, lost replies and SQLite ordering comparisons. Native integration also
found and fixed explicit read-only rollback releasing a surviving cursor.
The [ownership and restart checkpoint](../testing/turso-sql/sql-ownership.md)
adds explicit SQL table admission, raw API isolation, distinct logical namespaces
and native engine reopen. The [schema/index histories](../testing/turso-sql/schema-races.md)
cover competing unique inserts and catalog creation, schema reprepare, active
readers across drop/recreate and failed unique-index creation. Full lifecycle
mapping, broader SQL coverage, crash recovery and failover remain open before
these phases can close.

- Implement logical databases/trees, record storage, catalog metadata, schema
  versions, rowid allocation, and index cursor semantics.
- Select the comparison strategy with differential tests against SQLite and
  Turso. Test custom collations or retain an explicit failing compatibility case
  until their comparison-aware path is implemented.
- Make index creation, updates, uniqueness checks, and catalog publication
  atomic. Test unique-key races and concurrent schema changes.
- Specify safe reclamation after drop, large record handling, key limits, and
  scan paging. Keep SQL-owned namespaces inaccessible to ordinary raw writes.

Exit: model-backed SQL tests cover schema rollback, secondary indexes,
read-your-writes, forward/reverse seeks, cursor restoration, ordering, and
budget failures with no partially published rows or catalog.

### Phase 4 Single shard end-to-end integration

- Connect the Turso backend to a real Mako runtime with synchronous LocalLog
  and direct RocksDB storage first. Add optional Masstree through the same API.
- Provide a minimal Rust SQL connection API and `mako_sql` shell as a leaf
  consumer. Support prepared statements, bindings, rows, explicit transactions,
  and clear error/outcome reporting.
- Test close/reopen, statement reset/drop, savepoints, constraints, triggers,
  schema changes, and multiple connections against the SQLite oracle.
- Run simultaneous independent writers and verify there is no implicit
  database-wide writer lock in normal transaction mode.

The [embedded SQL command](../testing/turso-sql/sql-cli.md) now accepts batches
or streamed input and resolves saved outcomes through the same runtime. Its
process histories cover forced exit before/after commit, explicit rollback on
EOF, lost replies and catalog recovery. The later
[SQL replica checkpoint](../testing/turso-sql/replication.md) adds leader loss,
lost commit replies and an isolated frontend using three replica processes.
Multi-owner crash and migration qualification remain open.

Exit: durable SQL data and schema recover entirely from Mako; no Turso user
database or WAL file is authoritative. Real-backend SQL tests pass in both
storage configurations, and existing Rocks callers retain their behavior.

The combined WITHOUT ROWID qualification covers secondary-index, UPSERT,
REPLACE and foreign-key patches after the UPDATE checkpoint. Each patch keeps its isolated
frontend source identity and regression evidence. One final combined source
must pass both Mako engines' complete adapter and recovery suites, the expanded
SQL selection, runner checks and dependency checks. Report these as combined
backend results; do not attribute them to an earlier standalone source tree.
This avoids repeating the same long backend baseline after every frontend patch.

### Phase 5 Distributed SQL and recovery

The [SQL replica checkpoint](../testing/turso-sql/replication.md) passes on both
engines. Acknowledged rows/indexes/catalog survive leader loss; private joined
header/data/schema effects disappear. Lost replies resolve the original ID
after failover without replay. An isolated idle WAL connection returns no rows
and retains its original fence after observing the new term. This covers three
replicas of one logical owner. The
[multi-owner checkpoint](../testing/turso-sql/distributed.md) then qualifies
row/index/catalog transactions, complete scans through split index nodes,
retained cursors and admitted writers during range freeze, and original lost
commit resolution on both engines. It uses two data owners and two SQL
processors. The [constraint-code fix](../testing/turso-sql/constraint-codes.md)
now preserves typed SQLite errors at the Rust/CLI boundary. The
[prepared recovery checkpoint](../testing/turso-sql/prepared-recovery.md)
qualifies a coordinator crash after durable Commit with one participant
installed and another prepared. It also fixes stale transaction routing on
cold restart after a completed move. The remote index participant can also
recover from a crash after the coordinator saves Commit and applies local
changes. Losing the index owner after durable registration and before
the first prepare recovers Abort. Transport loss before SQL COMMIT now
triggers rollback and preserves the original identity for recovery if
cleanup fails. A migration destination can restart with a prepared index
row and finish the original move. Losing the remote index owner during
a scan fails before end of data. Reader and writer interruption across
owners preserve SQLite transaction semantics in the tested cases.
Both engines recover transactions spanning main and attached catalogs on
separate owners. Removing a Raft follower during an indexed scan now
passes for commit and rollback, including restart of both remaining
voters. [Learner promotion](../testing/turso-sql/replication.md#learner-promotion-during-an-index-scan)
also passes on both engines during the same scan. Recovery requires the
new voter for quorum while the original leader stays offline.
[Leader loss during an uncommitted promotion](../testing/turso-sql/replication.md#leader-loss-during-an-uncommitted-promotion)
also passes on both engines. The replacement rejects the old term,
recovers the SQL outcome and promotes the learner under a fresh term.
Both private writes and a lost commit reply are covered through restart.

[Changing the index owner's quorum](../testing/turso-sql/distributed.md#promoting-a-replica-of-the-index-owner)
now passes during a transaction spanning two replicated owners. Both
processors agree after commit and rollback. The new voter applies a
later distributed write. [Losing the index leader](../testing/turso-sql/distributed.md#index-leader-loss-with-a-pending-promotion)
while a manager promotion is pending also passes on both engines.
The original coordinator resolves the lost commit, the replacement
confirms the participant decision and the original promotion completes.
Full release qualification remains open.

- Run SQL transactions across shards and SQL processors across processes.
  Verify indexed scans cross range boundaries in both directions.
- Exercise Raft replication, leader changes, coordinator/participant crashes,
  migration, and shard/replica administration during transactions and scans.
- Inject failures before prepare, after durable decision, during participant
  application, and after commit but before the SQL response. Reconnect and
  resolve the original identity.
- Cover transactions spanning SQL tables, indexes, schema changes, and attached
  logical databases. Reject unsupported external attachments before effects.

Exit: transaction histories and logical invariant checks show no partial row,
index, or catalog commits; no duplicate execution after lost replies; and no
stale or incomplete results silently accepted during migration. Restart and
failover retain acknowledged commits under the configured durability contract.

### Phase 6 SQLite compatibility closure

The combined [TEMP and stored-schema checkpoint](../testing/turso-sql/temp-and-schema-text.md)
now includes frontend patches 35 through 46, Mako format-3 page-size metadata,
and SQLite-compatible ALTER text. The applied frontend passes 168 logical
models, 1,874 core tests, 24,150 native SQL cases and 644 PostgreSQL cases.
The native SQL run retains 873 declared skips. These frontend results do not
qualify Mako storage.

Both engines passed the complete root41 adapter gate. The first combined run
after page-size integration exposed an existing connection-opening regression.
Its unchanged assertion now passes with a shared-KV certified metadata read.
That read completes ordinary OCC/2PC before publishing the opening header,
without acquiring SQL reader admission. The replacement root43 gate passed
177 native and eight replication histories on RocksDB, then exposed a test
helper that unwrapped an uncertain connection-open result. The helper now
reports that result and resolves its original metadata transaction before
opening a fresh connection. Both recovery histories pass on both engines.

Frontend44 fixes cached page-size preparation and reprepare during reader
exclusion. It is qualified in an isolated checkout with 165 logical models,
1,874 core tests, 24,110 native SQL cases and 644 PostgreSQL cases.
Frontend45 is qualified at `ecdd1c770` and preserves declared
catalog-object spelling in schema rows and metadata pragmas. It passes 166
logical models, 1,874 core tests, 24,142 native SQL cases with 873 skips, 644
PostgreSQL cases and four index mutation instruction comparisons. Its 32 new
SQLite controls cover stored names, metadata and rename undo. Frontend46 uses
the last requested page size when creating TEMP, with 4096 as the absent or
invalid-hint default. Its eight SQL controls and two logical models pass after
observed failures. All three patches are now applied to Mako.

The completed candidate has 273 frozen inputs and passes 179 native, eight
replication, eight distributed, 36 differential, 89 KV and 2,771 selected SQL
passes per engine, plus strict Clippy. The 12 affected native histories, two
opening-recovery histories and 40 new SQL controls pass on both engines.
Focused corpus verification found
one outdated TEMP page-size expectation in the fixture importer; pinned SQLite
confirms the correction. The combined gate passed 179 native, eight replication,
eight distributed and 36 differential histories on RocksDB, then found a queued
KV test that unwrapped a documented transient Busy during original-ID resolution.
The test now retries only Busy within a fixed deadline and keeps its later-write
assertions. All 89 RocksDB KV histories pass on inputs09. Strict Clippy then
identified three needless test borrows. Inputs10 remove those borrows without
changing SQL or assertions; all three affected histories and strict Clippy pass
on both engines. `sql-catalog-page-rocksdb-adapter-qualified-01.json` records the
RocksDB adapter result and its test-only validation inheritance. The selected
RocksDB corpus passes all 2,771 cases, with one existing custom-types extension
skip. `sql-catalog-page-rocksdb-qualified-01.json` binds those results. The full
Masstree adapter passed 179 native, eight replication and eight distributed
histories, then a 728-statement trigger-policy differential matrix hit the
runner's 180-second limit after 637 comparisons. The identical binary passed
all statements in 78.5 seconds on rerun. Inputs11 adds the CI and runner files
to the 271 earlier frozen inputs and sets the differential deadline to the
native suite's 600 seconds. Every production file and assertion is unchanged.
All 36 Masstree differential cases, 89 KV histories and strict Clippy now pass.
`sql-catalog-page-masstree-adapter-qualified-01.json` binds the completed adapter
gate. Its 2,771 selected SQL cases also pass, with the same existing custom-types
extension skip. `sql-temp-schema-qualified-01.json` binds the completed
two-engine TEMP/schema/page-size checkpoint. This selected gate does not
complete full SQLite compatibility.
Mainline `8fbd65013` remains included; fetch and no-op merge16 verified all
273 frozen root inputs at the alias-view checkpoint.

Persistent ATTACH requires multiple exact catalog scopes under one transaction.
An isolated shared-KV contract draft passes 139 protocol, six KV unit and 47
staged-session tests plus strict Clippy. It covers independent prefix bounds,
shared savepoint undo, uncertain completion identity and immutable scope capture.
The isolated journal extension passes 193 protocol checks and strict Clippy.
It saves each catalog's writer mode and exclusion flags with one immutable
prepare. Runtime recovery now owns the complete claim collection through physical
completion. All 137 runtime library tests pass on RocksDB. The four new restart
histories pass on both engines, with strict Clippy. Isolated commit `90f3fddd3`
records the scope, journal and recovery work. These changes are not yet integrated
into the feature worktree. The next isolated reader draft passes 188 protocol
checks and seven native histories on each engine, with strict Clippy. It captures
one certified view for a bounded catalog set, preserves exact authorization in
retained readers and connection memberships, and cleans partial capture under
the original transaction ID. All 144 RocksDB runtime regressions pass. Isolated
commit `93ff7924c` records the reader changes, with qualification bound to 38
inputs in `sql-catalog-readers-qualified-01.json`.
The next isolated writer draft adds canonical catalog modes and one acquisition
and promotion operation across all original owners. It defers confirmation until
every catalog grants admission, and preserves prior modes on refusal. Its 209
protocol checks and strict Clippy pass. Twelve native histories pass on each
engine, along with all 156 RocksDB runtime regressions. Isolated commit
`6731b2a00` records the writer checkpoint, qualified in
`sql-catalog-writers-qualified-01.json`. The shared-KV bridge now passes six
unit and 52 staged-model cases plus strict Clippy. Six new native histories
pass on each engine, and all 92 isolated RocksDB KV histories pass. Isolated commit
`9b5efafa9` records the bridge. Qualification is bound to 53 inputs in
`sql-catalog-kv-qualified-01.json`. The isolated base
has 86 previous histories and six new ones; root's three metadata histories
remain separate until integration.
The isolated live-authorization extension now passes 181 protocol checks and
strict Clippy. It prepares additions on every owner before confirming them,
retains old exported scope generations, and cancels only additions on refusal.
Eleven native histories now pass on each engine, and all 167 RocksDB runtime
regressions pass. A Masstree fixture initially used two native workers on one
thread; inputs02 moves publication to another thread and uses native actors for
held foreign gates. All 92 KV regressions pass against those frozen
inputs. Commit `07d0c7ada` records this native checkpoint, with 58 inputs bound
in `sql-catalog-extension-qualified-01.json`. The shared-KV extension candidate in a separate checkout passes six unit
and 57 staged-model cases, strict engine-free Clippy, and compilation with both
engine configurations. It preserves private rows, savepoints and cursor identity,
checks exact provider ownership after admission or refusal, and invalidates every
old/new export after uncertain completion. All five new native histories pass on both engines, with strict Clippy;
all 97 KV regressions pass with separate binaries and ports 21000..22000.
Commit `389206d88` records this bridge, qualified on 60 inputs in
`sql-catalog-extension-kv-qualified-01.json`. Its first native Clippy pass required
`inspect_err` for an error-side effect; the preserved correction changes no
behavior. SQL catalog routing and per-alias views still need implementation.
Commit `adefd0bf7` adds independent physical view capture without opening another
transaction or replacing an active participant. Seven RocksDB view cases, four
Masstree view cases, five RocksDB adapter cases and three Masstree adapter cases
pass, with strict Clippy for all five involved packages. The composed storage,
runtime and KV candidate also compiles with both engine configurations.
`sql-independent-views-qualified-01.json` binds this component checkpoint.
Commit `68a7dfbbf` records distributed alias views in the isolated chain, now
also retained by `feature/turso-catalog-contracts`. Qualification is bound to 75
inputs in `sql-catalog-views-qualified-01.json`: 183 protocol checks, 15 native
histories on each engine, 181 runtime regressions plus the added interleaving
control, 97 KV histories and strict runtime/KV Clippy. Captures retain distinct
bases under one original transaction ID and validate every owner before
exposure. Healthy refusal preserves older views; lost replies require cleanup
under the original ID. The extra control publishes across both owners between
their captures and requires rejection of the mixed cut. It passes on both
engines. Component accounting is 172,698 Source and 359,815 Total LOC.
Alias writes remain refused until catalog-local writer adoption and phantom
checks exist. Shared-KV alias visibility and SQL ATTACH routing remain pending.
The TEMP/schema checkpoint is committed at `8136a67d9`. Merge `224e2e862` brings
the catalog chain through `17a855119` into the root worktree; its full adapter gates pass
on both engines and 350 frozen inputs. The merge preserves certified metadata reads and
multi-catalog begin. Compilation caught one remaining scalar scope in metadata
bootstrap; it now converts to an exact singleton. Inputs02 records that fix and
the failed inputs01 build. `sql-catalog-composition-qualified-01.json` records
179 native, eight replication, eight distributed, 36 differential and 100 KV
cases per engine, plus strict Clippy.
Mainline fetch and no-op merge17 still include `8fbd65013`.

Three further storage contracts now have component evidence. Commit `17a855119`
adds bounded catalog publication facts, including writers that predate capture.
Its 162 protocol-enabled core cases, 133 default cases and 114 local-only cases
pass, with strict Clippy and 216,216 modeled interleavings. Commit `49c608181`
adds allocation-free publication from an existing atomic batch plan and explicit
ownership through native lock cleanup. Its 171 protocol-enabled and 142 default
cases pass, including the 100,000-row batch limit, with strict Clippy.
Commit `7b5823dcf` connects the counters to Masstree row guards and protocol
tickets. All 63 component and 31 wrapper cases pass, including nine new catalog
controls, with strict Clippy. Native installation errors and poisoned directory
insertion fence old markers even if later unlocking succeeds. These last two
commits remain separate from the running root composition gate.
Commit `191825790` adds RocksDB catalog tracking to both native application paths.
It borrows the existing publication plan, retains exact row-writer ownership
through lock release, and invalidates old markers after checkpoint replacement.
All 55 RocksDB component cases pass, including nine new catalog controls.
The 15 distributed alias-view histories pass on each engine with both native
publication implementations, with strict runtime Clippy. Default and test-hook
RocksDB Clippy also pass after gating a test-only import. The import-only change
is recorded explicitly in inputs02; it changes no executable code or assertion.
`sql-rocks-catalog-qualified-01.json` and
`sql-catalog-publication-runtime-qualified-01.json` bind those results to 30 and
130 inputs respectively. This commit remains separate from the root composition.
Commit `d03b9eb11` binds catalog markers to bounded physical views on both engines.
The marker precedes physical capture; reads retain immutable data after later
publication, enforce table/prefix bounds, and reject lost lifetime or epoch.
`sql-bounded-catalog-qualified-01.json` binds 194 inputs and native archives to
144 default and 173 protocol core tests, 60 RocksDB, 63 Masstree and 37 wrapper
cases, with strict Clippy. Thirteen new cases cover range authority, retained
bases, private writes, capacity cleanup, pending installation and replacement.
Commit `63dda4459` routes runtime aliases through the bounded storage interface.
Both engine profiles pass all 183 runtime regressions, including 16 alias-view
histories. The seven RocksDB and five Masstree adapter cases, storage model and
strict Clippy also pass. `sql-bounded-catalog-runtime-qualified-01.json` binds
344 inputs and test binaries. Shared-KV visibility, exports and SQL routing
remain required.
Mainline fetch18 and an isolated no-op merge still find `8fbd65013` included in
both checkouts. All 350 root and 130 isolated frozen input hashes match.
Fetch19 and another isolated no-op merge still find that mainline included;
all 350 root and 194 bounded-native-view hashes match. The root RocksDB merge
gate passes 179 native, eight replication, eight distributed, 36 differential
and 100 KV cases plus strict Clippy. The Masstree gate now passes the same suites.
Fetch20 and another isolated no-op merge still include `8fbd65013`; all 350 root
and 196 current native input hashes match.
Eight more pinned SQLite writer-adoption histories bring the reference set to
24. They require one writer alias per physical catalog, preserve an old WAL
alias while a fresh alias commits, preserve the transaction after stale-alias
write refusal, and retain alias snapshots across ROLLBACK TO. These are reference
observations, not Mako compatibility results.
SQLite's late auxiliary-database reads also require a separate snapshot decision:
extending authorization on an older global view does not match the pinned
reference histories. Those cases remain required.
Commit `50373f424` adds native RocksDB alias observations and local writer
adoption in the original STO frame. Its 81 component tests include 21 new
histories, with strict Clippy under both feature profiles. Scoped predicates
share the original physical scanner lock, and ordinary KV dependencies remain
required. The [alias checkpoint](../testing/turso-sql/catalog-aliases.md) records
the contracts and limits. Distributed writer adoption, shared-KV visibility
and SQL ATTACH routing remain required.
Commit `789d63674` records native writer ownership in catalog publication facts.
Its gate passes 148 default and 177 protocol core tests, 81 RocksDB, 66 Masstree
and 37 wrapper cases, with strict Clippy. Four core and three native cases are
new. `sql-catalog-owner-qualified-01.json` binds 196 inputs and native artifacts.
This supplies the native owner facts used by Masstree alias scan validation.
The distributed writer certificate still needs implementation.
The root now includes the remaining catalog chain through `789d63674`. Only
generated accounting files conflicted; those were regenerated. All 196 native
input hashes match the qualified source. The 326 runtime build inputs match the
isolated checkout. The merge gate freezes 612 inputs and checks the 16 runtime
alias histories plus eight SQL snapshot, concurrency, rollback and restart
histories on each engine, with strict SQL Clippy. All pass, as recorded in
`sql-catalog-native-merge-qualified-01.json`. The prior full SQL gate remains
bound to `224e2e862`; it is not claimed as a rerun of the newer composition.
Masstree alias operations now pass 69 native and 61 wrapper tests, strict
Clippy and four ownership doctests. The 27 new histories preserve canonical
native Row intents and locks, old/fresh alias independence, scoped scan
predicates, private values, original dependencies and redo/recovery. The
capacity case found and now checks immediate pin release on completion.
`sql-catalog-transactions-masstree-qualified-01.json` binds 200 source inputs
and native artifacts. Local writer admission remains distinct from distributed
certification. Existing callers pass ten storage cases and 16 runtime alias
histories, with strict storage Clippy, on the 330 inputs recorded by
`sql-catalog-masstree-runtime-qualified-01.json`.
The next checkpoint adds typed alias writer operations to the
storage contract and both native adapters, then routes distributed adoption
through the existing retained participant. Keep original routing claims and
observations until all owners certify. Both native engines now stage tentative
admission, confirm exact attempts and cancel without discarding observations.
Pending aliases permit immutable reads but cannot write or complete. RocksDB
defers scanner reservations until confirmation, and Masstree preflights malformed
attempts before entering the retained frame. The gate passes 152 default/181
protocol core tests, 88 RocksDB, 70 Masstree and 68 wrapper cases, strict Clippy
and four doctests. `sql-catalog-adoption-qualified-01.json` binds 201 inputs and
native artifacts, with 19 new tests. This closes local cancellation; the shared
storage adapter contract is now implemented. Shared conformance histories
exercise bound aliases through both native adapters. RocksDB sends operations
on the participant's existing owner lane, preserves physical/logical table-ID
bindings and folds original point/range timestamps into the commit dependency.
Pending admission cannot seal a read-only participant or accept ordinary
mutations in its reserved catalog, including otherwise ineffective inserts and
removes. The shared gate passes 17 RocksDB and 19 Masstree storage cases,
including 19 new histories, plus 88 native RocksDB cases, the model contract,
strict Clippy and the storage ownership doctest. Both engines also pass all
183 runtime regression cases, including the existing 16 catalog-view histories.
`sql-catalog-storage-qualified-01.json` binds 338 source inputs and their
native artifacts. Fetch23 still finds mainline `8fbd65013` already included.
Runtime alias reads now bind at successful capture confirmation and use the
original native participant for points and scan pages. Both engines pass all
18 alias histories with strict runtime Clippy; two new histories check bounded
capture cancellation, repeated confirmation and pin release. The 339-input
record is `sql-catalog-binding-qualified-01.json`. These reads retain native
observations for writer adoption.
The runtime now stages writer admission on every owner, checks catalog facts,
then confirms the pending owners. Typed refusal cancels every pending change
while preserving prior modes and private effects. Uncertain replies require
resolution of the original transaction. Alias mutations use its existing
native rows and canonical redo; late capture and scope extension retain its
original authority and earlier writes.
Shared-KV alias visibility, savepoints and retained exports, alias-aware reader
exclusion, and Turso ATTACH remain in progress. They must pass all 24 pinned
SQLite reference histories and the applicable failure controls before ATTACH
is qualified. The distributed writer checkpoint passes 183 protocol tests,
215 runtime histories and 100 shared-KV histories on each engine, plus strict
core, runtime and KV Clippy. Its 380-input record is
`sql-alias-writers-qualified-01.json`. The runtime suites include 30 new writer
histories and all 48 catalog-view histories per engine. Fetch24 still finds
mainline `8fbd65013` already included. The preceding full SQL composition gate
remains bound to `224e2e862`; this checkpoint does not rerun that gate.
The shared KV checkpoint now exposes alias capture, admission, point/page access
and immutable exports. Its staged map and global undo stack retain independent
alias targets through savepoints and completion. The full gate passes 184 protocol
tests, 57 staging models, 219 runtime and 120 KV histories per engine, and strict
core/runtime/KV Clippy. The 387-input record is `sql-alias-sessions-qualified-01.json`.
It includes 20 new KV alias histories and four immutable-export histories per
engine. Fetch25 finds mainline `8fbd65013` already included. Alias-aware exclusion,
joint retained successors and Turso ATTACH integration remain required.
Distinct alias readers and exact all-owner reader exclusion now pass the full
412-input gate. It covers 185 protocol tests, 31 reader-registry cases, 57 staging
models, 230 runtime histories and 126 KV histories per engine, plus strict
core/runtime/KV Clippy. Typed refusal preserves private effects and savepoints;
uncertainty retains the original resolution identity. The two new durable cases
retain per-catalog gates through lost prepare and commit replies.
The tracked upper audit maps all 60 moved call sites and checks 771 sites in
75 adapter files. All 118 stages pass in 211.673 seconds. Source-bound results
are `sql-alias-reader-integration-qualified-01.json` and
`sql-alias-upper-qualified-01.json`. Fetch26 finds mainline `8fbd65013` already
included. Implement joint retained alias successors and connection exclusion
before wiring ATTACH. These component results do not replace full SQL composition.
Eight more pinned SQLite histories now specify alias connection membership and
explicit BEGIN. An idle duplicate blocks WAL-to-DELETE, while explicit IMMEDIATE
and EXCLUSIVE BEGIN fail with SQLITE_BUSY and keep autocommit when the same
physical catalog appears twice. Detach releases that duplicate membership. These
cases supplement the earlier 24 and require per-alias connection ownership.
Alias connection membership now retains separate claims without snapshots or
epoch pins. Exact provider/scope/source binding precedes its writer admission;
stronger exclusion waits for granted data-reader gates on all owners first.
The full 417-input gate passes 186 protocol tests, 31 reader-registry cases,
57 staging models, 242 runtime histories and 131 KV histories per engine, plus
strict core/runtime/KV Clippy. The source audit retains all previous checks and
covers 838 sites in 78 files. All 118 upper stages pass in 211.227 seconds.
The records are `sql-alias-connections-integration-qualified-01.json` and
`sql-alias-connections-upper-qualified-01.json`. Joint retained successors and
SQL ATTACH remain required; these results do not replace full SQL composition.
Joint retained aliases now share one successor attempt. Read-only aliases retain
their old data and prior committed overlay; only the selected writer must still
match current publication facts. An inherited export becomes readable after its
new attempt acknowledges completion, while unknown completion fails only that
new handle. The full 420-input gate passes 186 protocol tests, 31 reader-registry
cases, 57 staging models, 242 runtime histories and 144 KV histories per engine,
plus strict core/runtime/KV Clippy. This includes 13 new successor histories per
engine. All 118 upper stages pass in 220.217 seconds, with 910 checks across 80
adapter files. The records are `sql-alias-successors-integration-qualified-01.json`
and `sql-alias-successors-upper-qualified-01.json`. SQL ATTACH routing and full
SQL composition remain required.
Main catalog SQL operations now use the shared alias contract for reads,
writes, retained successors, reader exclusion and connection membership.
Metadata initialization still uses one ordinary scoped transaction. The full
685-input gate passes 179 adapter, 8 replication, 8 distributed, 36 SQLite
comparisons and 144 KV histories per engine, with strict SQL Clippy. The record
is `sql-main-alias-qualified-04.json`. The immutable alias range cache retains
its original scope and OCC dependency; it passes all 92 RocksDB component tests.
Turso now exposes catalog operations separately from its connection-wide session.
Only the session owns reservations, savepoints and completion. Patch 0047 passes
168 logical models; the matching Mako catalog-state refactor passes strict SQL
Clippy and seven native successor/journal histories. The next implementation
binds configured attachment names to catalog handles and routes every persistent
database ID through the common owner. Schema preparation must keep attached
catalog data snapshots lazy and preserve the connection's symbols and dialect.
Full corpus, main checkpoint behavior and application API work remain required.

The core reader registry has a separate alias ownership checkpoint. Same-origin
sibling readers now block an alias writer's exclusion, while its own alias and
original capture authority remain exempt. Exact completed-source exemptions,
bounded admission and recovery retain their original identities. Its 31
reader-exclusion histories include eight new alias cases; 183 protocol library
tests, strict Clippy and all 92 protocol decision proofs pass. Both new semantic
rejection controls fail as intended. The record is
`sql-alias-readers-core-qualified-01.json`. The combined runtime and upper
results above supersede this core-only checkpoint. SQL integration remains
required for SQLite DELETE-mode behavior.

- Turn the compatibility inventory into executable cases with an owner layer
  and exact expected result. Run the applicable upstream Turso corpus and SQLite
  differential, SQL logic, and API tests against the Mako backend.
- Close upstream frontend gaps needed for the target version, including
  `WITHOUT ROWID`, generated columns, window behavior, collations, view triggers,
  and extension differences. Maintain or upstream fixes as appropriate.
- Qualify statement conflict behavior, deferred constraints, nested triggers,
  schema invalidation, multiple active statements, and user-defined functions.
- Implement and test the requested C API/bindings and storage-facing operations
  listed above. Separate SQL compatibility from physical file representation.

The phase closes when every in-scope inventory item passes. Keep the nine
unsupported functions in the symbol comparison and exclude them from the
implementation backlog. Disclose these exceptions in release documentation
and avoid claiming full SQLite C API compatibility.

### Phase 7 Performance packaging and maintenance

- Measure point operations, indexed lookups, range scans, joins, write contention,
  concurrent writers, and representative OLTP in matched local/distributed runs.
  Compare direct Mako KV, stock Turso, and stock SQLite where meaningful.
- Record SQL overhead, RPC counts, throughput, latency percentiles, abort rates,
  memory, and scaling. Optimize batching and prefetch only after correctness;
  never weaken read validation or durability to improve a benchmark.
- Package the pinned dependency and patch series, connection API, shell,
  examples, operational recovery instructions, and compatibility matrix.
- Define a repeatable Turso upgrade procedure: replay patches, rerun backend
  tests, compare compatibility, and run the Mako integration/failure gates.

Exit: reproducible artifacts, documented measurements and limitations, matching
source/evidence hashes, and a repeatable upstream update process. Performance
targets are set from controlled baselines, not invented before measurement.

## Pacing and checkpoint discipline

Use evidence-based milestones rather than calendar promises. Advance one
phase at a time. During execution, each work session should complete one
reviewable change and the checks that establish its behavior. Split phases 2,
3, 5, and 6 into smaller checkpoints as their inventories expose the work.

At each checkpoint:

1. State the behavior being added and the failing case or missing contract.
2. Make the smallest coherent implementation change, with its focused checks.
3. Run those checks in the build container against a fixed source revision.
4. Record changed paths, source identity, commands, outcomes, and known gaps.
5. Update this plan with the next concrete action before moving on.

At stable checkpoints, fetch `origin/mako-dev` and merge new mainline commits
into `feature/turso-sql`. Commit each qualified change before integration,
record the old and new mainline revisions, and rerun the checks affected by
the merge. Never update another worktree to perform this synchronization.
Check for mainline changes before starting a new phase and before delivery.

Do not move past failed exit checks to accumulate more features. For a repeated
failure, reduce it to a reproducer and revise the affected contract. A necessary
read-model or comparison redesign becomes a named subphase, not a hidden detour.
Resume from the recorded checkpoint without repeating qualified work unless
dependencies or source changes invalidate it. Routine implementation choices
do not need repeated approval; surface changes to the agreed compatibility or
architecture target rather than making them silently.

The combined WITHOUT ROWID checkpoint resolves the UNIQUE-index REINDEX panic
and qualifies foreign-key operations on both engines. Recursive triggers,
writable views, TEMP lifecycle and CREATE text now have qualified frontend
changes. Their combined Mako gate found a TEMP-trigger/RETURNING ordering bug.
Its frontend fix is qualified and the unchanged history now passes through
Mako on RocksDB. ADD/DROP COLUMN text preservation is independently qualified
with 156 logical models, 24,035 native SQL cases and four instruction comparisons.
Its Mako integration includes the explicit dialect delegate, and the unchanged
schema differential plus all 39 new SQL cases pass on RocksDB.
Both root41 adapter gates pass 165 native, six replication, seven distributed,
36 differential and 86 shared-KV histories per engine, plus strict Clippy.
Frontend42 and its Mako page-size provider are now integrated. Eight native
histories, first-write leader loss, the existing connection-fence history,
fixture import and 41 storage tests pass on the relevant focused paths. The
original 35-case TEMP file passes unchanged, including its page-size regression.

The semantic rename frontend is qualified and committed at `cbade4cff`.
It passes 163 logical models, 15 rewrite helpers, 45 parser tests, three formatter
tests, 1,874 core tests, 24,110 native SQL cases, 644 shared PostgreSQL cases and
four instruction comparisons. Its Mako integration explicitly delegates the
formatter. Two native histories, one leader-loss history, the original schema
differential and all 75 added SQL controls pass on Masstree.

The first combined candidate, inputs05, failed the original journal-transition
connection-opening test because its opening format read acquired SQL reader
admission. A new shared-KV metadata operation certifies one scoped point through
ordinary OCC/2PC before returning it, without retaining a SQL view or membership.
The original case and two new native histories pass, as do three KV ownership,
exclusion and uncertain-completion histories. The replacement full run uses the
265 inputs in `sql-temp-schema-inputs-06.json`: 177 native, eight replication,
seven distributed, 36 differential, 89 KV, strict Clippy and 2,731 selected SQL
cases per engine. It retains every prior 2,656-case input byte-for-byte. The latest
mainline fetch and no-op merge are recorded in `sql-temp-schema-mainline-07.json`.
Cached metadata preparation under exclusion and the isolated catalog-spelling
candidate still require frontend qualification.

After staged/queued retained completion passes, begin phase 3's catalog and
cursor implementation while the remaining phase 2d transaction-mode and error
histories stay open. This lets the first real SQL integration exercise the
qualified read contract before every compatibility item is finished. Unsupported
operations must still fail explicitly before effects. This ordering does not
close phase 2, lower the full compatibility target, or waive phase 4's two-engine
and phase 5's recovery exit checks.

| Phase | Status | Next evidence needed |
| --- | --- | --- |
| Planning | Complete | Plan reviewed against current source boundaries |
| 0 Baselines | Complete | [Baseline evidence](../testing/turso-sql/baseline.md), pinned source, storage and compatibility inventories |
| 1 Turso separation | Complete | [Dispatch evidence](../testing/turso-sql/logical-dispatch.md), mapped model SQL, explicit errors and native regressions |
| 2 Shared transaction contract | In progress | Remaining statement/cursor lifecycle, cancellation and application API mapping |
| 3 SQL storage | In progress | Logical trees, native SQL, ownership and initial schema/index races pass; broader SQL, large records and reclamation remain |
| 4 Single shard | In progress | Both engines pass SQL/KV/CLI histories; broader lifecycle, recovery and sanitizer coverage remain |
| 5 Distributed recovery | In progress | Broader failure combinations and release qualification |
| 6 Compatibility | In progress | Full Mako corpus, unsupported fixture forms and remaining SQL/application API gaps |
| 7 Delivery | Not started | Measurements, packaging, and upgrade rehearsal |

## Validation and evidence

Follow the [development guide](../developer/development.md). Builds, executable
tests, and proofs run inside the build container. Use this worktree's build
outputs, data directories, and owned processes. Keep source fixed while a
qualification run is executing and preserve failed logs.

Keep small shared-contract/protocol tests in the bounded upper gate. Turso's
full build, SQL differential corpus, native adapters, sanitizers, and cluster
failure campaigns belong in separate gates. Do not make the five-minute upper
gate compile Turso or physical engines.

Existing commands to select by changed behavior include:

```sh
./docker_build.sh ci upper
./docker_build.sh ci nativeRust
./docker_build.sh ci replication
```

Add focused SQL build/test commands as part of phases 1 and 4 and document
their actual names then. Use existing fresh-process runners where native state
can be poisoned. Run relevant Clippy, source/dependency audits, and sanitizers
for changed production boundaries. Broaden checks after meaningful integration
changes, not by repeatedly running unrelated suites.

Maintain implementation evidence under `docs/testing/turso-sql/` as it is
produced: source and dependency pins, test corpus identity, commands, raw logs,
reproducers, failure schedules, compatibility results, and benchmark settings.
Use history/invariant checks for concurrency. Sequential SQL-result agreement
alone does not establish transaction correctness.

Phase 2b now has explicit retained views over Rocks participants, with native
histories for controlled partial installation, authority loss and migration.
Staged effects, savepoints and bounded continuation now pass model and native
checks over that view. Queued commands now pass model and native checks as well.
Unprepared attempts whose participant leases were lost now save Abort and can
resolve after authority returns. One owned worker retries pending outcomes and
reclaims their slots and pins after confirmation. Phase 2c has passed on Rocks.
Phase 2d's first frontend change preserves writer completion timing and surviving
read cursors in the logical model, including I/O during commit and read-view
release. The native adapter now passes initial Rocks histories. Transaction modes, broader
schema refresh and remaining error-state histories still need qualification.
Connection/progress interrupts now pass focused model, native and SQLite checks;
distributed cancellation schedules remain part of the recovery gate.
Masstree capture, sealing and exported snapshots now pass 73 native component
and adapter cases, 66 SQL histories and six SQLite differential cases. This
[checkpoint](../testing/turso-sql/masstree-read-view.md) remains incomplete:
the shared KV distinct-key insertion history fails, and a writer diagnostic
shows substantial contention in snapshot bookkeeping. The upper gate timed out
near its final controls; broad sanitizer qualification was interrupted for the
mainline integration. The [HLC integration](../testing/turso-sql/hlc-mainline.md)
now carries mainline `d056dccf8` through the SQL contracts while keeping certified
views separate from relaxed historical reads. Its native, runtime, SQL, KV and
CLI regressions, dependency/lint audits and bounded upper gate pass. The gate
finishes all 114 stages in 202.204 seconds on 32 logical CPUs. The
[point-validation checkpoint](../testing/turso-sql/masstree-point-validation.md)
now fixes distinct-key absence conflicts and maximum-key scan boundaries. It
passes 105 native cases, 98 component UBSan cases, the 70-case shared KV inventory,
and the Masstree CLI checks. The legacy scan characterization now asserts each
engine's ordinary OCC behavior; a separate retained paging history enforces the
same fixed-view requirement on both. The [writer-counter checkpoint](../testing/turso-sql/masstree-writer-lanes.md)
removes the metadata mutex from ordinary row writes. Its matched release
comparison improves eight-writer throughput by 2.48 times without a retained
view and 1.57 times with one. It passes 86 adapter/storage cases, 110 focused
ASan cases and complete Masstree SQL, differential, KV and CLI runs. TSan cannot
start in this container, and eight-writer scaling still trails four writers.
The [MEMORY policy checkpoint](../testing/turso-sql/memory-policy.md) then passes
68 SQL histories, six SQLite comparisons and the CLI suites on both engines.
The [journal-query checkpoint](../testing/turso-sql/journal-query.md) then matches
suspended PRAGMA lifetime, statement rollback, schema reprepare and failed
completion. Both engines pass 77 SQL histories, six SQLite comparisons and the
CLI suites. Turso passes 68 logical model cases, 1,870 core cases and 23,360
native corpus cases with 873 existing skips. The subsequent
[row-bounds checkpoint](../testing/turso-sql/row-bounds.md) fixes unchecked column
indices in the core Rust API, with 1,874 core cases, 68 model cases and four
focused native histories on each engine. The
[connection membership checkpoint](../testing/turso-sql/connection-leases.md)
then passes 116 runtime histories, the full 77-case KV and 78-case SQL inventories
on both engines, six SQLite comparisons and each CLI suite. Its upper gate
passes 114 stages in 210.577 seconds. The 68-history transition oracle is now in
CI. Connection leases preserve original authority without retaining storage or
log admission pins and fail permanently after uncertain completion or lease
loss. The [embedded replica integration](../testing/turso-sql/embedded-mainline.md)
then merges mainline `8fbd65013`, shares its replica controls through `mako-kv`
and fixes a Masstree bookkeeping limit that broke 10,000-key atomic batches.
It passes all 65 facade cases, strict runtime/KV/facade Clippy and focused KV/SQL
histories on both engines. The
[connection-exclusion checkpoint](../testing/turso-sql/connection-exclusion.md)
then binds both exclusion domains to durable prepare, recovery and physical
completion. A fresh transaction can exempt its original completed connection
without inheriting the connection's old read view. It passes 131 runtime cases
plus two added binding/capacity histories, 37 focused protocol cases, all 83 KV
and 78 SQL histories on both engines, six differential cases and each CLI suite.
Its upper gate passes all 116 stages in 216.464 seconds. Mainline remains at
the already merged `8fbd65013` after a fresh fetch. The
[runtime journal transition checkpoint](../testing/turso-sql/journal-transitions.md)
then qualifies that ownership through the frontend. Both engines pass 92 SQL
histories, six differential cases and each CLI suite. The 96-history SQLite
oracle, 26 storage cases, 71 frontend model cases, 1,874 core cases and 23,360
upstream SQL corpus cases pass, with nine core ignores and 873 corpus skips.
The [journal-options checkpoint](../testing/turso-sql/journal-options.md)
then passes 100 SQL histories and six differential cases on each engine, both
CLI suites and 215 SQLite reference histories. Turso passes 72 model cases,
1,874 core cases and 23,360 corpus cases, with the same ignores and skips.
The [SQL replica checkpoint](../testing/turso-sql/replication.md) then passes
four recovery histories plus the child entry point on each engine, including
lost-response resolution and original connection fencing after a partition.
Its local header/row/schema test and 99-history SQLite transition oracle pass.
The [multi-owner checkpoint](../testing/turso-sql/distributed.md) then passes
four histories on each engine for cross-owner row/index/catalog changes,
split-index scans, migration drainage and original lost-commit resolution.
The [constraint-code checkpoint](../testing/turso-sql/constraint-codes.md) fixes
the exposed error formatting gap and passes all 103 native SQL tests, six
differential cases, both distributed targets and the CLI suites on each engine.
Its SQLite 3.50.4 oracle passes 15 reference histories. The
[prepared recovery checkpoint](../testing/turso-sql/prepared-recovery.md) then
fixes stale admission routing after restart and qualifies original commit
resolution with a partially installed distributed SQL transaction. Both
engines pass the expanded SQL target, native migration/recovery cases, selected
Rocks API migration cases and the upper gate. The
[Mako corpus runner](../testing/turso-sql/corpus-runner.md) now passes an initial
140-case upstream slice and its native isolation/lifecycle test on both engines.
Strict Clippy and production dependency checks pass. The
[read-only checkpoint](../testing/turso-sql/readonly.md) adds fixed connection
access, reserved read-view capture and cursor cleanup. Both engines pass all
111 native SQL tests, six differential cases, eight production read-only cases
and an expanded 147-case Mako corpus slice. The 74-case logical model and
1,874-case core suite also pass. Read-only WAL journal-transition file-lock
error mapping, TEMP and defensive configuration were open at that point. The
[typed-fixture checkpoint](../testing/turso-sql/corpus-fixtures.md) now imports
ordinary SQLite fixtures into Mako and gives each case an isolated clone. Both
engines pass 158 selected upstream cases and four generated-default cases,
including full-table filtering over 10,000 users. The work also fixes repeated
RocksDB range-timestamp scans; its 43 component cases, 111 native SQL cases,
six differential cases, both distributed targets, 85 shared-KV histories and CLI
checks pass. The [schema-version checkpoint](../testing/turso-sql/schema-version.md)
adds transactional assignments, signed wraparound, cache refresh from each
connection's certified view and fixture imports with arbitrary schema cookies.
Both engines pass 117 native SQL cases, seven differential cases, replica and
multi-owner recovery, CLI checks and the 158-case corpus slice. The 79-case
logical model and 1,874-case core suite also pass. The
[query-only checkpoint](../testing/turso-sql/query-only.md) then matches
preparation, execution and literal conversion, preserving accepted I/O and
existing private transactions. Both engines pass 121 native SQL cases, eight
differential cases, CLI checks and an expanded 196-case corpus slice. The
85-case logical model and the core suite pass. The first full Mako corpus
probe stops after 43 passes on `affinity-any-strict-index-comparisons`. The
[integrity checkpoint](../testing/turso-sql/integrity.md) resolves its unsupported
PRAGMA by checking Mako's logical objects before Turso's SQL semantic checks.
Its 36 storage tests, 88 logical models and 1,874 core tests pass. Both engines
pass 124 native SQL cases, nine differential cases, replica/distributed recovery,
85 shared-KV histories, CLI checks and an expanded 283-case corpus slice. A
separate upstream integrity file passes 22 cases and preserves two ATTACH
feature-gate failures. The next empty-database discovery run reaches a
4,000-row aggregate at the 4,096-object staged limit. The
[larger-statement checkpoint](../testing/turso-sql/large-statements.md) raises
SQL's object allowance while retaining byte/undo/prepare budgets, and removes
repeated base-scan work. Both engines pass 126 native SQL cases, nine differential
cases, replica/distributed recovery, 86 shared-KV histories, CLI checks and an
88-case focused corpus slice. The shared models, Rocks transaction component
and native Rocks facade also pass. Continue the Mako corpus and preserve its
next failure. The continuation passes 191 cases and reaches the disabled
WITHOUT ROWID feature. The
[primary-tree checkpoint](../testing/turso-sql/without-rowid-primary-trees.md)
now routes those tables through logical cursors and fixes record affinity order
and primary-key collation overrides. Its 90 model tests, 1,874 core tests and
23,404 native Turso corpus cases pass. Both Mako engines pass focused native and
SQLite differential histories plus 125 corpus cases. The next checkpoint adds
DELETE by retaining composite primary keys before mutation and re-seeking them
around BEFORE triggers. The [DELETE checkpoint](../testing/turso-sql/without-rowid-delete.md)
also rejects hidden OLD/NEW rowid aliases while preserving real columns with
those names. Its 93 logical models, 1,874 core tests and 23,417 native Turso SQL
cases pass. Both Mako engines pass 130 native histories, 12 SQLite comparisons,
the replica/distributed suites, 86 shared-KV histories and 374 selected SQL cases.
The recorded DELETE selection defers one TEMP case and excludes one Turso MVCC
extension case. The [UPDATE checkpoint](../testing/turso-sql/without-rowid-update.md)
now retains primary-key targets and UPDATE FROM values, with trigger re-seeks
and corrected RETURNING row images. Its exact packaged frontend tree passes
95 models, 1,874 core tests and 23,431 native Turso SQL cases. Both Mako engines
pass 133 native histories, 15 SQLite comparisons, replica/distributed recovery,
86 shared-KV histories and 700 selected SQL cases. Four ATTACH cases remain
deferred, and five existing RETURNING cases require the CLI backend. The
[combined WITHOUT ROWID checkpoint](../testing/turso-sql/without-rowid-dml.md)
then adds complete secondary locators, UNIQUE constraints, schema changes,
stored-order input conversion, both conflict operations and foreign keys.
Its final frontend passes 116 models, 1,874 core tests and 23,654 native SQL cases. Both Mako engines
pass 147 native histories, 25 SQLite comparisons, replica/distributed recovery,
86 shared-KV histories and 1,955 selected SQL cases. The selection retains its
TEMP/ATTACH, WAL-checkpoint, CLI and extension exclusions. The trigger/view
checkpoint implements recursive-trigger configuration; its remaining Mako
gates remain required before full compatibility. The original stored-schema
comparison now passes with the following checkpoint's CREATE-text fix.
The [TEMP and schema-text checkpoint](../testing/turso-sql/temp-and-schema-text.md)
adds qualified private TEMP lifecycle and pragma patches to the feature
worktree. CREATE-text frontend checks pass, including 23,876 native SQL cases;
combined Mako qualification remains in progress. Keep physical-file tests,
frontend gaps and Mako storage failures
distinct in the recorded results.
The prior 23,360-pass corpus uses native Turso storage. Remaining phase 5 crash/migration histories, full sanitizer coverage,
the C API and the remaining phase 4 lifecycle checks stay open.
Shared transaction
types, sessions and runtime ownership now live in `mako-kv`; existing Rocks
API entry points and re-exports remain supported. The model now executes ordinary SQL and rollback
through logical sessions; unmapped native storage operations are rejected.
Phase 1 passed its model and native regression gates. SQL must not reach Mako
clients until phase 2 qualifies reads visible before commit.
Source preparation and SQL checks are available through
`scripts/sql/prepare_turso.py` and `ci/sql.sh`.

[yesquel-paper]: https://cs.nyu.edu/~mwalfish/papers/yesquel-sosp15.pdf
[yesquel-code]: https://github.com/mkaguilera/yesquel/blob/master/src/dtree.cpp
[turso-cursor]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/core/storage/btree.rs#L723
[turso-executor]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/core/vdbe/execute.rs#L4497
[turso-compat]: https://github.com/tursodatabase/turso/blob/a574b02af3fd637a620b62525c6b62250c887654/COMPAT.md
