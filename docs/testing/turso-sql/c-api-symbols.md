# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares pinned SQLite 3.50.4 with
production RocksDB and Masstree libraries from the [connection controls
checkpoint](connection-controls.md). Patch 0169 adds three functions.

| Surface | Functions | Globals |
| --- | ---: | ---: |
| SQLite header | 292 | 3 |
| Pinned SQLite shared library | 278 | 3 |
| Turso C header | 164 | 0 |
| Each Mako shared library | 164 | 1 |

Both engines export the same set. All 164 functions are in the reference
library. **114 reference functions and three globals are missing.** The one
extra global is the private `sqlite3_search_count`. The previously recorded
seven aborting macro stubs for backup and image transfer have been replaced.
The scan detects no remaining uses of that macro. It cannot establish that
every path through a function works.

Clang reports 36 differences after expanding typedefs. For example,
`sqlite3_deserialize` has the same written prototype but the headers use
different underlying 64-bit integer types on this target. The rowid setter has the
same typedef difference. Strict C11 and C++17 declaration checks pass
with both headers. The C utility tests
also use both headers with each library. The remaining declarations need
individual review, including opaque pointers and callback types.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) in the build
container with the pinned reference header/library, frontend header/source and
each built Mako library:

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sqlite-oracle/libsqlite3.so \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/artifacts/sql-controls-rocksdb-01/libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-controls-masstree-01/libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

The latest report is
`/build/artifacts/sql-controls-inventory-01/inventory.json`.
The [connection controls manifest](connection-controls-logs.sha256)
identifies the production builds and audit. The [transaction state manifest](catalog-transaction-state-logs.sha256)
retains the previous checkpoint. The [database image manifest](deserialization-logs.sha256)
retains the earlier builds, audits and native utility tests. The
[earlier inventory manifest](c-api-inventory-logs.sha256) retains the previous
audits. The [collation tests](collations.md) cover the behavior of collation
callbacks separately from this declaration check.
