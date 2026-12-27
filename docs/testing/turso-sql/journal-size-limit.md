# Journal size limits and table-valued PRAGMA reads

Patch 0194 implements `PRAGMA [schema.]journal_size_limit` and
`pragma_journal_size_limit([schema])`. The value belongs to one open
database on one connection. Main, each attachment and TEMP start at
`-1`. Closing an attachment or replacing TEMP discards its value.
Assignments survive rollback and journal-mode changes. Mako controls its
own distributed recovery log. The value has no effect on log retention
because logical SQL storage creates no SQLite journal file.

SQLite applies the setting when preparing the statement. A prepared
getter or setter returns the value captured then, even if an intervening
assignment changes it. Executing the setter again after reset reapplies
its assignment. Preparing a direct getter needs no catalog read, including
while a peer holds an exclusive lock.

## Reproduction

Use the prepared build container. The first command reuses the installed
frontend and the in-memory KV adapter. The second requires the native
environment for the selected engine.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures journal-size-limit synchronous-controls transaction-state journal-mixed
SQL_BUILD_DIR=/build bash ci/sql.sh native-c-fixtures --suite journal-size-limit --suite synchronous-controls --suite transaction-state
```

The [C fixture](../../../sql/mako-sql-capi/tests/c_journal_size_limit.c)
runs unchanged against SQLite 3.50.4 and the adapter. It checks the result
column, type, value, transaction state, autocommit, and statement completion.

| History | Observations | Checks |
| --- | ---: | --- |
| Tokens | 23 | Decimal overflow, signed values, hexadecimal low bits and text prefixes |
| Preparation | 9 | Assignment timing, getter snapshots, reset and independent connections |
| Aliases | 10 | Main, TEMP and attachment state, rollback, detach and TEMP replacement |
| Table-valued reads | 12 | Schema arguments, qualifiers, hidden columns and synchronous controls |
| Exclusive peer | 4 | Access to the setting with an exclusive owner |
| Lifetime | 7 | Active writes, savepoint undo, mode changes, query-only and reopen with data |

## What the comparisons caught

Three initial histories returned no result column and the fourth lacked
the table-valued form. The first implementation exposed the scalar results
but the virtual table rejected a schema argument. Allowing that argument
revealed a transaction difference on the model and both engines. The
returned values agreed while the active database differed.

A separate SQLite probe used an existing TEMP table and attachment.
The outer scan of a built-in PRAGMA virtual table reads main, even for
`temp.pragma_journal_size_limit` and `aux.pragma_journal_size_limit('aux')`.
The schema argument selects the setting for the inner operation. That
operation may acquire additional reads when it needs table metadata.
The correction chooses main for the outer PRAGMA scan and leaves ordinary
tables and other virtual tables on their resolved database.

The [evidence manifest](journal-size-limit-logs.sha256) covers the
negative controls, pinned SQLite probes, intermediate builds, final
checks and verified frontend tree
`3c338a7a88ddb59f8a7e1aa6a6237ef979a4911e`.

| Final check | Result |
| --- | --- |
| Mock, four C suites including mixed journals | 44 cases, 526 observations matched |
| RocksDB and Masstree, three C suites per engine | 19 cases, 321 observations matched on each |
| Turso logical storage | 267 passed |
| Turso core | 1,906 passed, nine ignored |

These checks cover SQL-visible behavior. They do not qualify physical
SQLite journal truncation, shared-cache locking or distributed failover.
