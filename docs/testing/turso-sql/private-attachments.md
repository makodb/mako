# Registered Mako catalogs on private SQLite connections

Patch 0153 allows both `:memory:` and temporary main databases to attach a
registered Mako catalog. The first resolved name selects the backend for
the lifetime of the connection, including after DETACH. Registration can
happen after open. Dropping or replacing a registration affects future
lookups. Existing statements retain the original catalog through deferred
close. Unknown names cannot create local files. A registered main database
continues to use its configured list of attachments.

## Reproduce

Run `SQL_BUILD_DIR=/build bash ci/sql.sh dev private_attach` for the fast
in-memory backend. All five original cases failed before the change.
The expanded seven cases passed in 0.34 seconds after compilation. The
mock also checks rejection of a second independent backend. In the pinned
SQLite reference, opening either private main read-only allowed ATTACH of
an existing database, reported it read-only and returned SQLITE_READONLY
on UPDATE.

The native runner used `scripts/run_native_rust_tests.py` with package
`mako-sql-capi`, test `native`, features `test-hooks,masstree-engine` and
`MAKO_KV_HISTORY_ENGINE` set separately to `rocksdb` and `masstree`.
Eight tests passed in fresh processes on each engine. The restart case
updates two catalogs assigned to different participants, rolls back
changes to a savepoint, commits the remaining writes and rolls back a
second transaction containing DDL. It closes the handles and registrations,
reopens the embedded runtime and restarts its peer from disk. Both catalogs
retain the committed values. A separate test resolves an uncertain commit
using a diagnostic retained across close.

The wider checks passed 148 SQL and C API tests, four frontend unit tests,
257 logical storage tests with simulated I/O yields and strict Clippy on
the owned targets. The [manifest](private-attachments-logs.sha256) records
the guarded runs and reference probes. The patch reconstructs frontend
commit `d0ce46f425453c1ef6d36bcca6c05091c9b5d6fe` with tree
`2d4a5e7d2dce8e60026889a617845cf4f7c6a78f`.

This checkpoint covers plain names and a controlled restart. URI access
modes, shared-cache locking and crashes during commit require further tests.
