# Overlapping SQL writers after RETURNING

A connection can now start another write while the first statement still has
buffered RETURNING rows. COMMIT continues to return SQLITE_BUSY until those
statements close. The SQL engine retains the returned values even if the next
statement updates the same rows.

```sql
CREATE TABLE t(id INTEGER PRIMARY KEY, v UNIQUE);
INSERT INTO t VALUES(1,10),(2,20) RETURNING v;
UPDATE t SET v=v+1 RETURNING v;
```

Step each write once and leave both statements open. The first returns 10,
the second 11. Reset the second, then finish the first. Its remaining row
still contains 20. In autocommit mode a fresh reader sees both final values,
11 and 21, only after the last writer closes.

## Ownership

[Patch 0189](../../../dependencies/turso/0189-admit-writers-after-buffered-returning.patch)
marks the compiler's buffered DML scan. Before yielding its first row the
VM applies pending materialized view changes and stages index-method work
under the writer's own statement savepoint. It releases that mark and keeps
the statement in the count of writers blocking COMMIT. A later statement
can then use its own mark for ABORT. Older cleanup leaves the sibling's
pending view changes alone.

A full rollback invalidates the old generation. Each open SQL writer
leaves the retired count once, even when it had already released its mark
before rollback. The final writer can finish the shared implicit transaction
in either close order. Writable BLOB handles retain their own accounting.
The early release excludes Turso's native MVCC path. Mako continues to own
the distributed transaction and its durable decision.

[Patch 0188](../../../dependencies/turso/0188-share-borrowed-table-check.patch)
repairs an integration build regression from 0181. The borrowed CREATE TABLE
callback now requires Sync throughout the parser, the dialect interface and
Mako's adapter. A per-parse OnceLock retains the original typed error. The
existing cross-thread parser test and a new catalog callback test both pass.

## Tests and recovery

In the prepared container, run the short cases with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev buffered_writers_resolve
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures live-writer-admission
```

The production adapter over MemoryBackend runs both close orders and both
lost replies. A deferred foreign key violation causes the Abort path.
A second connection sees no uncommitted updates. The original transaction
ID resolves twice to the same outcome and the failed connection stays
unusable. Fresh table and index reads agree. The first test setup tried
rollback-journal mode and failed during seeding because the model lacks
reader exclusion. The passing model uses its default journal policy.
No exclusion request is silently accepted.

The distributed test uses rollback-journal mode with the base table on
owner 0 and the unique index on owner 1. It closes the older statement,
aborts a separate insert on a duplicate key, then finishes the newer writer.
After the coordinator installs Commit, the test verifies the index owner
is prepared and crashes it before delivery. It checks UnknownCommit and
the original ID, restarts the owner, resolves twice and checks both routes.
Index scans, table scans and integrity checks agree. A further update
survives another resolution of the original ID.

Use the configured native build environment and set MAKO_KV_HISTORY_ENGINE
to rocksdb or masstree. Each case requires a fresh process.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks,masstree-engine --test distributed \
  --case sql_buffered_writers_recover_after_index_owner_loses_commit_delivery \
  --case sql_buffered_writers_abort_after_index_owner_crashes_before_prepare \
  --case sql_interrupt_index_reader_and_returning_writer_across_owners \
  --case sql_prepared_index_participant_recovers_after_losing_commit_delivery \
  --case sql_restarted_processor_uses_recovered_routes_for_index_reads
```

## Losing the index owner before prepare

The [follow-up histories](buffered-recovery-logs.sha256) rerun the same
SQL with two failure schedules. The test pauses the transaction before
the first prepare or after durable Commit on owner 0. Both owners must
be registered. The first schedule requires no decision or local prepare
at the pause. The second requires a saved Commit and a prepared remote
index. Both report UnknownCommit when the index owner is lost.

| Failure point | Resolved decision | Recovered keys | Recovered values |
| --- | --- | --- | --- |
| Before first prepare | Abort | k001, k002 | 10, 20 |
| After local Commit | Commit | first, second | 11, 22 |

The coordinator and restarted peer each verify the exact keys and
values. The aborted insert's key is then reused in a later committed
update. Resolving the old ID again must leave this update intact. The
two schedules passed in fresh processes on both engines. Strict Clippy
passed on the distributed test target. These four runs extend the
original qualification below. They do not resolve the separate historical
local participant timeout.

## Qualification

The patch series reconstructs Turso tree
`cdd106876b13bc81ddcde86000100bd8a2bd81a4`. The native runs used the
matching draft and the updated Mako callback signature. The original
integration and adapter build errors are retained in `views-01` and
`rocksdb-02`. The [manifest](buffered-writers-logs.sha256) records the
commands, inputs, histories and output hashes under the
`sql-buffered-` prefix. The mainline fetch found `a265ba514` included.

| Check | Result |
| --- | --- |
| Turso core | 1,906 passed, 9 ignored |
| Parser and SQLite frontend | 50 parser tests, 3 frontend tests and 1 statement allocation test passed |
| Logical storage with I/O yields | 266 passed |
| Parser traits, writer and materialized view cases | 8 passed |
| Installed adapter and C API component tests | 157 passed |
| KV model SQL corpus, eight transaction and RETURNING files | 382 passed, 0 skipped |
| KV model public C API | 375 cases, 3,588 observations matched |
| RocksDB and Masstree public C API | 101 cases, 1,356 observations matched per engine |
| Distributed recovery and restart | 4 tests passed per engine |

Strict Clippy passed on the SQL components, KV model and distributed
test target with dependencies excluded from lint enforcement. The C
comparison includes all 24 admission cases and the positional terms
from patch 0186. The extra independent and out-of-order comparisons
are recorded separately in `negative-01`.

## Reference discrepancy

Of the 160 additional cases, 148 match SQLite 3.50.4. In 12 explicit
transactions an older statement closes out of order and a subsequent
INSERT OR ABORT fails on its second row. The pinned release retains the
first row from that failed insert. Mako discards it. The model matches
the recorded release and debug builds of
[upstream correction 793922f2568b80cc](window-callbacks.md#open-compatibility-work)
for all 184 cases and 304 observations including admission. The SQLite
pin is unchanged and the 12 failed comparisons remain in the evidence.
The [reader exclusion update](model-readers.md) now runs the lost reply
model histories with both WAL and rollback journals. Full compatibility
and broader recovery qualification remain open.
