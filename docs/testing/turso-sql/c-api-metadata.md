# C API metadata, ownership and attachment configuration

Patches 0077–0085 add sleep and reallocation, serialize C calls, preserve bound
input ownership, evaluate result parameters at their use sites, own column
metadata strings, and implement table-column metadata. Schema caches now survive
rollback and failed reloads across main, TEMP and attached catalogs. Lazy
savepoints retain their outer frame until commit succeeds. Aggregate callback
failures use the same statement-rollback behavior as SQLite.

The integrated frontend tree is
`0c979dc7e84359b42eec4bb0c6c57a5217afa2dc`, including the earlier ANALYZE fix.
Mako SQL remains independent of the RocksDB facade. Persistent table, index and
catalog access uses shared KV transactions.

## Production C attachment configuration

`mako_sql_catalog_configure_attachment` maps an exact attachment name to another
initialized catalog on the same runtime. Configuration applies to future C
connections; an already-open connection retains its captured configuration.
Connections retain their catalog ownership after registration handles close.
Self-aliases and repeated configuration of the same mapping are allowed.
Rebinding a name to a different catalog, or crossing backend owners, is rejected.

Both engines pass the native ownership history, including validation errors,
old and new connections, self-aliases, dropped registrations, and atomic
cross-catalog rollback and commit. The first native metadata attempt failed
because this configuration API was missing. Its failure logs remain retained.

## Differential native cases

The permanent fixture builder compiles unchanged C cases against the pinned
SQLite library and the production Mako C library. Each mode gets a fresh process
and durable Mako runtime. Explicit opens become separate initialized catalogs;
TEMP and explicit private attachments retain their SQL semantics. Fixture
manifests record input and artifact hashes and expected observation counts.

The current inventory has 125 modes and 698 expected JSON observations across
16 fixture groups. The only optional comparison field is a scheduling observation
in the serialized `changes` call; its result and lifecycle checks remain required.
Each mode is a separate Rust test with the existing 180-second deadline. A
coverage test checks that the manifest and compiled test list agree.

On candidate 02, RocksDB matched 117 of 121 modes. Three BLOB modes failed at the
unsupported logical BLOB open. One deferred-foreign-key mode returned the correct
transaction state but lost extended error code 787, reporting primary code 19.
Masstree had the same failures and two 180-second batch timeouts. Completed
comparisons in those batches matched SQLite; the unfinished modes were unqualified.

Patch 0085 preserves structured constraint codes in the C binding. Mako's SQL
dialect kept the structured foreign-key error, but the binding recognized only
the older error variant. Four new traces test COMMIT and RELEASE in primary and
extended-result-code modes, including reset/finalize and cleanup.

Candidate 03 passes all 53 focused native checks: seven on RocksDB and 46 on
Masstree. These include the four new constraint traces, the original deferred-FK
case, attachment ownership, manifest coverage, and all 22 metadata histories and
17 binding-owner modes on Masstree. Strict C API Clippy passes on both engines.
The test split resolves the batch-budget problem without increasing the deadline.
It does not resolve the separately recorded distributed completion timeouts.

Both production profiles, C/C++ headers, dependency checks and utility comparisons
passed during candidate 01. The shared oracle and current 125-mode reference
fixture build pass on each engine. The final integrated source at
`4ca800076735ffe6897564d5645f7fec5317ca06` now passes the older native suite
on both engines: 63 cases and 4,309 C observations each. Its frontend tree is
`0c979dc7e84359b42eec4bb0c6c57a5217afa2dc`. This run also checks the C consumer
build and C++ header. The three logical BLOB modes remain unsupported in this
integrated source, so the complete `ci/sql.sh capi` gate is open.

## Frontend qualification and retained failures

The standalone metadata candidate passed 387 selected integration cases,
including 181 logical models; 1,879 core tests with nine existing ignores; 18 C
binding tests; six provider tests; and strict binding Clippy in both profiles.
PostgreSQL compilation passed. Core Clippy retained its 104 errors and one warning
from the pinned baseline, with no added diagnostics. It is not a strict pass.
The retained 4,309 C observations, new metadata/cache/savepoint cases, and aggregate
failure histories match SQLite on that standalone candidate. The combined Mako
frontend also contains two earlier ANALYZE models; its full 183-model run remains
required.

