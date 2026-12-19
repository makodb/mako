# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares pinned SQLite 3.50.4 with
production RocksDB and Masstree libraries from the
[error position checkpoint](error-offset.md). Patch 0179 adds `sqlite3_error_offset`.

| Surface | Functions | Globals |
| --- | ---: | ---: |
| SQLite header | 292 | 3 |
| Pinned SQLite shared library | 278 | 3 |
| Turso C header | 192 | 0 |
| Each Mako shared library | 192 | 1 |

Both engines export the same set. All 192 functions are in the reference
library. **86 reference functions and three globals are missing.** The one
extra global is the private `sqlite3_search_count`. The previously recorded
seven aborting macro stubs for backup and image transfer have been replaced.
The scan detects no remaining uses of that macro. It cannot establish that
every path through a function works.

Patch 0170 resolves the 36 differences that Clang previously found after
expanding typedefs. All 192 shared declarations now match on the tested
target. The [header checks](header-types.md) cover C11 and C++17 function
pointers and all 77 extended result codes.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) in the build
container with the pinned reference header/library, frontend header/source and
each built Mako library.

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sqlite-oracle/libsqlite3.so \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/artifacts/sql-erroffset-rocksdb-01/libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-erroffset-masstree-01/libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

The latest report is
`/build/artifacts/sql-erroffset-inventory-01/inventory.json`.
The [error position manifest](error-offset-logs.sha256) identifies
these builds and the audit. The [legacy preparation manifest](legacy-prepare-logs.sha256)
records the previous checkpoint. The [dynamic string manifest](string-builder-logs.sha256)
records the prior inventory. The [statement explain manifest](stmt-explain-logs.sha256)
retains the previous results. The [transaction state manifest](catalog-transaction-state-logs.sha256)
retains the previous checkpoint. The [database image manifest](deserialization-logs.sha256)
retains the earlier builds, audits and native utility tests. The
[earlier inventory manifest](c-api-inventory-logs.sha256) retains the previous
audits. The [collation tests](collations.md) cover the behavior of collation
callbacks separately from this declaration check.
