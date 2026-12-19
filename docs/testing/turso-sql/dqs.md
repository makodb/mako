# Double-quoted strings in SQLite

Patch 0201 adds `SQLITE_DBCONFIG_DQS_DML` and `SQLITE_DBCONFIG_DQS_DDL`
to the C binding. Both options start enabled, matching SQLite 3.50.4 as
built for the comparison. Each connection owns its settings. Changing a
setting expires prepared statements, including a pending CREATE TABLE
inside a transaction. Repeating the current value leaves them valid.

| SQL context | Setting used for an unresolved double-quoted name |
| --- | --- |
| Queries, writes and the SELECT in CREATE TABLE AS SELECT | DQS_DML |
| Reading a view or executing a trigger body | DQS_DML at use |
| New CHECK constraints, generated columns, expression indexes and partial index predicates | DQS_DDL |
| Reloading existing table and index expressions | Legacy quoting remains available |
| Bare column default such as `DEFAULT "12"` | Accepted under all four combinations |

A matching column takes precedence, even when declared later in the table.
A qualified unknown column still raises an error. In a standalone index
term, SQLite accepts `"missing"` as a constant with DQS_DDL on. It rejects
`'missing'` if there is no column with that name. Resolving the column
before converting the double-quoted name preserves this distinction.

## Verification

The [C fixture](../../../sql/mako-sql-capi/tests/c_dqs.c) covers all four
combinations of the settings and three cases for statement expiration,
column lookup and reopening a catalog. The two digits in a mode select
DQS_DML first and DQS_DDL second. The reopen case disables both before
querying the schema. It checks a stored generated value, constraint
failure, forced expression and partial index reads, REINDEX and the
presence of double quotes in the catalog SQL.

The original build failed all seven comparisons. The first draft passed
the four combinations and the initial expiration test. Adding a bare
double-quoted index term exposed a failure. The correction keeps the
original quote style until column resolution.

| Check | Result |
| --- | --- |
| DQS on the mock, RocksDB and Masstree | Seven cases and 185 observations matched per backend |
| Mock with four related connection settings suites | 71 cases and 1,038 observations matched |
| Native with schema trust controls | 13 cases and 259 observations matched per engine |
| Turso logical storage | 275 passed |
| Turso core | 1,906 passed, nine ignored |

Run in the prepared SQL container. Use the first command for the mock
and the second with each native engine selected.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures dqs trusted-schema object-config foreign-config legacy-alter
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite dqs --suite trusted-schema
```

The [evidence manifest](dqs-logs.sha256) covers Turso tree
`af162db90e2b5358126e03d9590eb7e6ee835f06`. Writable schema mode and exact
diagnostic text still need separate comparisons.

## ALTER TABLE follow-up

[Patch 0202](alter-dqs.md) addresses the following eight failures
observed on the mock with patch 0201. These are outside
the seven passing cases above. The manifest records the probe source,
SQLite observations and model results under `sql-dqs-probe-04`.

* With all four settings combinations, SQLite accepted
  `ALTER TABLE t ADD COLUMN y TEXT CHECK(y<>"no")` and rejected a later
  insert of `'no'`. Turso rejected the schema change during preparation.
* The rename probe created a table, a generated column and two indexes
  with double-quoted literals. With DQS_DDL off, SQLite failed the table
  and column renames at execution. Turso allowed both. With DQS_DDL on,
  SQLite changed the two occurrences of `"no"` in stored SQL to single
  quotes on column rename. Turso preserved the double quotes.