The first native fixture helper deleted failed histories when a comparison
assertion ran after directory cleanup. A failing negative control verified the
repair. Candidate 02 preserves 12 explicit failed histories, now archived with
hashes. Its two killed Masstree batches retain logs but lack reliable per-case
history mappings. The individual-mode helper writes the history path before
starting the C process, including for timeout diagnosis.

BLOB work continues in isolated frontend and Mako provider drafts. The frontend
now matches all 30 scoped reference modes covering handle ownership, row expiry,
rollback, TEMP and attached tables, schema-cookie retry, null database names,
and generated-column restrictions. It passes 1,881 core tests with nine existing
ignores, 184 logical models, 18 binding tests, six provider tests, strict binding
Clippy in both profiles, PostgreSQL compilation and five checkpoint tests with
I/O yields. Core Clippy has the same 104 errors and one warning as the baseline.

The broader BLOB integration selection passes 42 tests and fails two old
expectations that deliberately differed from SQLite. Those tests expect a parked
BLOB writer to block SQL writes and permit access to an ordinary column of a
table with generated columns. The retained SQLite comparisons show the opposite
behavior. The updated expectations pass in the complete 44-case BLOB selection.

The isolated Mako provider passes 34 C checks, five SQL transaction histories
and two cursor-authority histories after participant restarts on each engine. Its sixth
SQL history exposes a remaining frontend restriction: a BLOB write can create
non-UTF-8 TEXT, but a later SQL read rejects it as corrupt. The failing durable
histories from both engines are archived. Fixing this requires safe raw TEXT
handling throughout the frontend; bypassing Rust UTF-8 validation is not a valid
repair. The sole provider Clippy finding is fixed, and strict adapter/C API
Clippy passes on both engines. A further diagnostic confirms that a fresh BLOB
handle reads the committed raw bytes before the SQL query rejects them.
These drafts are not part of the integrated metadata checkpoint.

A subsequent isolated frontend draft changes owned and borrowed TEXT values to
bytes. Rust string conversions check UTF-8; record copies, built-in comparisons,
hashes, numeric prefixes and C text input/output preserve the original bytes.
The original raw TEXT failure now passes on both engines, together with the
other five BLOB transaction histories. Native test compilation first caught three
helper conversions that still assumed strings; the corrected helpers use either
raw bytes or checked strings according to their fixture contract.

Two SQL regressions and all 42 C observations match SQLite. The foundation passed
three of five extended cases. Subsequent changes implement SQLite's byte traversal
for Unicode and patterns, preserve bytes in JSON quoting, and share byte-based
formatting between SQL and C. All five extended cases now pass, together with
130 formatting queries and 176 C formatting observations. The C baseline had
123 mismatches before the formatting fix. The unchanged formatting suite also passes all 182 cases, and 126 additional
boundary queries match SQLite. The first broad core run passes 1,875 tests and
fails six, including a vertical-tab numeric parsing regression and five old
rejection expectations. Both C binding profiles pass, with 18 and six tests.
After fixture updates, all 184 logical models, 44 BLOB integration cases and the
direct raw-text integration case pass. After correcting the numeric whitespace
regression, old rejection expectations and missing test imports, all 1,881 core
tests pass with nine existing ignores. Subsequent PostgreSQL changes compile the
frontend, server and CLI with checked text conversion. All 178 frontend unit
tests and 45 server tests pass. Of the embedded tests, 63 pass, including two new
encoding checks. The remaining primary-key constraint-name failure reproduces
on the unchanged BLOB base.
Callback probes preserve raw bytes through UDFs and explicit ORDER BY collations.
They exposed an embedded-NUL error in expanded SQL, which is now fixed. The final
comparison passes all scoped SQL cases and matches 42 raw text observations,
176 C formatting observations and 14 callback/expanded-SQL observations. All 20
statement integration cases pass. Custom collations in schema definitions remain
unsupported. The first C consumer build used Turso's
header, which lacks the SQLite `sqlite3_blob` typedef. Compiling the same consumer
against the pinned SQLite header succeeds and all observations match. The header
failure is retained, and declaration compatibility remains required.

