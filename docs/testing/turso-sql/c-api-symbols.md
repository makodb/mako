# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares SQLite 3.50.4 with both native
libraries from the [BLOB checkpoint](blob-raw-text.md), frontend tree
`34e900f08fe52536ad58029c6c9ac5409ab10c06`.

SQLite's header declares 292 functions and three globals. The pinned shared
reference build exports 278 functions and all three globals. Each Mako engine
exports 119 functions, all present in the reference library. Thus 159 reference
functions and three public globals are missing. Mako also exports the private
`sqlite3_search_count` global. Both engines have identical symbol sets.
The frontend header declares 117 functions; existing `sqlite3_busy_handler` and
`sqlite3_column_int` exports still lack declarations there.

The earlier audit used a reference build with 270 functions. The current pinned
build adds six column-origin metadata exports and two R-tree callbacks.
This changes the inventory denominator. Mako gained `sqlite3_realloc` and
`sqlite3_realloc64`; sleep now has an implementation and the correct return type.

Nine exported functions still call the Rust aborting stub macro. They cover
backup, serialization/deserialization, run-time limits and tracing. The tool
flags 43 declaration differences after expanding typedefs. Many are opaque-pointer
or integer-typedef differences requiring review, not automatic binary ABI failures.
Serialization/deserialization and the trace callback still need corrections.
Non-stub exports also require behavioral qualification. Logical BLOB operations
now pass their scoped native checks on both engines; complete regression and
compatibility gates remain open.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) in the build
container with the pinned reference header/library, frontend header/source and
each built Mako library:

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sql-capi-native/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sql-capi-native/sqlite-oracle/libsqlite3.so \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/artifacts/sql-blob-reopen-native-capi-01/rocksdb-libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-blob-reopen-native-capi-01/masstree-libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

`/build/artifacts/sql-blob-reopen-capi-inventory-01/inventory.json` records this audit.
The earlier `sql-cursor-capi-inventory-01.json` and tool-control records remain
retained under `/build/logs`. Quoted TSV fields preserve empty final columns
without trailing whitespace. Symbol presence is not a compatibility pass.
