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

## Catalog names and definitions

Patch 0210 checks names and owners against stored definitions when a
logical SQLite catalog loads. The comparisons cover tables, views,
triggers and explicit indexes, including names that differ only in ASCII
case. Twelve inconsistent definitions now report `SQLITE_CORRUPT`.
Four case-only edits remain valid. Four additional tests replace a view,
trigger or index definition with a SELECT or truncate a CREATE INDEX.
The old index loader aborted on the SELECT and blocked repair of the
truncated definition. Both errors now allow a connection to enable
writable schema, restore the definition, reset and verify the data.

The [recorded results](catalog-names-logs.sha256) cover patched tree
`31ac052187fb2a1d0a2e839ddc33da6ebe5a071a`. The 36 writable-schema
cases include the 16 above and 20 new cases. All 643 observations
match SQLite 3.50.4 on the KV model and both engines. These cases are
included in the C totals below. The C programs compare the same calls
against a reference SQLite library. They do not run SQLite's own test
suite.

| Check | Result |
| --- | --- |
| KV model, 11 C suites | 194 cases and 2,923 observations matched |
| Defensive mode and writable schema on each native engine | 46 cases and 850 observations matched |
| Mako SQL and C API on the KV model | 164 passed |
| Turso logical storage | 285 passed |
| Turso core | 1,906 passed and nine ignored |
| Two-owner recovery on each native engine | Six passed |

To repeat the 11-suite comparison, add `legacy-alter metadata-histories`
to the `dev-c-fixtures` command above. The Rust rollback test also
checks indexed reads after undoing invalid catalog edits.

## Limits

A separate seven-case probe against the patched KV model found four
remaining differences. Replacing explicit index SQL with NULL, naming
a missing owner table or referring to a missing column can block repair.
The last case also returns a generic SQL error instead of corruption.
An incomplete CREATE VIEW remains tolerated on reload. These probes are
outside the passing suites. Physical file corruption and conversion of
incompatible row layouts remain unqualified. The setting is specific
to logical storage.
