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

## Two-owner recovery

The [distributed cases](../../../sql/mako-sql/tests/support/attached_recovery.rs)
put main on owner zero and aux on owner one. Each has a view that reads
`t`. A single legacy-mode transaction renames both tables and creates
replacement tables named `t` with distinct rows. The SQLite and KV model
controls confirm that a legacy view sees its replacement while a modern
view follows the renamed table.

The remote owner crashes either before prepare or after owner zero has
durably committed with the remote participant still prepared. Both runs
return an unknown commit with the original transaction ID. After restart,
resolving that ID aborts the first transaction and commits the second.
The original connection stays fenced. Fresh readers at both owners check
view SQL and results, index ownership, indexed and unindexed rows, integrity
and the default rename setting. Another write and a second resolution of
the original ID check that recovery does not replay the rename.

All six attached recovery cases and strict Clippy for the native and
distributed test targets passed on RocksDB and Masstree. To repeat the two legacy cases, run the following command in each
prepared native environment.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks,masstree-engine --test distributed \
  --case attached_recovery::sql_attached_legacy_rename_owner_loss_before_prepare_restores_both_names \
  --case attached_recovery::sql_attached_legacy_rename_owner_loss_after_commit_recovers_both_views
```

The [recovery evidence](legacy-recovery-logs.sha256) also records a separate
TEMP shadowing probe. With same-named tables in all three catalogs, the
legacy control matched SQLite. In modern mode a TEMP view kept a stale
qualified main reference and TEMP trigger bodies read the wrong table.

## TEMP dependencies

Patch 0196 resolves TEMP dependencies before renaming a persistent
table. For example, a TEMP trigger on `main.t` can run a SELECT from
an unqualified `t` that resolves to `temp.t`. After renaming `main.t`
to `r`, the trigger must fire on `main.r` and keep reading `temp.t`.
In modern mode a TEMP view reading `main.t` follows that table to
`main.r`, while a view reading `aux.t` remains unchanged.

The translator resolves the trigger target separately from its body,
then gives the catalog writer and live schema cache the same SQL.
The eight new comparisons vary the renamed catalog, mode and presence
of a shadowing TEMP table. They check schema text, view results and
trigger side effects before and after savepoint undo. The prior build
failed all four new modern cases. The legacy controls continued to pass.

The initial implementation increased the VM instruction size to 104
bytes. Moving the TEMP definitions behind an optional pointer restored
the 96-byte limit. The focused size test and the full core run passed
without changing the bound.

The [evidence](temp-rename-logs.sha256) covers patched Turso tree
`2634c830fbe39913f5146673677853ebacf5af1f`. The reproduction commands
above now exercise 32 cases and 453 observations. These matched SQLite
3.50.4 on the mock, RocksDB and Masstree. All 269 logical-storage tests
and 1,906 core tests passed, with nine core tests ignored. Both engines
passed three native rename histories, six attached recovery cases and
strict Clippy for the two test targets.

## Renaming a TEMP table

Patch 0197 identifies a TEMP rename in the catalog rewrite and applies
the same rules in the live schema. Renaming `temp.t` leaves `main.t`
and `aux.t` intact in view definitions and trigger bodies. An unqualified
`t` can still follow the TEMP table in modern mode. Legacy mode preserves
the text and resolves it again when used.

When a TEMP trigger explicitly targets another catalog's same-named
table, SQLite rejects the rename during execution in both modes. The
failure leaves earlier writes in the transaction intact. An unqualified
trigger created before the TEMP table has a separate control because
its behavior differs from an explicit `ON main.t`.

Six of the eight new C comparisons failed on patch 0196. All eight
now pass, including the schema, trigger writes and rollback checks.
The [evidence](temp-target-logs.sha256) covers patched Turso tree
`2786c28daa4988cfaf0d92cda74d3f391c2564ba`. The commands above now
exercise 40 cases and 581 observations against SQLite 3.50.4. The mock
and both native engines matched all observations. Turso passed 270
logical-storage and 1,906 core tests with nine core tests ignored.
Both engines passed the three rename and restart histories, six attached
recovery cases and strict Clippy for the native and distributed targets.

The fixture records primary error codes and observable state. Exact
diagnostic text and other combinations of invalid schema objects remain
outside these results.
