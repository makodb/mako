# SELECT error order and function resolution

[Patch 0182](../../../dependencies/turso/0182-resolve-select-diagnostics-in-scope-order.patch)
reconstructs Turso commit `d4bd9c5b014b8d197b19787cfcc994ac785e7cb6`,
tree `3bcfa0de0aef81ea1a2cbe2eab53f646fcb17a22`. The 36 queries from the
[previous checkpoint](create-table-tail.md) now agree with SQLite 3.50.4
on prepare status, error text, error offset and statement tail.

## Resolution rules covered

| SQL with t(x) and no f or g | SQLite reports |
| --- | --- |
| `SELECT f(1) + g(2)` | Unknown g |
| `SELECT f(1), g(2)` | Unknown f |
| `SELECT f(missing) + g(2)` | Unknown g |
| `SELECT missing + g(2)` | Missing column |
| `SELECT f(1,g(2))` | Unknown f |
| `SELECT m1 FROM t UNION SELECT m2 FROM t` | Missing m2 |
| `SELECT m1 FROM absent UNION SELECT m2 FROM t` | Missing table absent |

The binding walk checks calls before optimization can drop unused results.
It keeps the current diagnostic while it walks an argument list. An error
can stop the arguments of one function while resolution continues in the
surrounding expression. A nested SELECT has its own scope. The failed
lookup path can plan that subquery with the enclosing table references.
SELECT resolves the WHERE predicate before splitting AND terms. An integer
zero can eliminate an AND expression when the other operand contains no
local function call.

Compound SELECT resolves arms from right to left. The resulting plan
keeps SQL order and each operator's left input. Source lookup can still
take precedence across arms. On a binding error the planner checks
sources in the remaining arms before returning the diagnostic.
The optimizer still decides whether an existing forced index yields
a legal plan.

## Comparisons

The baseline differed on 118 of 202 preparation checks. Intermediate
runs retained differences for nested calls and parentheses, and then
two missing-index cases and one invalid HAVING clause. One intermediate
build failed on a missing Rust lifetime. The final fixture matched all
202 preparations and 22 execution checks. The execution cases include
mixed operators, recursive CTEs, correlated subqueries, positional and
named bindings, returned column names, types and row order.

To run the focused comparison after setup in the build container, use

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures select-resolution error-offset
```

| Installed comparisons | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with C API and schema controls | 161 | 2,035 |
| KV model with function and compound controls | 29 | 15,056 |
| KV model with window and expression depth controls | 32 | 20,870 |
| RocksDB | 52 | 1,021 |
| Masstree | 52 | 1,021 |

All 209 SQL corpus cases from 14 selected files passed on the production
adapter over the KV model with no skips. They include 500-term and
over-limit compounds, aggregate arms, HAVING, ordered merges, CTEs,
subqueries and compound INSERT. The parser passed 50 tests. Core passed
1,906 with nine ignored. The SQL components passed 156 tests and strict
Clippy passed on the selected Mako targets. Dependency warnings remain.

The new fixture opens a registered database. Some older controls use
private in-memory databases. These are selected compatibility checks.
The full SQL corpus and distributed recovery gates remain open.

## Next comparison

Probes 08 and 09 compared 64 collation statements without an index and
found 30 differences. Probes 10 and 11 repeated the same statements with
`CREATE INDEX ix ON t(x)` and found 31 differences. For example, SQLite
accepts `SELECT x COLLATE absent FROM t ORDER BY x` in both schemas.
The model reports an unknown collation only with the index. Ordering by
the result column number instead requires the missing collation on both
schemas. This comparison is separate from the passing suites above.

The [manifest](select-resolution-logs.sha256) records hashes for the
probes, failed and successful drafts, patched files, comparison reports,
SQL inputs, logs and native histories. Local
`/build/logs/sql-resolveorder-*.json` records contain the commands,
environments and input hashes.
