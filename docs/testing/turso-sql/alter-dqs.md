# Quoted strings in ALTER TABLE

Patch 0202 fixes eight differences from SQLite 3.50.4 in the
[initial comparison](dqs.md#alter-table-follow-up).

| Operation | Behavior checked |
| --- | --- |
| ADD COLUMN | Accept legacy strings in a new CHECK when reloading the definition, even with DQS_DDL off. Validate existing rows and enforce the constraint on later writes. |
| Rename a table | Preserve double quotes on legacy literals when allowed. With DQS_DDL off, reject the tested rename during execution and undo its writes. |
| Rename a column | Resolve names against the original table, convert legacy strings to single quotes, then change bound identifiers. With DQS_DDL off, reject the tested rename during execution. |

For example, renaming `x` to `suffix` must preserve the value computed
by `x || "suffix"`. A successful column rename stores
`suffix || 'suffix'`. Leaving the double quotes would instead concatenate
the column with itself. The tests check generated values and forced
index reads, together with the exact stored SQL.

The [C fixture](../../../sql/mako-sql-capi/tests/c_alter_dqs.c) compares
preparation and execution codes and the bytes of each result. It covers
all four DQS combinations, escaped quotes, comments, constraints, indexes,
rollback and reopen. A TEMP table that shadows an attached index target
can prevent a rename. The test verifies that the failed statement leaves
the index and table unchanged. Another case checks a savepoint rollback
after a successful rename rewrites literals in the TEMP catalog.

## Recovery on two owners

The [recovery tests](../../../sql/mako-sql/tests/support/attached_recovery.rs)
move an attached catalog to a second owner. One transaction renames a
column and updates rows in both catalogs. The tests crash the remote owner
at two points.

* Before prepare, both owners recover the original names, values and SQL.
* After the durable commit decision, the remote participant is still
  prepared when it crashes. Both owners recover the new names, rewritten
  SQL and updated values.

In both cases the client resolves the original transaction ID. A fresh
connection and the restarted peer compare index and table definitions,
generated values, indexed and unindexed reads and integrity results.

## Results and reproduction

| Check | Result |
| --- | --- |
| New C cases on mock, RocksDB and Masstree | 11 cases and 243 observations matched per backend |
| Mock with five related suites | 82 cases and 1,281 observations matched |
| Native with DQS and legacy rename controls | 58 cases and 1,009 observations matched per engine |
| Distributed recovery | Eight passed per engine, including two new cases |
| Turso logical storage | 276 passed |
| Turso core | 1,906 passed, nine ignored |

In the prepared SQL container, run the first command for the mock and
the others with each native engine selected.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures dqs trusted-schema object-config foreign-config legacy-alter alter-dqs
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite dqs --suite alter-dqs --suite legacy-alter
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks,masstree-engine --test distributed \
  --case attached_recovery::sql_attached_quoted_column_loss_before_prepare_restores_original_literals \
  --case attached_recovery::sql_attached_quoted_column_loss_after_commit_recovers_rewritten_literals
```

The [evidence](alter-dqs-logs.sha256) covers Turso tree
`d40004193e59274a7e8cea027db3a9b2023b792d`. The first logical test
needed its model integrity checker enabled to run ADD COLUMN validation.
The focused rerun and full logical suite passed with that checker enabled
for the new case.

## Dropping columns

Patch 0203 resolves legacy literals in table and index expressions in
the target catalog and TEMP before removing the column definition.
The edit computes offsets from the updated text, since escaping quotes
can change its length. With DQS_DDL disabled, the tested statements fail
during execution and leave the original definitions and rows intact.

All six new cases differed from SQLite before the fix. They cover first,
middle and last columns, all four DQS settings, expression and partial
indexes, generated values, savepoint rollback, retry and reopen with both
options disabled. Together they add 192 observations.

The new recovery cases drop a column and change rows in both the main and
attached catalogs. After a crash before prepare, both original column
values survive. After a durable commit, both owners see the smaller rows,
updated values and matching expression indexes. The tests resolve the
original transaction ID and check both owners after restart.

| Check | Result |
| --- | --- |
| ALTER TABLE on mock, RocksDB and Masstree | 17 cases and 435 observations matched per backend |
| Mock with five related suites | 88 cases and 1,473 observations matched |
| Native with the DQS suite | 24 cases and 620 observations matched per engine |
| Distributed recovery | Ten passed per engine, including the two new cases |
| Turso logical storage | 277 passed |
| Turso core | 1,906 passed, nine ignored |

Use the mock command above. To reproduce the native checks, select each
engine in turn and run the following commands in the SQL container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite dqs --suite alter-dqs
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks,masstree-engine --test distributed \
  --case attached_recovery::sql_attached_drop_column_before_prepare_restores_values_and_indexes \
  --case attached_recovery::sql_attached_drop_column_after_commit_recovers_smaller_rows_and_indexes
```

The [DROP COLUMN evidence](drop-dqs-logs.sha256) covers Turso tree
`1817ccca4c80ed72bad500c597709b4d7a3d7df1`. A separate exploratory
probe still found eight differences involving view and trigger bodies.
For example, renaming `x` to `tag` in a view containing `x || "tag"`
can turn the string into a column reference and change the query result.