`sql-raw-text-foundation-01.json` identifies the earlier frontend foundation and
provider archive. `sql-raw-text-checkpoint-02.json` identifies the later staged
frontend tree and patch for the expanded qualification. Checkpoint 03 adds the
PostgreSQL changes. Checkpoint 04 records the JSON draft and its failures before
formatting. The earlier broad BLOB qualification does not qualify this changed
text representation.

The JSON draft preserves bytes through parsing, rendering, extraction, path
lookup and caching, aggregate labels, and `json_each`/`json_tree` columns.
Unicode escape decoding shares SQLite's rules with JSONB validation, including
unpaired surrogates and truncated escapes. Raw indentation and BLOB error
positions also match the reference. All 171 new reference queries and 1,365
existing JSON cases pass. The core run passes 1,880 tests and fails one old
expectation that replaces an invalid key byte. A separate SQLite query confirms
the raw byte, and the updated test checks byte output and checked-string failure.
After that test change and formatting, all 1,881 core tests pass with nine
existing ignores. All 171 new JSON queries and 1,365 existing cases still pass.

The new Mako raw JSON history covers records, expression indexes, uniqueness,
visibility and rollback. It passes on both engines, together with all six BLOB
histories on each. The optional Serde probe initially failed bincode reads and
raw CBOR round-trips. Typed binary byte buffers fix those current-format cases.
All six JSON/bincode/CBOR round-trips pass, as does legacy bincode reading.
Legacy CBOR text tags need the documented conversion; that observation still
fails and is retained. Two permanent Serde tests pass after the fix. Before it, one passed and
one failed.

Checkpoint 06 passes 1,884 core tests with Serde enabled and nine existing
ignores, 184 logical models, 18 standalone and six provider C binding tests.
The BLOB integration group initially passed 43 tests and failed an obsolete
JSON replacement-character expectation. Sixteen SQLite queries verify the
raw-byte expectation, and the updated group passes all 44 tests. Rust bindings
and PostgreSQL frontend/server/CLI checks pass. Native run 04 repeats all seven
scoped SQL histories on each engine. All scoped SQL and C comparisons pass,
including 171 new JSON queries, 1,365 existing JSON cases, 182 existing printf
cases, and 42/176/14 raw-text/formatting/callback C observations.

A direct memchr dependency bounds long byte searches. The repeated-prefix
512 KiB probe drops from 4.12 seconds to 0.30 seconds in single runs, with
identical results. Clippy retains the same 104 errors and one warning as the
BLOB baseline, with no new or removed findings. This is not a strict Clippy pass.
The native C fixture list now includes the five raw-byte modes. The combined
run on both engines is pending. Broader callbacks, native recovery and the
full compatibility gates remain open.

`sqlite3_blob_reopen` is still missing. Its eight initial reference traces
require the same transaction while moving between rows. Eight additional
traces show that failed retargeting preserves preceding writes. Autocommit
commits them when the failed handle's statement is the last active statement;
an explicit transaction or sibling handle retains ownership. Bounds errors
still precede ABORT after failure. Repeating reopen on an invalidated handle
returns ABORT while retaining the connection's previous diagnostic.

Evidence under `/build/logs`:

- `sql-capi-table-metadata-qualified-10.json` and
  `sql-capi-table-metadata-library-10.json`: standalone source and qualification.
- `sql-capi-lifetimes-rebased-01.json`,
  `sql-capi-table-metadata-packaged-01.json`,
  `sql-capi-metadata-root-applied-01.json` and
  `sql-capi-constraint-root-applied-01.json`: patch integration identities.
- `sql-capi-metadata-native-inputs-01.json` and
  `sql-capi-metadata-native-result-01.json`: original missing-attachment failure.
