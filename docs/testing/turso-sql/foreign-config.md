# Connection foreign key enforcement

Patch 0198 connects `SQLITE_DBCONFIG_ENABLE_FKEY` to the same setting as
`PRAGMA foreign_keys`. New connections start with enforcement off in the
tested builds. Each connection owns its flag. Changing the flag survives
a rollback. A negative C argument reads the flag, a positive argument
enables it and zero disables it. Callers can omit the output pointer.

| Operation | Effect on enforcement | Other prepared statements |
| --- | --- | --- |
| C option | Changes immediately, even in a transaction | Expire immediately if the value changes |
| SQL assignment outside a transaction | Changes during preparation | Expire when the assignment runs |
| SQL assignment inside a transaction | Keeps the current setting | Expire when the assignment runs |

An insert prepared with enforcement off can therefore fail with a foreign
key constraint after a C call enables enforcement. The C fixture checks
the reprepare count, primary error and extended constraint code.

A deferred violation keeps the transaction open after a failed commit.
Disabling enforcement leaves that violation outstanding. The fixture
repeats the commit, re-enables enforcement, inserts the missing parent
and commits. A separate case verifies rollback while enforcement is off
and undo after a failed outermost savepoint release.

## Reproduction

In the prepared SQL container, run the first command with the in-memory
Mako KV adapter and the second with each native engine selected.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures legacy-alter foreign-config
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite foreign-config --suite legacy-alter
```

For a focused rerun, use
`SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures foreign-config`.
With the model library already built, this took 3.58 seconds in the
prepared container. The run includes SQLite comparisons and model
controls. A Rust source change can require recompiling Turso before the
comparison starts.

The [fixture](../../../sql/mako-sql-capi/tests/c_foreign_config.c)
runs against SQLite 3.50.4 and the adapter. The prior build failed all
six comparisons. In one case, setting the C flag returned an error and
the subsequent insert succeeded even though SQLite rejected it.

The [evidence manifest](foreign-config-logs.sha256) records the controls,
draft and final runs for patched Turso tree
`1778d0d9b777b5c547d7a84632b46a47ae4cee54`.

| Check | Result |
| --- | --- |
| Six C cases, including reopen and legacy rename | 56 observations matched per backend |
| Both suites on mock, RocksDB and Masstree | 46 cases and 637 observations matched per backend |
| Native rollback, constraint, CDC, journal and WITHOUT ROWID checks | Six passed per engine |
| Turso logical storage | 271 passed |
| Turso core | 1,906 passed, nine ignored |

These results cover the tested connection controls. Other database
configuration options and the full foreign key compatibility corpus
require separate qualification.
