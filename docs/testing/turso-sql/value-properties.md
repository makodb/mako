# Value encoding and numeric affinity

Patch 0160 adds `sqlite3_value_encoding` and `sqlite3_value_numeric_type`.
The frontend commit is `37922a6cd6e99c188078d6998592e5e44401a2ba`.
Replaying the series produced tree `29f8ec01daeeb3e8c52e546624ad0b9a24854494`.

The binding reports a text value's current encoding without converting it.
Numeric conversion uses Turso's existing affinity routine. It consumes a
complete numeric string and invalidates its previous text representation
on success. Decimal and exponent forms remain floating point. The tests
compare the reported type, repeat the operation, and inspect the canonical
text and callback return type.

## Comparison with SQLite 3.50.4

| Selection | Cases | Matching observations |
| --- | ---: | ---: |
| KV model | 63 | 23,266 |
| RocksDB | 14 | 574 |
| Masstree | 14 | 574 |

The native selection combines `value-properties` (352 observations) with
[wide-values](wide-values.md) (222 observations). It covers 32 inputs
including integral boundaries, overflows, partial numeric strings, mixed
encodings, NULs and BLOBs. The model also covers metadata, raw text,
length limits, result ownership, copying, binding and storage.
Use [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite value-properties --suite wide-values` and the
[native controller](../../../scripts/sql/run_capi_fixtures.py).

The [manifest](value-properties-logs.sha256) retains both missing symbols
and the three failing model comparisons. SQLite retains a BLOB view
alongside a text representation. Both byte-count APIs then return the
current byte length. The first two comparisons exposed unwanted
transcoding of protected values. The third found a separate case for
columns converted from numeric values. The corrected binding tracks BLOB
views for both, including through duplication and reset.

The header and symbol checks passed for both functions. Strict C11 and
C++17 checks used both headers. The JSON and Rust fixture lists agree on
1,087 modes. Only the selections above ran here. A formatting check reported
existing module order differences. Comparing rustfmt output before and
after the patch found no new differences.

Turso core passed 1,905 tests with nine existing ignores. All 153 SQL
component tests, four provider and image checks, 23 standalone binding
tests and the UTF-16 allocation test passed. Strict lint checks passed
for the SQL components and binding.
