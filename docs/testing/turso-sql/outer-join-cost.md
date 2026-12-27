# Full outer join performance

Ten cases selected by `grace-full-outer-*` from `join/hash.sqltest`
passed on the Mako KV model in 137.25 seconds. Eight of them appear in
the [original native discovery errors](corpus-runner.md). The 1,500-row
equality case alone took 75.37 seconds on the model.

For the 500-row no-overlap case, the original model query returned
1,000 rows in the count and took 8.18 seconds. Two separate diagnostic
versions use the same input and expectation. One creates an index on
`t2(c)`. The other uses a materialized CTE selecting `c` from `t2`.
Both return the expected count. These are debug runs on a shared host.

| Diagnostic | KV model | Masstree | RocksDB |
| --- | ---: | ---: | ---: |
| Explicit right-side index | 0.91 s | 8.42 s | 9.69 s |
| Materialized right side | 1.98 s | 76.62 s | 77.51 s |

The native timings include table setup. These two variants change the
query or schema and cannot qualify the original cases. The [hashes](outer-join-cost-logs.sha256)
cover the selection, the separate probes, the runner binaries, native
journals and the historical failure inventory.

In the pinned Turso source, `try_hash_join_access_method` declines joins
that keep unmatched right rows. The planner also rules out building an
automatic index on a preserved right table.
Patch 0166 lets the main loop
probe a temporary index for ordinary logical rowid tables without a row
security filter. Each seek key must be an equality from this join's ON
clause with a dependency on another table. The unmatched pass reads the
original table and uses the matched rowids. The persistent cursor authority
checks and pager-backed planner remain unchanged.

## Regression and qualification

The original planner scanned the right table during the main loop. The
initial experiment checked for the word `AUTOMATIC` in the plan and
failed even after the planner selected an index. Turso identifies it by
the generated `ephemeral_` name. The first restricted build used the
wrong field for a grouped range constraint. The corrected code uses the
equality reference. The final regression checks the plan and compares
results with SQLite for duplicates, NULLs, row identities, extra
conditions and empty input. It also covers `NOT INDEXED`, range predicates and the automatic index
setting. The final test reproduced the old scan on the pre-patch tree.

All 293 logical-model tests passed. The isolated build of the production
adapter with the shared KV provider passed all 1,544 cases in
`right-full-join-sqlite.sqltest` and the ten selected full joins in
7.99 seconds. The installed series verified at tree
`5d862d83b7ecfb4e2a608bf684693d3e4e4bf070`.

| Installed adapter | Ten unchanged full joins | Automatic index and filter controls |
| --- | ---: | ---: |
| Shared KV model | 10 passed in 8.03 s | 13 passed |
| Masstree | 10 passed in 66.37 s | 13 passed |
| RocksDB | 10 passed in 75.10 s | 13 passed |

The 90-second limit applies per case. These focused reruns preserve the
historical discovery results. The [unmatched right join](cursor-seek-path.md)
with a non-deterministic predicate still has no equality key on its final
join and remains outside this optimization.
