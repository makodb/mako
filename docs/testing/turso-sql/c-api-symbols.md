# C API declarations and exports

The [symbol inventory](c-api-symbols.tsv) compares SQLite 3.50.4 with the native
libraries from the [window checkpoint](window-callbacks.md). The current frontend
still has those C declarations and implementations. The prepared `sqlite3_sleep`
patch has not been integrated into this snapshot.

SQLite's header declares 292 functions and three globals. Its reference library
exports 270 of those functions and all three globals. Each Mako engine exports
116 functions, including 115 of the reference library's functions. Thus 155
reference functions and all three public globals are missing. Mako also exports
the private `sqlite3_search_count` global; that is not a public compatibility API.
The two engines have identical symbol sets.

Ten exported functions still call the Rust aborting stub macro. These cover
backup, serialization/deserialization, run-time limits, tracing and sleep.
Non-stub exports still need behavioral tests. Symbol presence alone does not
establish compatibility, and optional APIs absent from the reference build
remain visible in the header inventory.

The tool flags 47 declaration differences after expanding typedefs. Many are
opaque-pointer or integer-typedef differences that need review rather than an
automatic binary ABI failure. Some require corrections alongside implementation:
`sqlite3_sleep` has the wrong return type, serialization/deserialization have
different argument lists, and the trace callback has the wrong return type.
The [SQLite trace contract](https://www.sqlite.org/c3ref/trace_v2.html) specifies
an integer callback result, even though SQLite currently ignores its value.

Run [inventory_capi.py](../../../scripts/sql/inventory_capi.py) inside the build
container with the pinned reference header/library, frontend header/source, and
each built Mako shared library. For example, supply the actual qualified
library paths in place of the paths below:

```sh
python3 scripts/sql/inventory_capi.py \
  --sqlite-header /build/sql-capi-native/sqlite-oracle/sqlite3.h \
  --sqlite-library /build/sql-capi-reference/libsqlite3.so.0 \
  --frontend-header build_sql/turso/bindings/c/include/sqlite3.h \
  --frontend-source build_sql/turso/bindings/c/src/lib.rs \
  --library rocksdb=/build/rocksdb/libmako_sql_capi.so \
  --library masstree=/build/masstree/libmako_sql_capi.so \
  --output /build/new-capi-inventory
```

The output directory must be new. The tool checks the reference header's version
and source ID against the repository pin, then retains Clang declarations,
dynamic symbol dumps, input hashes and a TSV. It reports gaps without treating
an inventory run as a compatibility test. Header APIs and library exports are
separate columns, and functions and globals are counted separately.

`/build/logs/sql-cursor-capi-inventory-01.json` records the corrected native
audit. `/build/logs/sql-cursor-capi-inventory-tool-01.json` checks the repository
tool against that audit. All 296 symbol names, prototypes, stub flags and
summary counts match. Earlier drafts are retained; the corrected audit separates
three reference globals from function counts and removes a whitespace-only
declaration difference. Full C API qualification remains open.

The TSV uses quoted fields and LF line endings so empty final columns remain
valid without trailing whitespace. `sql-cursor-capi-inventory-tool-02.json`
confirms that this formatting change preserves all 296 rows and summary counts.
