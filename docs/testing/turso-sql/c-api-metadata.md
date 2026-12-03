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
fixture build pass on each engine. The combined 63-case/4,309-observation older
native suite still needs a full run on the final integrated source. The three
logical BLOB modes remain failing, so the complete `ci/sql.sh capi` gate is open.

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

BLOB work continues in an isolated frontend draft. The first scoped fix retains
C connection ownership and reports BLOB diagnostics. It passes both binding test
profiles, strict binding Clippy, and six of 15 initial reference modes. A later
unqualified core draft matches 11 modes after fixing parked writers and row
expiry. Rollback, TEMP/attached catalogs and Mako logical cursor support remain
unfinished. These BLOB drafts are not part of this integrated checkpoint.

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
- `sql-capi-metadata-mainline-02.json`: current mainline already included.

The complete SQL corpus, large records, failure recovery, sanitizers, performance
and remaining SQLite application APIs still require qualification.
