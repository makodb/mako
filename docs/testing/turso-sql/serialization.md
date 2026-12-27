# SQLite serialization development

The serialization implementation follows the public four-argument `sqlite3_serialize`
ABI. It exports the selected connection view, including private writes, into
an owned SQLite file image. Mako remains the authoritative transactional store;
the native pager builds only the disposable output image.

`mako-sql-storage::RecordStream` visits stored table and index records without
comparisons. The adapter checks its transaction stamp between records. The
frontend allocates output roots, preserves stored record order and schema rowids,
remaps schema root addresses, and rebuilds auto-vacuum pointer maps. Application
collations, functions, generated expressions and triggers are not reevaluated
while copying records. The schema and records share one active source reader.

The reader uses SQLite's `PRAGMA "schema".page_count` helper. A previous COUNT
query invoked an application override. The regression fails before the change
and passes after it. The helper has a C statement handle for STMT, ROW and
PROFILE callbacks. A separate native-memory regression exposed zero-byte
serialization of an empty database; the implementation now initializes its header page
through a short write transaction.

Nine shared API tests run over the production adapter and `MemoryBackend`.
They cover private changes, rowids, WITHOUT ROWID tables, large records, custom
collations, overridden functions, metadata, incremental auto-vacuum, TEMP,
empty catalogs, trace callbacks, attachments, readonly handles, flags and error
state. Pinned SQLite opens the output and checks its contents and integrity,
including the physical ordering of a custom-collation index. The oracle checks
its library source identity before reading the image. The same tests are wired
into the native Mako runner for integration qualification.

Development evidence is under `build_sql/cold-artifacts/sql-serialize-*` and
`/build/logs/sql-serialize-*.json`. The nine-case mock run passed in 1.23 seconds,
excluding compilation. The initial API stub aborted; later failing runs caught
callback invocation, pointer-map/auto-vacuum handling and empty native images.
The authorization test failed at callback registration, before serialization:
`sqlite3_set_authorizer` remains explicitly unsupported. That failure does not
prove a serialization authorization regression.

Patch 0141 contains this implementation. It does not close
the backup/serialization API family. `sqlite3_deserialize` and the five backup
functions remain stubs. NOCOPY returns NULL with the image size but currently
builds a temporary image to determine that size; allocation behavior needs more
work. Empty native-image trace resets, allocation failures, callback reentry,
async failures, native MVCC and remaining database encodings need qualification.
The standalone frontend logical model has not implemented the new optional raw
record stream. Full SQLite compatibility remains open.

The integration checkpoint passes 45 SQL adapter model cases, 15 C API model
cases, 77 storage integration tests, two storage unit tests, 257 frontend logical
tests and 1,905 core tests, with nine existing core ignores. Strict owned-code
lint passes for the model and native targets. Eight fresh histories pass across
RocksDB and Masstree, using the same private-write, custom-index, auto-vacuum
and attached/readonly test bodies as the mock. The corrected C declaration
passes a function-pointer type check that fails against the old header.

The frontend run's source guard reported a change to `sql/README.md` while tests
ran. A separate hash review proves that only the development-command prose
changed; every captured executable source and manifest stayed identical. The
original guard result and the rejected first integration attempt are preserved.
No tests were rerun to cover that documentation edit.

[The evidence hashes](serialization-logs.sha256) identify the retained test logs,
reference observations, source review and source snapshot.
