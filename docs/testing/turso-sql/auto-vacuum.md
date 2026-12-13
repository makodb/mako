# Auto-vacuum over transactional KV

Mako stores the auto-vacuum mode beside the SQL page size and journal policy in
header version 5. Connection initialization reads all three from one certified
metadata observation. Older development headers are rejected. Tree metadata and
record formats do not change.

The frontend reads and changes the connection's cached mode during preparation.
Accepted FULL and INCREMENTAL assignments persist when stepped. A fresh data
capture refreshes the cache, while a full rollback leaves its last cached choice
until that capture. Enabled modes can switch in place. Changing between NONE and
an enabled mode requires logical `VACUUM`, which remains unimplemented.

FULL reclaims free logical allocation units immediately before committing the
original Mako writer. INCREMENTAL keeps them until explicit reclamation.
`PRAGMA incremental_vacuum(N)` admits a writer and performs at most N steps.
Each successful step returns a row with zero columns. Omitted, invalid or
nonpositive bounds mean all free units. SQLite also permits explicit steps
inside a FULL-mode transaction before its commit.

Reset or finalization after a result row keeps completed steps. An enclosing
transaction or savepoint can still undo them. A step error rolls back the
statement's effects. Reclamation changes the current allocation ledger without
deleting versions owned by retained readers. These units describe logical SQL
storage, not SQLite file pages or physical KV compaction.

The implementation adds `Catalog::auto_vacuum` and
`Catalog::incremental_vacuum` to the logical contract. The latter supports I/O
suspension. The frontend model seeds free units to test dispatch, resume,
failure and reset. Allocation from actual row changes is checked through the
production adapter over `MemoryBackend` and then through native Mako.

## Checks

- The four mode/cache/commit tests failed before the auto-vacuum change and
  pass afterward. Four incremental regressions failed before its implementation.
- All 18 production adapter model tests pass, including bounds, zero-column
  results, reset, rollback, readonly/query-only admission, attached catalogs and
  retained readers.
- All 66 storage tests and strict owned storage/adapter lint pass. Storage
  coverage includes transactional metadata, injected write failure, invalid
  modes, old-header rejection and effective versus persisted commit policy.
- All 251 selected frontend logical tests pass, including three new I/O,
  reset/drop and injected-error tests. All 1,900 core tests pass, with nine
  existing ignores.
- Thirteen pragma cases pass against pinned SQLite 3.50.4. The same cases and
  eight SQL smoke cases pass through the production adapter in 0.22 seconds.
- Six fresh native histories pass: NONE, FULL and INCREMENTAL on each of
  RocksDB and Masstree. Each restarts both participants and checks persisted
  mode, page size, free units, indexed data and integrity. The six test processes
  take 12.86 seconds in total, excluding the build.

The reference probes retain prepare-only assignments, rollback, argument
conversion and incremental reset observations. The first incremental test build
failed because `StepResult` does not implement equality. The corrected baseline
reproduced all four intended failures. Implementation tests then exposed a
missing bytecode label-resolution entry and reset discarding completed steps;
both failures and their fixes are retained.

Evidence is in `/build/logs/sql-autovacuum-oracle-01.json`,
`sql-incremental-oracle-01.json`, `sql-incremental-components-01.json`,
`sql-autovacuum-native-01.json` and `sql-autovacuum-integration-01.json`.
The [hash manifest](auto-vacuum-logs.sha256) identifies the logs, test source,
reference inputs and native binary.

Logical `VACUUM`, deferred mode transitions through it, full SQLite compatibility
and the remaining distributed failure/recovery gates are still open. Native
Turso page storage still lacks enabled incremental reclamation; it reports an
explicit error. The Mako path uses logical storage throughout.
