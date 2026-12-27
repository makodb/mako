# Schema names and attachment order

Patch 0161 adds `sqlite3_db_name` and aligns `PRAGMA database_list` with
SQLite's schema slots. The frontend commit is
`dc7b81ae1903d8d96d6171cc2b05d60f7f243b6e`. Replaying the series produced
tree `0ae6c73e7d75ad952d929283180f5628ea4d743b`.

The name API always reserves main and temp. The pragma omits temp until
the TEMP database opens. Catalog-owned strings preserve alias spelling
while SQL name lookup folds ASCII case. Detaching an earlier catalog
compacts the public slots. The internal IDs that identify SQL objects can
still be reused without moving a surviving catalog.

## Comparison with SQLite 3.50.4

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model | 82 | 581 |
| RocksDB | 17 | 227 |
| Masstree | 17 | 227 |

The four new cases cover reserved and out-of-range slots, mixed-case and
UTF-8 names, private and persistent storage, duplicate aliases, detach,
slot reuse and calls inside a SQL function. These cases account for 100
observations on each backend. The native selection also covers 13 attached
metadata histories. The model adds savepoint schema, failed schema retry,
attached trace and cross-database writer cases.

Use [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite database-names --suite attached-metadata` and the
[native controller](../../../scripts/sql/run_capi_fixtures.py). The
[manifest](database-names-logs.sha256) retains the initial missing-symbol
failure, the first model and RocksDB runs, and the repeated checks after
formatting and a local change to the pragma slot counter. The final
rustfmt comparison found no new formatting differences. Strict C11 and
C++17 declaration checks passed against both headers. The fixture lists
agree on 1,091 modes. Only the selections above ran at this checkpoint.

Turso core passed 1,905 tests with nine existing ignores. All 153 SQL
component tests, four provider and image checks, 23 standalone binding
tests and the UTF-16 allocation test passed. Strict lint checks passed
for the SQL components and binding.
