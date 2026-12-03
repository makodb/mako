# Reuse immutable corpus fixtures

Read-only cases now open fresh SQL connections to the imported Mako template.
They keep separate transaction state, schema caches, settings and TEMP data.
The template is exposed only through `connect_readonly`; SQL cannot remove
that access restriction with `PRAGMA query_only=OFF`. Writable cases still
receive separate copied namespaces. Importing and copying must succeed before
any case receives a connection. Every test statement continues to run through
Turso and Mako, with no source-SQLite fallback.

The earlier full discovery spent a median 29.09
seconds copying the same 22,767 objects and 3,513,878 bytes per case for the
first generated-default layout. The retained histories contain 40 completed copies,
including cases whose SQL results were not reported before interruption. These
are setup measurements, not extra passing cases or release performance results.

## Validation

Both RocksDB and Masstree pass the runner's two native tests and strict Clippy.
The extended isolation test keeps two read-only connections and a writable
copy alive together. It checks rejected main-table and schema writes, immutable
access after query_only changes, separate TEMP tables, private settings, TEMP
rollback and commit, reader survival after another connection closes, and
unchanged main data while the writable copy changes its data and schema.
The captured template objects remain identical after these operations.

Each engine also passes eight executions of the four unchanged `select-count*`
tests in `sqlite-sqltests/agg-functions/default.sqltest`, across its two database
configurations. Each configuration uses one imported namespace and four distinct
connections with zero copied objects. Input DB/WAL hashes
match the frozen generated fixture. Import still happens once per process;
fingerprint checks, connection setup and SQL execution still incur work.

| Engine | Whole eight-case run | Both fixture imports |
| --- | ---: | ---: |
| RocksDB | 466.74 s | 335.98 s |
| Masstree | 361.36 s | 258.25 s |

The first new isolation test incorrectly expected `42` after assigning an
integer to a REAL-affinity column. Pinned SQLite returns `42.0`. The corrected
test expectation and original failing run are retained; production SQL and
existing corpus expectations were not changed.

## Evidence and scope

Records under `/build/logs` in the build container include
`sql-readonly-fixtures-qualified-01.json` for the incorrect new expectation,
`sql-readonly-fixture-real-oracle-01.json` for its SQLite check,
`sql-readonly-fixtures-qualified-02.json` for completed RocksDB checks and its
incorrect four-result inventory assertion,
`sql-readonly-fixtures-selection-inventory-01.json` for the corrected eight-case
selection, `sql-readonly-fixtures-qualified-03.json` for both passing engine gates, and
`sql-readonly-fixtures-reuse-audit-01.json` for namespace, object-copy, timing
and native-history evidence. Source, binary and input hashes accompany the runs.

This changes corpus tooling only. The frontend remains at patch-0075 tree
`260cc9bbfc3312fe39d66c08610a268185d2e89d`. Production SQL, transaction and
storage code are unchanged. Full Mako corpus and SQLite compatibility remain
open; the next discovery uses the qualified RocksDB executable.
