# CREATE TABLE preparation and schema diagnostics

[Patch 0181](../../../dependencies/turso/0181-check-table-names-before-definitions.patch)
reconstructs Turso commit `a0192e4648a10cec47e0082065c950a8841de8aa`,
tree `d6e38439d4dbc35d3bf78dd46008823d38b4f30c`. The Mako SQLite dialect forwards the preparation
callback. Catalog reads use the connection's schema and transaction.

## What changed

When t exists, SQLite 3.50.4 reports the name at byte 13 and leaves the
prepare tail at byte 15 for `CREATE TABLE t(v)`. It stops at the same
point for `CREATE TABLE t(`. The parser now waits for the opening
parenthesis or AS before checking the target. An invalid token in that
position still wins. The lookup distinguishes main, temp and attached
databases and retries a stale conflict after peer DDL. A failed lookup
retains the underlying error type.

For `CREATE TABLE IF NOT EXISTS t AS SELECT missing`, an existing table
or view makes the statement a no-op. The parser still requires a complete
SELECT. The planner skips deriving columns from the unused query. An index
of the same name still causes an error. CREATE INDEX checks its target
table before diagnosing a name collision. CREATE VIEW retains the offset
of the conflicting identifier.

At expression depth zero, constructing an implicit index can fail before
table options are consumed. An INTEGER primary key can alias the rowid.
The inline DESC form requires an index, whereas a table-level
`PRIMARY KEY(x DESC)` on an INTEGER column can still alias the rowid.

## Evidence

Before the change, 65 of 100 preparation comparisons differed. The first
draft matched 118 of 119 including attached databases. It diagnosed an
index name collision before a missing target. Seven of 14 further cases
also differed on implicit index timing. The revised draft matched all
133. The maintained fixture adds eight observations with a peer drop,
recreation, an ignored SELECT, a transactional drop and rollback.

Run the focused comparison inside the build container after setup.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures create-table-tail error-offset
```

The unchanged 528-observation expression-schema fixture now passes,
including all 24 formerly different prepare tails recorded in the
[wildcard checkpoint](wildcard-diagnostics.md).

| Installed comparisons | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with schema, trigger and C API controls | 154 | 1,811 |
| KV model with metadata, limits and trace controls | 96 | 1,026 |
| KV model with expression and window depth controls | 32 | 20,870 |
| RocksDB | 45 | 797 |
| Masstree | 45 | 797 |

The new suite uses a registered database. Some older controls use private
in-memory databases. These runs cover preparation and selected schema
changes. They do not qualify distributed crash recovery or every DDL path.
The parser passed 50 tests, core passed 1,906 with nine ignored and the
SQL component checks passed 156. Strict Clippy passed for the
selected Mako targets. Dependency warnings remain.

## Open comparisons

Two separate exploratory probes are outside the passing suites above.
Probe 07 reproduced 22 differences in 36 function and compound SELECT
statements. For example, in `SELECT m1 FROM t UNION SELECT m2 FROM t`
with t(x), SQLite reports m2 and the current planner reports m1.
Probe 06 found 12 differences in 24 collation checks. SQLite accepts
`SELECT 1 COLLATE absent` but rejects `SELECT 1 COLLATE absent AS x ORDER BY x`.
The current model rejects both during preparation.

The [manifest](create-table-tail-logs.sha256) records hashes for the
probes, intermediate differences, draft sources, installed patch,
comparisons and native histories. The local `/build/logs/sql-ddltail-*.json`
records include the commands, environment and input hashes.
