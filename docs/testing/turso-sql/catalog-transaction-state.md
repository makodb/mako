# Catalog transaction state

Patch 0162 adds `sqlite3_txn_state` and the three SQLite transaction
constants. The frontend commit is `39e5e2db2d856b1cb9b1dc6ca77b416d9beaff51`.
The series reconstructs tree `e297f6209c9a7a2ac8f5f5d411d6e8f0ca16c25e`.

The logical `Catalog` contract now requires `transaction_state`. Mako checks
each catalog's writer flag and captured KV view under the session lock.
The frontend uses existing pager locks for private attachments and TEMP.
A null schema returns the highest state across the connection. Unknown
names return -1. A deferred transaction can have autocommit disabled
while all of its catalogs still report `SQLITE_TXN_NONE`.

## Comparison with SQLite 3.50.4

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model | 90 | 629 |
| RocksDB | 12 | 148 |
| Masstree | 12 | 148 |

Eight new cases compare autocommit, the aggregate state, main, TEMP, a
persistent attachment and a private attachment at 48 points. They include
overlapping reads, a cursor held across COMMIT, a failed UNIQUE constraint,
savepoint rollback, RETURNING and both reserved writer modes. The
[database name selection](database-names.md) supplies the other cases.

Run [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite transaction-state --suite database-names` and the
[native controller](../../../scripts/sql/run_capi_fixtures.py). The
[manifest](catalog-transaction-state-logs.sha256) records the initial link
failure, the SQLite reference traces, the guarded model and native runs
and the C symbol inventory. Strict C11 and C++17 declarations passed
with both headers. The two fixture lists agree on 1,099 modes. Only
the selections above ran at this checkpoint.

The separate Turso model passed 20 tests. In the new two-connection test
a state query inside BEGIN leaves a later peer insert visible to the
first read. The 153 SQL component tests, 23 standalone binding tests
and strict lint checks for the SQL components and binding also passed.
