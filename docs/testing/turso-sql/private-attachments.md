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

This checkpoint covers plain names and a controlled restart.

## URI access modes

Patch 0154 reuses the open-name parser when a connection opened with
`SQLITE_OPEN_URI` attaches a database. For example, a registered database
called `orders` can be attached with `ATTACH 'file:orders?mode=ro' AS history`.
The alias is `history` and `sqlite3_db_filename` reports `orders`. Private
attachments report an empty filename.

The pinned SQLite probes distinguished the original flags from the main URI's
mode. With read-write and create access, opening main with `mode=ro` can still
allow a writable attachment. Read-only flags deny `mode=rw`. Read-write flags
without create deny `mode=rwc`. A private `mode=memory` attachment can be
writable even when ordinary persistent attachments are read-only.

The adapter stores access per catalog and restores it when enumerating
participants for BEGIN IMMEDIATE and transaction completion. A configured
catalog still requires an allowed name after URI decoding. On a private
connection, resolution uses the registry. Without the URI flag a literal
`file:` name cannot select a registered name by decoding the path. Mako
rejects unknown names even if SQLite could create a file.

Run `SQL_BUILD_DIR=/build bash ci/sql.sh dev attach_uri` to exercise the three
shared cases. They failed before the change. The expanded tests passed in
0.12 seconds on the KV mock after compilation. The first native compile and
Clippy exposed an obsolete call in the test-only attachment helper. The
original provider method remains available, with a separate entry point for
read-only requests. The frontend also rejects a writable schema returned for
a read-only request.

On the final revision, 151 component tests, four frontend unit tests,
257 logical storage tests with simulated yields and strict Clippy on owned
targets passed. Both engines passed 11 C API cases and 13 adapter cases
from `attachment_probe` and `schema_lookup`. The first Masstree adapter run
failed at RPC listener startup while another native suite ran. The isolated
run used fresh processes and directories. For concurrent native suites,
set disjoint `MAKO_KV_HISTORY_PORT_START` ranges at least 1,000 ports apart.

The [URI manifest](attachment-uri-logs.sha256) includes the reference probes,
original failures and checks on the final implementation. The maintained
frontend reconstructs commit `2663bebbf493b89534875e86dbbc6cd77fde3782` with
tree `03df998580077e774df36d8356f07350beea7198`.

Named shared memory across ATTACH and open, table-level shared-cache locks,
non-UTF-8 attachment names and custom VFS handling remain open.
