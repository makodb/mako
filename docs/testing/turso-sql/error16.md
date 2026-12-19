# UTF-16 callback errors and connection diagnostics

Patch 0173 adds `sqlite3_result_error16` and `sqlite3_errmsg16`. The
173-patch Turso series reconstructs tree
`701161556298a51b158ba10c4ce2e4d568071e85` at commit
`fd93bc8989bf0fb46662baf2f515444c33cc2862`.

A callback can supply an unaligned UTF-16 message. A byte-order mark
overrides native endianness. Negative lengths scan pairs of bytes up to
the first terminator or the connection's length limit. The binding
copies the input before returning to the caller and uses the same
conversion rules as the text setters. Each connection holds its own
aligned, terminated UTF-16 diagnostic.

SQLite checks the input length and the converted diagnostic at different
times. With a 32-byte limit, a 36-byte argument gives an empty error
message. A 32-byte argument that expands to 48 bytes in UTF-8 gives the
standard SQL error text. The fixture also covers embedded NULs, odd
byte counts, malformed surrogates, overwriting a result, a UNIQUE
constraint and extended error codes.

## Checks against SQLite 3.50.4

The old model library failed to link the new fixture. The first draft
matched all 15 callback cases but exposed a discrepancy in the built-in
diagnostics case. SQLite treats a null connection as an out-of-memory
failure during open. Both `sqlite3_errcode(NULL)` and
`sqlite3_extended_errcode(NULL)` now return `SQLITE_NOMEM`. The unchanged
fixture then matched all 64 observations, including step, reset, repeat
and finalize.

Run the focused comparison inside the prepared build container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures error16
```

The following totals include the related controls.

| Installed provider | Cases | SQLite observations matched |
| --- | ---: | ---: |
| Shared KV model | 160 | 5,440 |
| Masstree | 46 | 3,345 |
| RocksDB | 46 | 3,345 |

The wider draft selection passed 140 cases. The binding passed 23 unit
tests and the SQL components passed 156 tests. Strict Clippy, C11 and
C++17 signature checks and both native utility runs passed.
See the [symbol inventory](c-api-symbols.md) and
[artifact hashes](error16-logs.sha256). These checks cover the message
interfaces. Physical UTF-16 database encoding, `sqlite3_open16` and
injected failures of diagnostic allocation remain outside this result.
