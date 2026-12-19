# Editing and repairing a logical catalog

Patch 0209 implements `SQLITE_DBCONFIG_WRITABLE_SCHEMA` and
`PRAGMA writable_schema` for Mako SQL. The default is off. This is a
per-connection setting. Use ordinary DDL for schema changes wherever
possible. Editing a catalog directly can make tables or indexes unusable.

## Behavior

The C API can enable the flag while defensive mode is active. SQL then
reports the enabled flag but rejects writes. A PRAGMA request to enable
it while defensive mode is active leaves the flag unchanged. Changing
the C setting expires prepared statements. The tests include preparing
a catalog update before enabling defensive mode, then trying to execute
it. Read-only and query-only checks still apply.

Direct catalog writes use the connection's existing SQL transaction.
They count toward `changes()` and a direct insertion updates
`last_insert_rowid()`. The tests insert and delete a view, rename a column
by editing stored SQL without changing the row layout, and compare
reads before and after commit, rollback and reopen.

`OFF` disables writes. `RESET` also forces a reload on the next catalog
access, including TEMP and attached databases. A repair may leave the
schema version unchanged. A failed lookup must retry if reloading installed
a new description even with the same version. In the test with RESET
followed by a read and rollback, SQLite retains the newly loaded column
name on that connection. The rollback restores the stored definition and
a new connection sees the original name.

A missing table definition, incomplete CREATE TABLE or SELECT in place
of the definition returns `SQLITE_CORRUPT` on the tested reload paths.
The application can enable writable schema, read the catalog, repair
the SQL and reset again. A model test verifies that a table cannot reuse
the catalog's own storage tree. Schema repair grants no direct SQL write
permission on Turso's private tables.

## Results

The reference is SQLite 3.50.4. All 16 cases failed on the preceding
build. The [evidence](writable-schema-logs.sha256) includes the original
failures, the intermediate failure on the first read after repair, the
provider build and the patched tree
`b58798af5705ab39c9ad39004f0a7194f94a1ba0`.

| Check | Result |
| --- | --- |
| Writable schema on mock, RocksDB and Masstree | 16 cases and 343 observations matched per backend |
| Mock with related C suites | 112 cases and 1,906 observations matched |
| Native with defensive mode | 26 cases and 550 observations matched per engine |
| Mako SQL and C API on the KV model | 164 passed |
| Turso logical storage | 284 passed |
| Turso core | 1,906 passed and nine ignored |
| Two-owner recovery | Six passed per engine |

Two new histories change the defaults in both catalogs, update rows
and index entries, and change both schema versions in one transaction.
They crash the remote owner before prepare or after the durable commit
decision. Recovery resolves the original transaction ID. Both processes
check the stored definitions, cookies, full scans, indexed reads and
integrity. Subsequent inserts check the recovered defaults. The previous
four histories cover ordinary catalog DDL and journal changes.

## Reproduction

Run in the build container with the installed frontend and pinned oracle.
The recorded native runs used one build with both engines enabled.

```sh
export SQL_BUILD_DIR=/build
bash ci/sql.sh dev
bash ci/sql.sh dev-c-fixtures writable-schema defensive trusted-schema \
  object-config foreign-config savepoint-schema failed-schema-retry attached-metadata alter-dqs
for engine in rocksdb masstree
do
  export MAKO_KV_HISTORY_ENGINE="$engine"
  bash ci/sql.sh native-c-fixtures --suite defensive --suite writable-schema
  python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine --test distributed \
    --case attached_recovery::sql_attached_writable_schema_before_prepare_restores_catalogs_and_rows \
    --case attached_recovery::sql_attached_writable_schema_after_commit_recovers_defaults_and_rows
done
```

## Limits

A separate reopen probe found three remaining differences when the
table name, owner or SQL text disagreed with the other catalog fields.
SQLite reports corruption even though the definition parses. The
original tests also leave arbitrary malformed index definitions,
physical file corruption and conversion of incompatible row layouts
unqualified. The new setting is specific to logical storage.