- `sql-capi-fixture-retention-01.json`: failing history-retention control.
- `sql-capi-metadata-native-inputs-02.json`,
  `sql-capi-metadata-native-result-02.json`, and
  `sql-capi-metadata-failure-archives-02.json`: original failures and archives.
- `sql-capi-deferred-fk-discovery-02.json`: four failing extended-code traces.
- `sql-capi-metadata-native-inputs-03.json` and
  `sql-capi-metadata-native-result-03.json`: 53 passing focused native checks.
- `sql-capi-blob-before-01-result.json`, `sql-capi-blob-after-01-result.json`,
  `sql-capi-blob-binding-result-01.json`, and
  `sql-capi-blob-ownership-packaged-01.json`: isolated BLOB ownership work.
- `sql-capi-metadata-retained-native-inputs-01.json` and
  `sql-capi-metadata-retained-native-result-01.json`: final 63-case and
  4,309-observation runs on both engines.
- `sql-capi-blob-after-06-result.json`, `sql-capi-blob-rollback-after-06.json`,
  and `sql-capi-blob-open-contexts-after-06.json`: 30 standalone comparisons.
- `sql-capi-blob-frontend-result-02.json`, `sql-capi-blob-core-clippy-audit-01.json`,
  `sql-capi-blob-integration-result-01.json`, and
  `sql-capi-blob-checkpoint-result-02.json`: frontend results and retained failures.
- `sql-blob-provider-native-result-02.json`: 34 passing RocksDB C checks followed
  by a Rust test import error. `sql-blob-native-test-import-fix-01.json` records
  the test-only repair to use the public `Blob` re-export.
- `sql-blob-provider-native-inputs-03.json` and
  `sql-blob-provider-native-result-03.json`: both-engine BLOB qualification,
  including the retained raw TEXT and Clippy failures.
- `sql-blob-provider-raw-text-failure-03.json` and
  `sql-blob-provider-raw-text-failure-masstree-03.json`: archived raw TEXT failures.
- `sql-blob-cleanup-draft-01.json` and `sql-blob-cleanup-inputs-01.json`:
  subsequent test/Clippy repairs and qualification inputs.
- `sql-blob-cleanup-result-01.json` and
  `sql-blob-cleanup-failure-archives-01.json`: 44 BLOB integration passes,
  strict owned Clippy on both engines, and two retained raw TEXT failures.
- `sql-blob-checkpoint-01.json`: isolated frontend patch 0087 and provider
  archive. Neither patch 0086 nor 0087 is integrated into this worktree yet.
- `sql-raw-text-before-02.json`: SQLite preserves raw TEXT through casts, binding,
  byte access and string operations; the earlier frontend rejects or replaces it.
- `sql-raw-text-sql-before-result-01.json`: both new SQL regressions fail before
  the representation change.
- `sql-raw-text-after-result-01.json`: passing build and two SQL regressions,
  followed by the retained C header failure.
- `sql-raw-text-matrix-before-01.json` and `sql-raw-text-pilot-result-01.json`:
  five original extended SQL failures, 42 matching C observations and the
  three-pass/two-failure extended result on the changed source.
- `sql-raw-text-native-result-01.json`: native fixture compilation failures.
- `sql-raw-text-native-inputs-02.json` and `sql-raw-text-native-result-02.json`:
  all six scoped SQL BLOB histories pass on each engine.
- `sql-raw-text-foundation-01.json`: archived source for those results.
- `sql-raw-text-mainline-01.json`: another fetch confirms mainline is included.
- `sql-raw-text-after-result-03.json`: all 11 scoped SQL cases, 42 raw C
  observations and 176 C formatting observations pass.
- `sql-raw-format-boundaries-01.json`: 126 boundary queries and 182 existing
  formatting SQL cases pass.
- `sql-raw-text-test-check-result-01.json` and
  `sql-raw-text-test-check-result-02.json`: retained compilation results.
- `sql-raw-text-frontend-result-01.json`: first broad core and binding results;
  integration groups fail compilation and are not counted as passing.
