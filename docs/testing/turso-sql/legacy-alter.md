# SQLite legacy table renames

Patch 0195 adds `PRAGMA legacy_alter_table`, its table-valued getter and
`sqlite3_db_config(db, SQLITE_DBCONFIG_LEGACY_ALTER_TABLE, value, out)`.
Each connection starts in modern mode. Changing the setting survives
transaction rollback. A negative C value reads the setting and a null
output pointer is accepted.

SQLite applies a PRAGMA assignment during preparation and expires
other statements when the setter runs. A C configuration change expires
them immediately. Assigning the same value through C leaves them valid.
The [fixture](../../../sql/mako-sql-capi/tests/c_legacy_alter.c) prepares
a rename before changing the flag, then checks which SQL actually runs.

## Rename behavior

Both modes update index ownership and the target of triggers on the
renamed table. A trigger with the same name as the table keeps its own
name. Legacy mode leaves view queries, trigger conditions and bodies
unchanged. They may fail when used until the old name exists again.
Parent references in child and self-referential foreign keys change
when enforcement is enabled or the connection uses modern mode.

In the qualified CHECK and partial-index cases, leaving the old table
qualifier in place would invalidate the schema. Legacy mode rejects
the rename. Modern mode updates the qualifier. The fixture compares
the stored SQL with SQLite and then runs queries and writes in the
same transaction, after undo or commit, and on a fresh connection.

## Reproduction

Run in the prepared SQL container. The first command uses the in-memory
Mako KV model. Repeat the second with each native engine selected.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures legacy-alter
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite legacy-alter
```

The original implementation failed all nine initial comparisons. The
first correction passed those nine. Expanded comparisons caught a
statement-expiration timing error and trigger name changes in both
modes. The [evidence manifest](legacy-alter-logs.sha256) includes those
controls and the final checks for patched Turso tree
`3d6b40c4a98d1a39329df8606234f7abe8ea33d9`.

| Check | Result |
| --- | --- |
| Same C fixture against SQLite 3.50.4, mock and both native engines | 24 cases, 337 observations matched per backend |
| Cached mock library, nine suites including rename, retry and tracing | 70 cases, 804 observations matched in 12.56 seconds |
| Native rename, unknown outcome and restart histories | Three passed per engine |
| Turso logical storage | 268 passed |
| Turso core | 1,906 passed, nine ignored |

This covers the tested table renames. Other database configuration
options, complex name resolution across attached catalogs and TEMP
shadowing still need separate qualification.
