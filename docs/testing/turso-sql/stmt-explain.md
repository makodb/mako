# Switching a prepared statement into EXPLAIN

Patch 0175 adds `sqlite3_stmt_explain`. The series reconstructs commit
`bd008cae70a9cc184c086eef3eccf626e7860831`, tree
`57f43e9004d48b0708c60e52830915f1f36dacb3`.

## Statement lifecycle

Mode 1 lists VM instructions and mode 2 shows a query plan. The
frontend recompiles with that mode while retaining the original SQL,
bound parameters and their owners. A schema retry uses the selected
mode even when the SQL starts with a different EXPLAIN prefix.

Mode 0 returns to ordinary execution. The first draft immediately
refreshed the schema on this transition. In the `schema` case, a table
gained a third column while its two-column `SELECT *` was prepared.
SQLite still reported two columns after the mode change and three
after the next step. The draft reported three early. The corrected
version publishes the underlying statement's existing metadata and
marks the program for recompilation before execution.

A request for the current mode succeeds even during execution. An
invalid mode returns SQLITE_ERROR. Changing an active statement returns
SQLITE_BUSY. SQLite's EXPLAIN cursor stays busy at end of output.
Stepping again returns SQLITE_DONE until reset. Ordinary statements
retain their automatic restart behavior.

## Checks against SQLite 3.50.4

Run the focused comparison in the prepared container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures stmt-explain
```

The previous library could not link the new C consumer. The corrected
draft matched the unchanged eight cases and 136 observations. The
consumer checks busy state, column metadata, read-only status, saved SQL,
parameter names, bound values and destructor timing. It inspects updates
with and without RETURNING, verifies that inspection leaves data intact
and checks the result after a single ordinary execution.

| Installed provider with related controls | Cases | Matched observations |
| --- | ---: | ---: |
| KV model | 117 | 1,811 |
| Masstree | 14 | 162 |
| RocksDB | 14 | 162 |

A separate probe ran CREATE TABLE, CREATE INDEX, CREATE VIEW, CREATE
TRIGGER, DROP TABLE, BEGIN, COMMIT and ROLLBACK through both inspection
modes and then ordinary execution. All 80 observations per provider
matched SQLite, including catalog object counts and autocommit status.
The model probe used the corrected draft. Native probes used the same
installed libraries and controllers as the table above.

The binding passed 23 tests and SQL components passed 156. The Turso
core suite passed 1,905 with nine ignored. Strict owned Clippy, C11 and
C++17 header checks and 33 utility checks per native library passed.
See the [artifact hashes](stmt-explain-logs.sha256) and
[symbol inventory](c-api-symbols.md).

The checks cover switching modes and the effects of execution. Turso
generates its own instruction stream and query plans. Exact opcode text,
planner choices, recompilation counts and allocation failure behavior
remain outside this comparison.
