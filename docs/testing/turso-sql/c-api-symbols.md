# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares pinned SQLite 3.50.4 with
production RocksDB and Masstree libraries from the
[keyword and pattern checkpoint](string-utilities.md). Patch 0171 adds
five functions.

| Surface | Functions | Globals |
| --- | ---: | ---: |
| SQLite header | 292 | 3 |
| Pinned SQLite shared library | 278 | 3 |
| Turso C header | 169 | 0 |
| Each Mako shared library | 169 | 1 |

Both engines export the same set. All 169 functions are in the reference
library. **109 reference functions and three globals are missing.** The one
extra global is the private `sqlite3_search_count`. The previously recorded
seven aborting macro stubs for backup and image transfer have been replaced.
The scan detects no remaining uses of that macro. It cannot establish that
every path through a function works.

Patch 0170 resolves the 36 differences that Clang previously found after
expanding typedefs. All 169 shared declarations now match on the tested
target. The [header checks](header-types.md) cover C11 and C++17 function
pointers and all 77 extended result codes. The count of missing symbols
is unchanged.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) in the build
container with the pinned reference header/library, frontend header/source and
each built Mako library:

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sqlite-oracle/libsqlite3.so \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/artifacts/sql-strings-rocksdb-01/libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-strings-masstree-01/libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

The latest report is
`/build/artifacts/sql-strings-inventory-01/inventory.json`.
The [connection controls manifest](connection-controls-logs.sha256)
identifies the production builds and audit. The [transaction state manifest](catalog-transaction-state-logs.sha256)
retains the previous checkpoint. The [database image manifest](deserialization-logs.sha256)
retains the earlier builds, audits and native utility tests. The
[earlier inventory manifest](c-api-inventory-logs.sha256) retains the previous
audits. The [collation tests](collations.md) cover the behavior of collation
callbacks separately from this declaration check.
