# SQLite database images

Patch 0150 implements the six-argument `sqlite3_deserialize` ABI for main
and attached databases. Each connection uses a private in-memory pager for
the selected image. The operation leaves all persistent records in Mako,
including the previous contents of the replaced catalog. It keeps TEMP,
application functions, connection settings and prepared statement bindings.
Patch 0151 adds the missing primary SQLite result codes to the C header.

Borrowed storage remains with the caller. FREEONCLOSE transfers ownership,
RESIZEABLE allows SQLite allocator growth and READONLY blocks writes.
NOCOPY exposes the current image pointer. An ordinary serialization copies
the bytes. The pager prepares an entire committed image and reserves capacity
before a mixed transaction can publish durable Mako writes. The fixed-buffer
test forces SQLITE_FULL on COMMIT and checks the unchanged durable row through
a second connection. It then verifies a successful mixed commit with a
savepoint rollback. Pinned SQLite reopens the resulting bytes and checks
the index and database integrity.

## Reproduction and results

Inside the build container, use `SQL_BUILD_DIR=/build bash ci/sql.sh dev deserialization::`
with the installed frontend and pinned SQLite oracle. The 11 tests in
`sql/mako-sql-capi/tests/support/deserialize_model.rs` passed in 1.43 seconds
after compilation. The production Mako adapter uses the test-only memory
backend in this command. The full component run passed 137 SQL and C API
tests and strict lint for owned SQL, C API and KV targets. The Turso workspace
also passed three buffer tests and one provider lifetime test.

Four shared cases ran in fresh processes on each engine with two real Mako
participants. They cover main replacement with an open peer, attached rollback,
fixed capacity failure during mixed commit, and replacing a registered
attachment before detaching and reopening its original catalog. The command
uses `scripts/run_native_rust_tests.py` with the SQL workspace manifest,
package `mako-sql-capi`, test `native`, and features `test-hooks` for RocksDB
or `test-hooks,masstree-engine` for Masstree. The two successful runs took
76.83 and 34.37 seconds including compilation. They cover normal execution
and do not exercise crash recovery.

The strict C11 and C++17 consumer ran against pinned SQLite and both
production libraries. The regular `scripts/sql/check_capi_utilities.py`
command now builds the [image fixture](../../../sql/mako-sql-capi/tests/c_deserialize.c)
with both public headers, checks declarations in both languages, and runs
the C program against each library. Both engine runs passed, including
the existing allocation and sleep cases. The [export inventory](c-api-symbols.md)
records the outstanding C API work.

## Retained diagnostics

The [manifest](deserialization-logs.sha256) identifies the command reports,
probes and logs, including unsuccessful attempts. Two early SQLite probes
exited with signal 11. The revised probe recorded 19 scenarios and excluded
the active target reader case. The implementation explicitly rejects active
target reads and outstanding backups with SQLITE_BUSY. Those admission checks
are safety tests rather than successful reference comparisons.

Initial failures included a binding error, the aborting stub, incomplete
replacement, a pager reference compile error, missing filename metadata,
a leaked shared memory name and a logical attachment absent from pager
cleanup. The first combined command used invalid Cargo filter placement.
The corrected component run passed. An initial Masstree executable lacked
the engine feature and failed during startup. Its retained directory is
`/tmp/mako-kv-history-2421204-1797634159695559346` inside the container.
The corrected build used fresh histories. The first C program could not
compile against the frontend header without SQLITE_READONLY. The primary
code additions resolve that failure.

The mainline merge included `a265ba514ee41fbb06e44e810f2631162b1a0ab1`.
The maintained 151-patch series reconstructs frontend commit
`cc48853060b273fc3342a686f3cdd22cc6436940`, tree
`f2af893979521c2024b6531930f08305c1f4960e`.

## Remaining limits

Replacing main while a persistent Mako catalog remains attached is rejected.
Active transactions, savepoint admission, unrelated backups, malformed input,
native MVCC, memory exhaustion and crash behavior need further qualification.
Image commits currently copy the entire database. The public API continues
to require callers to supply valid buffers with the correct allocator and
lifetime. This checkpoint does not establish full SQLite compatibility.
