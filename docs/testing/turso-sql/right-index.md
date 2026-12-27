# Repeated scans in index order

The [table scan change](right-rowids.md) did not affect the second
fixture for `where-random-checks-right-join-unmatched-rows`. Its
`INT PRIMARY KEY` supplies a separate index. A temporary table keyed
only by row ID could visit the rows in a different order.

Patch 0168 gives a single-column index scan a temporary index. Its key
holds a position in the scan and the original row ID. Increasing positions
preserve ascending order. Decreasing positions preserve descending order.
The position also distinguishes tied keys. The planner uses this only when
no expression needs the original key. It excludes partial, expression and
index-method scans as well as explicit index hints and row security filters.
The first scan streams, the unmatched pass uses the persistent table, and
the second scan falls back to the original index above 128 entries.

## Checks

The regression exposed the missing copy step in a plan that used
`DeferredSeek`. It compares results with SQLite for both directions,
duplicate NULLs, nonmonotonic signed row IDs, a correlated subquery and
a 129-row fallback. The 295 logical tests and all 1,544 cases in the
right/full join suite passed. The latter used the production SQL adapter
on the shared KV model. The frontend series verified at tree
`bcb72cd0157e336234e06a4a3591fe447dd3520b`.

The separate-index model profile went from 161,518 reads and 240,101
validations to 11,549 and 30,143. The rowid-alias profile retained
11,534 reads and 30,087 validations. These are the same counter probes
as in the table scan checkpoint. The reduced 1,000-user indexed case,
including SQL setup, took 7.41 seconds on Masstree and 8.50 seconds on
RocksDB. Before both changes the times were 22.69 and 23.07 seconds.

Both native runners passed the original query on both 10,000-user
fixtures. The 90-second query limit stayed in effect. Reported case
times also include fixture import, which runs outside that limit.

| Engine | Rowid alias | Separate index |
| --- | ---: | ---: |
| Masstree | 145.55 s | 114.85 s |
| RocksDB | 170.22 s | 146.76 s |

The [artifact hashes](right-index-logs.sha256) cover the commands,
runners, model counters, fixtures and native execution journals.
The separate large matched-row index case remains open.
