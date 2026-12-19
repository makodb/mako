# Rollback-journal readers on MemoryBackend

The production SQL adapter can now test rollback-journal reader exclusion
without a Mako node. In the prepared build container, run

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev rollback_catalog_reader_exclusion
SQL_BUILD_DIR=/build bash ci/sql.sh dev buffered_writers_resolve
```

The first command took 0.5 seconds in the warm run. Cargo reported 0.37
seconds for the build and 0.03 seconds for the test. The same command
took 25.2 seconds when it waited on another Cargo process using the same
build directory. Keep lint and full component checks out of the edit loop.
A separate focused run of four SQL cases took 0.13 seconds in the test
binary after a 3.17 second build. These are local measurements.

## What the mock checks

The test provider uses Mako's reader exclusion registry under the same
mutex as writer reservations and snapshot capture. A Reserved writer
requests exclusion for its own catalog alias. Pending exclusion blocks
new overlapping readers. Existing readers can finish. Disjoint catalog
prefixes remain available. The original transaction's base capture and
the exact inherited completed source are exempt. A sibling alias counts
as a separate reader.

A shared pin keeps each reader registered through the last exported
view. The registry receives the original identity on retries. A direct
commit while the gate is still pending aborts without publishing any
private writes. The final decision releases the gate even if the caller
loses the reply. Short metadata reads keep their separate KV contract.

The model still uses whole-image snapshots and a store-wide write version.
It reports unsupported operations for generic reader exclusion, idle
connection exclusion, historical reads, independent completed-reader
upgrades and checkpoints. It does not simulate routing, persistence or
network failures. Native restart and recovery tests remain required.

## Comparison

The [shared SQL history](../../../sql/mako-sql/tests/support/reader_exclusion.rs)
runs unchanged on the model, RocksDB and Masstree. It covers a SELECT that
survives COMMIT, a writer that retries once the SELECT finishes, rollback
of a pending outer savepoint and an exclusive writer inheriting its own
completed reader. Both engines also passed two existing rollback histories.

The corpus runner now imports a DELETE-mode SQLite database, retains the
journal mode, rolls back an exclusive transaction, commits a second write
and verifies that a fresh import still sees the original rows. The test
checks the source bytes and absence of a WAL. The original expectation of
an unsupported contract failed when import succeeded. Its failure remains
in `sql-memreader-import-01`. Corrupt and WITHOUT ROWID fixture imports
still exercise error paths.

| Check | Result |
| --- | --- |
| Shared KV model | 18 passed |
| SQL and C API components | 159 passed |
| Corpus runner with model features | 9 passed |
| Transaction and RETURNING corpus | 382 passed, 0 skipped |
| Model C comparisons | 40 cases, 765 observations matched |
| Native SQL histories | 3 passed per engine |

Strict owned Clippy passed for the KV model, SQL and C API components,
model corpus runner and native SQL test target. The C harness still rejects
a missing checkpoint contract, even when the SQL output matches SQLite.
The [manifest](model-readers-logs.sha256) records commands, source hashes,
timings, test logs and fixture outputs under the `sql-memreader-` prefix.
