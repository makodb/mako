# Defensive mode on Mako SQL connections

Patch 0207 adds `SQLITE_DBCONFIG_DEFENSIVE`. Each new connection starts
with the setting off. A positive argument enables it, zero disables it
and a negative argument reads the current value. The output pointer is
optional. Changing the setting expires previously prepared statements.
Setting the same value again leaves them valid.

## What changes

- `PRAGMA schema_version=N` still requests a write transaction. A writable
  connection leaves the cookie unchanged in defensive mode. Read-only and
  `query_only` connections return `SQLITE_READONLY`. Ordinary DDL still
  advances the cookie and `user_version` remains writable.
- `PRAGMA journal_mode=OFF` returns the current mode. This includes
  accepted prefixes such as `of`. The unqualified request queries main
  and leaves attached databases alone. The tests set the initial policy
  explicitly because Mako defaults to WAL and SQLite defaults to DELETE.
- Direct DML on the schema table stays blocked. The CLI-only page-write
  path also checks defensive mode. The Mako C library exposes no writable
  `sqlite_dbpage` table. Its rejection test cannot exercise CLI page writes.

The C cases compare preparation, stepping, rows, configuration results
and statement expiration with SQLite 3.50.4. They include main, TEMP,
an attached catalog, a savepoint and a second connection. All eight
failed before the patch. The first implementation skipped the write
transaction on a suppressed assignment. The attached `query_only` case
caught that difference. A separate model test checks fixed read-only
connections.

## Results

| Check | Result |
| --- | --- |
| Defensive mode on mock, RocksDB and Masstree | 8 cases and 167 observations matched per backend |
| Mock including related suites | 75 cases and 917 observations matched |
| Native including attached journals and quoting | 31 cases and 536 observations matched per engine |
| Two-owner catalog and journal recovery | 4 histories passed per engine |
| Turso logical storage | 281 passed |
| Turso core | 1,906 passed and nine ignored |

The standalone C binding test for `sqlite3_db_config` passed on the mock.
The CLI-only branch compiled. The recovery tests cover owner loss before
prepare and after durable commit. The defensive setting lives only on
the connection and has no durable state to recover.

## Reproduction

Run these commands in the SQL build container with the prepared frontend
and pinned SQLite oracle. The mock loop needs no native servers.

```sh
export SQL_BUILD_DIR=/build
bash ci/sql.sh dev-c-fixtures defensive dqs trusted-schema object-config \
  foreign-config journal-attached journal-transitions
for engine in rocksdb masstree
do
  export MAKO_KV_HISTORY_ENGINE="$engine"
  bash ci/sql.sh native-c-fixtures --suite defensive --suite journal-attached --suite dqs
  python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine --test distributed \
    --case attached_recovery::sql_attached_journal_owner_loss_before_prepare_rolls_back_both_headers \
    --case attached_recovery::sql_attached_journal_owner_loss_after_commit_recovers_both_headers \
    --case attached_recovery::sql_attached_owner_loss_before_prepare_aborts_both_catalogs \
    --case attached_recovery::sql_prepared_attached_owner_recovers_both_catalogs_after_commit
done
```

The [checksums](defensive-logs.sha256) cover the build logs and manifests
for Turso tree `fa5f59d3b6dc7610e935a645c9b7a244bd6a7628`. The recorded
native runs shared a build with both engines enabled and selected each
engine at runtime.

## Remaining differences

A separate four-case probe varied both defensive mode and writable
schema. SQLite can report the C writable-schema flag as enabled while
defensive mode blocks actual catalog edits. Enabling it with the PRAGMA
while defensive mode is active leaves the flag unchanged. At this checkpoint
Mako rejected the C setting and returned no row for `PRAGMA writable_schema`.
The [writable schema checkpoint](writable-schema.md) adds both controls
and tests direct edits and RESET. SQLite shadow-table behavior remains
unqualified.

## TEMP catalog aliases

Patch 0208 closes a gap in the first eight cases. The resolver mapped
`sqlite_temp_schema` and `sqlite_temp_master` to the schema table, but
write validation recognized only `sqlite_schema` and `sqlite_master`.
A DELETE through a TEMP alias removed a live catalog row inside the test
transaction, even in defensive mode. Qualifying either TEMP alias with
`main` also exposed rows from the wrong catalog.

Lookup and DML validation now share the list of aliases. Query resolution
rejects TEMP aliases outside TEMP. Two additional cases check each alias
with defensive mode on and off, including mixed case, quoting, INSERT,
UPDATE, DELETE and inspection before rollback. Both failed on patch 0207.

All ten defensive cases now match SQLite across 207 observations on the
mock and on each native engine. The mock also passed the attached metadata
and both ALTER TABLE suites, for 103 cases and 1,798 observations. Turso passed all 282
logical storage tests and 1,906 core tests with nine ignored. The earlier
recovery results cover patch 0207. This follow-up changes name resolution
and write checks during statement preparation.

The [follow-up evidence](catalog-alias-logs.sha256) covers tree
`df5ddc915426143757454433096a9570faadf749`. Run the mock selection with
the command below and use `--suite defensive` for the native comparisons.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures defensive legacy-alter alter-dqs attached-metadata
```
