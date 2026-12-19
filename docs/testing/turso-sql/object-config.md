# SQLite trigger and view controls

Patch 0199 adds two independent `sqlite3_db_config` options. They start
enabled on each connection. A negative argument reads the current value.
Zero disables the option and positive values enable it. The output pointer
can be null. Changing either option expires prepared statements on that
connection. Assigning the same value leaves them valid.

## What disabling each option does

| Option | Operation | Result |
| --- | --- | --- |
| ENABLE_TRIGGER | Trigger in the target table's own database, including TEMP | Skipped |
| ENABLE_TRIGGER | TEMP trigger on main or an attached table | Runs |
| ENABLE_TRIGGER | Enforced foreign key action | Still cascades |
| ENABLE_VIEW | Read a persistent view, including through a nested query or trigger | Preparation fails |
| ENABLE_VIEW | Read a TEMP view over an ordinary table | Succeeds |
| ENABLE_VIEW | Read columns through table_info or create a dependent view | Succeeds |
| ENABLE_VIEW | INSERT through an INSTEAD OF trigger using the supplied row | Succeeds |
| ENABLE_VIEW | UPDATE or DELETE that must scan the view | Preparation fails |

A query already returning rows can finish its current execution. After a
reset, the next step checks the new setting. A second connection can still
read the view. The settings survive transaction rollback.

The first draft treated planning an INSERT's RETURNING columns as a
read of the view. The correction binds those columns to the row provided
by the INSERT when persistent view reads are off. A subquery that
actually reads the view still fails. The tests check trigger writes
and returned rows after both successful and rejected statements.

## Reproduction

Run the first command in the prepared SQL container with the KV mock.
Run the second with each native engine selected.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures object-config legacy-alter foreign-config view expression-view view-parameters view-parameter-priority trigger-compile-order
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite object-config
```

The [C fixture](../../../sql/mako-sql-capi/tests/c_object_config.c) runs
unchanged on SQLite 3.50.4 and Mako. The original build failed all eight
initial cases. Three more probes added indirect reads, TEMP views and
active statements. A final case checks RETURNING both with and without
a subquery. The [evidence](object-config-logs.sha256) records these runs
and patched Turso tree `89ba8049377da0b16e6cf5b80210ebd3a8496ebb`.

| Check | Result |
| --- | --- |
| New C suite on mock, RocksDB and Masstree | 12 cases and 142 observations matched per backend |
| Mock with seven related C suites | 112 cases and 3,016 observations matched |
| Native trigger, view, statement undo and restart tests | Six passed per engine |
| Turso logical storage | 273 passed |
| Turso core | 1,906 passed, nine ignored |

The comparison covers ordinary SQLite views and triggers. It checks
primary result codes and row contents. This leaves exact error text
and other database configuration options for separate qualification.
