# UTF-16 result values

Patch 0159 adds `sqlite3_column_text16`, `sqlite3_column_bytes16`,
`sqlite3_value_text16`, `sqlite3_value_text16le`, `sqlite3_value_text16be`
and `sqlite3_value_bytes16`. The frontend commit is
`bb8a63cf5a6935a728af0af2d2abcf3b4f1097ea`. The patched tree is
`dddd4a3280d4e5fa1a273da8e609821ee1962783`.

## Behavior checked against SQLite 3.50.4

Both column and protected value reads use aligned storage with a terminating
zero unit. Counts exclude the terminator and include embedded NULs.
The binding uses the collation decoder for malformed UTF-8 and retains
the converted representation for subsequent text or BLOB access.

A byte count by itself leaves a BLOB unchanged. Asking for UTF-16 text
converts it. A text result supplied by the application releases its original
buffer on conversion, even when that buffer had a terminator. Detached
copies own independent data. Conversion allocation failures return NULL or
zero, report `SQLITE_NOMEM` on the owning statement and allow reuse after
reset. An injected failure during duplication leaves the source usable.

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model including existing value and ownership tests | 50 | 22,859 |
| KV model collation registry and factory | 145 | 719 |
| RocksDB | 7 | 222 |
| Masstree | 7 | 222 |

The native selection covers columns, detached copies, callback arguments,
destructors, mixed BLOB and text reads and callback return values.
Use [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite wide-values` and the [native controller](../../../scripts/sql/run_capi_fixtures.py).
The collation selection uses `--specs scripts/sql/capi_collation_cases.json`.

The [manifest](wide-values-logs.sha256) retains the initial link failure
and the selection error from using the default fixture list for collations.
The dedicated list passed. Strict C11 and C++17 header checks, owned
Clippy, 153 SQL component tests, 23 standalone binding tests, four selected
provider and image tests, and the result and collation allocation tests
passed. Turso core passed 1,905 tests with nine existing ignores. The JSON
and Rust fixture lists agree on 1,080 standard modes. The selections
above leave the remaining modes and full compatibility open.
