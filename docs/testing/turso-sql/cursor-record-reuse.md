# Positioned cursor record reuse

Status: qualified on both storage engines for the gates below. Full SQLite
compatibility remains open.

The bounded full-Mako discovery reported 130 passes, no result mismatches and
one timeout. This unchanged query in the generated-default aggregate corpus
exceeded its 90-second deadline:

```sql
SELECT id, first_name, avg(age) FROM users group by last_name limit 1;
```

The earlier interrupted discovery timed out on the same query before fixture
reuse was introduced. Its eager dispatch hid the error behind earlier results.
`sql-cursor-timeout-baseline-01.json` retains both native histories. The deadline,
SQL and expected result remain unchanged.

## Candidate behavior

The adapter previously sought the logical tree again for every `record()` and
`rowid()` call. It now records the catalog alias, SQL mutation generation,
staged mutation generation and active/retained source alongside a positioned
record. Matching stamps permit reuse only in an untouched active attempt,
after `Session::validate_catalog_alias` confirms storage authority.

The shared KV provider verifies the exact alias and heartbeats every original
participant. It does not refresh the snapshot or admit writes. Staging forwards
this check to the provider and retains failures under the original transaction
identity. Other providers default to declining validation, which keeps the
ordinary read path. Inherited aliases also decline because their data has a
separate completed-reader authority. SQL keeps full seeks for retained readers
and attempts with private writes.

Two failing native regressions required this provider check:

- An active writer can serve tree metadata from its private overlay. After a
  remote participant restarts, that metadata allowed a cached base row to escape
  even though an uncached read rejected the lost authority. The first fixture
  placed rows locally, so both reads succeeded; that inconclusive run is retained.
- Even an untouched attempt can have metadata on owner 0 and row objects on
  owner 1. After migration and an owner-1 restart, the metadata read succeeded
  while the uncached row read failed. The provider must check both authorities.

Generation changes force a refresh after sibling writes, savepoint rollback,
completion or a new catalog capture. Peer commits do not refresh an existing
snapshot. Invalidating a record clears its reuse stamp.

## Evidence so far

`sql-cursor-active-authority-before-02.json` records the first failing remote
case. Restricting reuse to untouched attempts and retained readers passed five
direct tests on both engines, recorded in
`sql-cursor-active-authority-after-02.json`. That restriction still used metadata
as its authority check and failed the split-owner regression in
`sql-cursor-split-authority-before-02.json`.

The current shared-KV implementation passes seven direct cursor tests on both
engines, recorded in `sql-cursor-split-authority-after-02.json`. These include
two child-process fixtures and five histories. Both engines also pass four new
KV contract histories and strict adapter Clippy, recorded in
`sql-cursor-kv-validation-qualified-01.json`. The KV histories check unchanged
snapshots, private writes and savepoints, rejected alias handles, remote loss
poisoning private reads, and inherited-reader fallback. Adapter CI runs the
cursor histories in fresh processes and includes the new KV histories.

The earlier metadata-based candidate passed the original grouped query in
both generated layouts. Whole-case time after subtracting fixture import was
50.48 and 45.74 seconds; this includes connection setup and is not isolated
query latency. It also passed 305 native RocksDB tests and 18 differential
cases before an intentional interruption to investigate authority.
`sql-cursor-histories-cancelled-01.json` preserves the completed logs.

The subsequent restricted candidate passed six unchanged grouped/DISTINCT
aggregate executions per engine in `sql-cursor-aggregates-qualified-02.json`.
Its first selection used an unsupported bracket filter and ran zero cases;
the count assertion caught this. The corrected selection copies exact original
test blocks and both original database directives, with their hashes retained.
Those timings belong to the metadata-based implementation.

## Current qualification

The provider-validation implementation passes all six original aggregate
executions on both engines with the unchanged 90-second SQL deadlines.
Whole-case times include fixture import and connection setup; they are not
isolated query timings. `sql-cursor-aggregates-qualified-03.json` retains the
exact original SQL blocks, expectations, executables and source identities.

Both engines also pass 305 native SQL tests, 36 SQLite differential histories,
eight replication histories, eight distributed histories and all 152 shared
KV contract cases. `sql-cursor-histories-qualified-04.json` checks each complete
case inventory and runs native cases in fresh processes. The seven direct
cursor tests, four new KV cases and strict adapter/KV/runtime Clippy retain
their earlier evidence for the same production source.

The first Masstree KV run stopped when a read-only source transaction saved
Commit but a participant completion RPC timed out. The failed history remains
in `sql-cursor-masstree-kv-failure-01.json`. Three exact-case repeats and the
131 previously unreached cases passed. On a copy of that history, resolving
the original transaction twice returned Commit without replay. A later complete
152-case recheck passed. This establishes the listed test results and recovery
behavior, but the original transport delay remains unexplained. It is an open
liveness issue, alongside the earlier local-participant timeout.

The unchanged C application suite passes on both engines with 63 fresh-process
cases and 4,309 observations across 58 groups. Four ownership tests, C/C++
header checks, strict own Clippy and the production dependency audit also pass.
`sql-cursor-capi-qualified-01.json` compares every observation with the prior
qualification chain to pinned SQLite.

The complete actual-Mako corpus is the next discovery gate. These selected
passes do not close full compatibility or explain the earlier distributed
local-participant timeout. The standalone sleep and reallocation drafts have
not been integrated into this frontend.

All records above live under `/build/logs` in the build container. Input hashes,
test executables and failing histories are retained alongside the records.
The frontend remains at patch-0075 tree
`260cc9bbfc3312fe39d66c08610a268185d2e89d`.
