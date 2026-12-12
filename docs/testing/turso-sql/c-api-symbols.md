# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares SQLite 3.50.4 with both native
libraries from the [synchronous checkpoint](synchronous.md), integrated frontend
tree `c541a2b411f03dfa6946a0368e3029d71684fb95`.

SQLite's header declares 292 functions and three globals. The pinned shared
reference build exports 278 functions and all three globals. Each Mako engine
exports 126 functions, all present in the reference library. Thus 152 reference
functions and three public globals are missing. Mako also exports the private
`sqlite3_search_count` global. Both engines have identical symbol sets.
The frontend header declares 125 functions; `sqlite3_busy_handler` remains exported
without a declaration there.

Seven exported functions still call the Rust aborting stub macro. They are the
five backup functions, serialization and deserialization. The tool flags 41
declaration differences after expanding typedefs. Many concern opaque pointers
or integer typedefs and need review before judging binary ABI compatibility.
The earlier BLOB inventory remains retained. Limits and tracing now have
implementations with scoped qualification; their symbol presence alone does
not establish complete behavioral coverage.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) in the build
container with the pinned reference header/library, frontend header/source and
each built Mako library:

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sql-capi-native/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sql-capi-native/sqlite-oracle/libsqlite3.so \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/artifacts/sql-synchronous-native-focused-01/rocksdb-libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-synchronous-native-focused-01/masstree-libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

`/build/artifacts/sql-synchronous-capi-inventory-01/inventory.json` records this audit.
`sql-synchronous-capi-inventory-01.json` binds both libraries to the completed
native qualification. Its [manifest](c-api-inventory-logs.sha256) records the
immutable evidence hashes.
The earlier `sql-cursor-capi-inventory-01.json` and tool-control records remain
retained under `/build/logs`. Quoted TSV fields preserve empty final columns
without trailing whitespace. Symbol presence is not a compatibility pass.
