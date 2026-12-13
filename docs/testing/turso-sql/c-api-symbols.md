# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares SQLite 3.50.4 with both native
libraries from the [UTF-16 qualification](text16.md). Their frontend
source is the maintained 123-patch tree
`aa1036249a0b68b301f0ae9654fb4fdc9c558b56`.

SQLite's header declares 292 functions and three globals. The pinned shared
reference build exports 278 functions and all three globals. Each Mako engine
exports 134 functions, all present in the reference library. Thus 144 reference
functions and three public globals are missing. Mako also exports the private
`sqlite3_search_count` global. Both engines have identical symbol sets.
The frontend header declares all 134 exported functions. Patch 0120 supplies
the existing busy-handler declaration; patch 0121 adds both zero-BLOB bindings
and patch 0122 adds 64-bit text bindings and results. Patch 0123 adds the four
signed-length UTF-16 input APIs.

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
  --library rocksdb=/build/artifacts/sql-text16-native-01/rocksdb-libmako_sql_capi.so \
  --library masstree=/build/artifacts/sql-text16-native-01/masstree-libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool verifies the reference version and
source ID, then records Clang declarations, symbol dumps, input hashes and a TSV.
It separates functions and globals, and declarations and exports. Optional APIs
absent from a particular reference build remain visible in the header inventory.

`/build/artifacts/sql-text16-capi-inventory-01/inventory.json` records the
current audit. `sql-text16-native-01.json` binds both captured libraries to
their completed native qualification. The integration record verifies their
frontend and provider source identities. The [manifest](c-api-inventory-logs.sha256)
records these immutable evidence hashes.

The preceding busy-handler audit remains retained. Its strict C/C++ consumers
pass six link/run pairs across SQLite, RocksDB and Masstree. The original wrapper
used plural count keys instead of the inventory's singular keys; the correction
verifies the actual schema and captured results without rerunning them. Earlier
synchronous and cursor inventories and tool controls also remain retained.
Quoted TSV fields preserve empty final columns without trailing whitespace.
Symbol presence is not a compatibility pass.

This native inventory predates the maintained collation changes. The
[collation implementation and comparisons](collations.md) now cover encoding
selection, callback lifetime, schema/index registrations and the four creation
and factory APIs. Their model and standalone qualification is separate from
this native symbol inventory. Refresh the inventory after the next native
integration checkpoint; do not infer native qualification from these exports.