- `sql-raw-text-frontend-result-02.json`: 184 models, 44 BLOB integration cases,
  one raw-text integration case and both binding suites pass. Core test
  compilation fails on two missing test imports, retained before correction.
- `sql-raw-text-frontend-result-03.json`: 1,881 core tests with nine existing
  ignores and 20 statement integration cases pass.
- `sql-raw-text-after-result-04.json`: final scoped SQL and C comparisons pass,
  including char surrogates and expanded SQL with malformed text and NUL.
- `sql-raw-text-checkpoint-02.json`: staged draft tree and patch for this result.
- `sql-raw-text-remaining-before-01.json`: remaining char and JSON mismatches.
- `sql-raw-text-callbacks-before-02.json` and
  `sql-raw-text-callbacks-before-03.json`: schema-collation rejection and the
  expanded-SQL mismatch; UDF and explicit collation byte checks pass.
- `sql-raw-text-checkpoint-03.json` and `sql-raw-text-pg-tests-result-02.json`:
  PostgreSQL source and results. `sql-pg-pkey-baseline-01.json` retains the
  primary-key constraint-name failure on the unchanged base.
- `sql-raw-json-before-01.json` and `sql-raw-json-after-result-01.json`:
  all seven initial groups fail; the first candidate passes four.
- `sql-raw-json-boundaries-before-02.json` and `sql-json-escapes-03.json`:
  reference comparisons for indentation, error positions and escape decoding.
- `sql-raw-json-after-result-02.json` through `sql-raw-json-after-result-04.json`:
  retained SQL/core failures, including the corrected escape regression and
  the later 171-query and 1,365-case passes.
- `sql-raw-json-after-result-05.json`: all scoped JSON and core checks pass
  after formatting and the corrected expectation.
- `sql-json-raw-key-unit-reference-01.json`: SQLite retains the key byte that
  the old core test expected to replace.
- `sql-raw-text-checkpoint-04.json`: archived JSON source and provider tests;
  its diff check records trailing spaces in an earlier formatting fixture.
- `sql-raw-text-native-result-03.json`: six BLOB histories and the new JSON
  record/index/rollback history pass on each engine.
- `sql-raw-text-checkpoint-05.json`: formatted source and provider archive for
  the passing core, JSON and native results.
- `sql-raw-text-serde-before-01.json`: retained binary serialization failures.
- `sql-raw-text-format-review-01.json` and `sql-raw-text-format-applied-01.json`:
  formatting limited to hunks intersecting changed code.
- `sql-raw-json-mainline-01.json`: latest fetch still finds mainline included.
- `sql-capi-blob-reopen-before-01.json`: missing API and reference behavior.
- `sql-blob-mainline-01.json`: mainline fetched and already included.

The complete SQL corpus, large records, failure recovery, sanitizers, performance
and remaining SQLite application APIs still require qualification.

Further records under `/build/logs`:

- `sql-raw-text-frontend-result-04.json`: core/model/binding results and the
  retained obsolete JSON integration assertion failure.
- `sql-json-raw-key-integration-reference-01.json`: sixteen reference queries.
- `sql-raw-text-consumers-result-01.json`: corrected 44-case BLOB group and
  Rust/PostgreSQL consumer compilation.
- `sql-raw-text-after-result-05.json`: SQL/C comparisons and search scaling.
- `sql-raw-text-native-result-04.json`: seven SQL histories per engine.
- `sql-raw-text-core-clippy-audit-02.json`: unchanged baseline diagnostics.
- `sql-raw-text-serde-after-01.json`: current codecs and legacy observations.
- `sql-text-serde-unit-after-01.json`: permanent typed-binary and JSON tests.
- `sql-raw-text-checkpoint-06.json`: source and provider archive, with native
  C qualification explicitly pending.
- `sql-capi-blob-reopen-failures-before-01.json`: eight failure/visibility
  traces; the frontend still has no reopen entry point.
- `sql-raw-text-mainline-03.json`: fetched mainline was already included.
