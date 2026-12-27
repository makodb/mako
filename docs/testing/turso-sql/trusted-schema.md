# SQLite schema trust and application functions

Patch 0200 connects `SQLITE_DBCONFIG_TRUSTED_SCHEMA` to the same
connection setting as `PRAGMA trusted_schema`. The default is on. A
negative C argument queries it, zero turns it off and a positive value
turns it on. The result pointer may be null. Rollback preserves the
setting and a second connection has its own value.

| Function registration | Persistent view or trigger | TEMP view or trigger |
| --- | --- | --- |
| Ordinary application function | Requires trust | Runs |
| `SQLITE_INNOCUOUS` | Runs with either setting | Runs |
| `SQLITE_DIRECTONLY` | Rejected with either setting | Runs |

The [focused test](../../../sql/mako-sql-capi/tests/c_trusted_schema.c)
also calls each function directly. It records callback counts alongside
result codes, returned rows and trigger writes. A C call that changes
trust expires prepared statements immediately. Repeating the current
value leaves them valid. Preparing the PRAGMA assignment changes the
setting, and stepping it expires the other statements. The test disables
trust after preparing a view read and verifies that stepping the read
fails without invoking the callback.

## Comparisons

The previous build failed all six focused cases. In particular, a C
request to disable trust returned an error and the view still called
the ordinary function. The corrected build matches SQLite 3.50.4.

| Check | Result |
| --- | --- |
| Focused suite on the mock, RocksDB and Masstree | Six cases and 74 observations matched per backend |
| Mock with trigger, view, foreign key and rename controls | 64 cases and 853 observations matched |
| Native with trigger, view and foreign key controls | 24 cases and 272 observations matched per engine |
| Callback scenarios with the C setting | 596 scenarios and 1,770 statements matched per backend |
| Turso logical storage | 274 passed |
| Turso core | 1,906 passed, nine ignored |
| Turso C bindings | 23 passed and strict Clippy passed for the binding crate |

The [callback fixture](../../../sql/mako-sql-capi/tests/c_function_access.c)
normally uses the PRAGMA. The [C configuration suite](../../../scripts/sql/trusted_access.json)
runs the same scenarios with the C option, including cached schemas,
reopened catalogs, generated columns, indexes, constraints and defaults.
All 1,770 statements check preparation, final status and rows. Of these,
900 also check invocation counts. Other configuration options and exact
error text remain outside this comparison.

## Reproduction

Run these commands in the prepared SQL container. The first two use
the in-memory KV provider. Run the last two for each value of
`MAKO_KV_HISTORY_ENGINE`, `rocksdb` and `masstree`.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures trusted-schema object-config foreign-config legacy-alter
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-c-fixtures --specs scripts/sql/trusted_access.json
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite trusted-schema --suite object-config --suite foreign-config
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --specs scripts/sql/trusted_access.json
```

A focused rerun of `SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures trusted-schema`
took 13.81 seconds with a warm build cache while both native runs were
active. The callback comparisons reused the captured model library and
each engine's native binaries. The [evidence](trusted-schema-logs.sha256)
records the inputs and logs for Turso tree
`222291cd583146e2be7f42e5cd4e241f9c108e2f`.
