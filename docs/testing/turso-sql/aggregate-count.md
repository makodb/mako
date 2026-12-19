# Counting aggregate callbacks

Patch 0174 implements the legacy `sqlite3_aggregate_count` API for
application aggregates and window functions. The 174-patch series
reconstructs commit `88bdd7e0dc09b0680e0b8b0ec36f8a3d11b19dd4`,
tree `b4646b8636a0de5145af24f70200f0336ed91be5`.

SQLite 3.50.4 counts each call to `xStep` and `xInverse` before
invoking it. This matters for a window over five rows with one preceding
row. The values observed in `xValue` are 1, 2, 4, 6 and 8. The last
three rows each remove a row and add another. The count survives errors
through the final cleanup callback. An empty aggregate sees zero.

The counter belongs to each accumulator and advances independently of
`sqlite3_aggregate_context` allocation. Reading it does not allocate
storage or change whether aborted execution needs cleanup.

## Verification

The original library could not link the consumer. The new consumer
compares the return codes, rows and callback traces before and after
reset against pinned SQLite. Fourteen cases cover groups, partitions,
parallel aggregates, DISTINCT, FILTER, null inputs, zero arguments,
delayed or absent allocation, step and inverse failures, and reset
before the end of a sliding window.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures aggregate-count
```

| Installed provider including related controls | Cases | Matched observations |
| --- | ---: | ---: |
| KV model | 52 | 1,088 |
| Masstree | 28 | 704 |
| RocksDB | 28 | 704 |

The draft also matched 21,102 observations in 45 window and ownership
cases. All 23 binding tests and 156 SQL component tests passed, along
with strict owned Clippy, C11 and C++17 signature checks, and 33 utility
checks per native library. The tests do not exercise signed counter
overflow. The implementation uses wrapping arithmetic at the C int width.

The [manifest](aggregate-count-logs.sha256) retains the baseline,
reference and provider outputs, native histories and [symbol audit](c-api-symbols.md).
