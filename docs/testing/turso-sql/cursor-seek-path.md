# Reusing a logical tree path during cursor seeks

The production cursor previously fetched the metadata and every node from
the root down on each step. The first [focused join follow-up](corpus-filters.md)
recorded a query timeout with the generated no-rowid-alias database.

## Invariants

`mako_sql_storage::SeekPath` holds one tree's metadata and at most one
decoded node per level. A different child discards the previous suffix.
Both search modes share comparison, prefix, bounds, cycle and depth checks.
Out-of-line keys and selected payloads still come from the provider.

The SQL cursor owns the path. It can reuse it only with the same catalog
alias and generations in an untouched active attempt. It calls the same
[provider validation](cursor-record-reuse.md) as a positioned record.
A negative answer forces fresh reads. An error stops the operation. A
failed seek drops the path, and retained readers and private writers
continue to use ordinary searches. There is no cross-cursor sharing or
change to the storage format.

## Evidence

Both new SQL tests failed before this change. The test provider can now
count KV gets, decline reuse or fail validation. The 256-row table scan
used 1,290 gets before and 303 after with validation enabled. With
validation declined it used 2,570. A descending index scan used 299
gets with validation and 3,850 without. These counts exclude validation
calls. Injecting an authority error during a constant-projection scan
stopped the next step before another get.

The container ran 93 storage tests, 12 KV model tests and 67 SQL adapter
tests. The initial adapter command omitted the SQLite oracle path and
failed two backup tests. Setting `MAKO_SQLITE_ORACLE` to the pinned CLI
resolved both. Strict Clippy passed for the storage package and the
adapter library and model target. Both engines passed the four selected
distributed tests for split index scans, owner loss, restart and a
retained cursor during migration.

| Grouped selection | KV model | Masstree | RocksDB |
| --- | --- | --- | --- |
| Two left joins in two rowid configurations | 4 passed | 4 passed | 4 passed |
| Unmatched right join in both configurations | 2 passed | 2 timeouts | 2 timeouts |

The six-case model run took 58.23 seconds. On the default database, the
second left join took 18.59 seconds on Masstree and 23.51 seconds on
RocksDB. Before path reuse the same query took 48.27 and 64.10 seconds.
Each timing is one observation on a shared host. The two native runs
used the grouped command under a 30-minute job guard. The per-query
limit stayed at 90 seconds. Fixture import runs outside that limit.

A separate model batch passed 42 of 50 cases. Six automatic checkpoint
threshold cases and two post-`VACUUM` planner cases failed. A 24-row
reduction changed the control query's plan. A 256-row reduction kept
the control and reproduced both incorrect index choices in 5.14 seconds.
The original 2,000-row cases remain the qualification target.

The [artifact manifest](cursor-seek-path-logs.sha256) identifies the
commands, source captures, binaries, histories and both reductions.
Results are specific to this selection.
