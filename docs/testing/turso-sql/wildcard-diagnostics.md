# Wildcard resolution and error positions

[Patch 0180](../../../dependencies/turso/0180-preserve-wildcard-diagnostics.patch)
reconstructs Turso commit `3186d05706f49ec55bf5e13d5982d70e8f8bc29b`,
tree `f40392c4f76b86e926e4099c99bed97defbc89a0`. It fixes the ambiguous
wildcard case from the [error offset comparison](error-offset.md).

The parser saves the UTF-8 byte position of the star separately from the
table name. A qualified wildcard can contain a comment between the name
and the star. A table rename replaces just the identifier. The planner
also preserves the spelling of aliases in diagnostics. For example,
`SELECT Foo.* FROM t Foo,t Foo` with t(x) reports an ambiguous
`main.Foo.x` at byte 11. A generated wildcard has no source position.

The planner checks ambiguity by database, qualifier and column, including
whether each later join merges a shared name. A stored view retains its
database identity during expansion. A derived table and a table in main
can have the same alias and column without conflicting. SQLite resolves
result names before ON expressions. SELECT now keeps the ON binding
error until result binding succeeds. Table lookup and USING errors
still stop expansion.

With t(x) containing 1 and u(x) containing 2, the query

```sql
SELECT a.* FROM t a FULL JOIN u a USING(x);
```

returns two columns, both named x. The rows are (1, 1) and (2, 2).
Both copies read the merged value, including on unmatched outer rows.

## Tests

Before the change 48 of 58 preparation comparisons differed. The first
draft matched 57 and a separate comparison exposed three wrong results
in 20 row histories, plus 11 diagnostic differences in 24 additional
statements. The corrected draft matched all 102. The maintained C fixture
adds three checks for a view before and after a rename. All 105 matched
on the model and each native library.

| Installed comparisons | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with schema, triggers and C API controls | 149 of 149 | 1,670 of 1,670 |
| KV model with expression and window depth controls | 31 of 32 | 20,846 of 20,870 |
| RocksDB | 40 of 40 | 656 of 656 |
| Masstree | 40 of 40 | 656 of 656 |

The new fixture uses a registered database. Some older controls open
private in-memory databases. The parser passed 50 tests, core passed
1,906 with nine ignored and the SQL component suite passed 156. Strict
Clippy passed for the selected Mako targets. Dependency warnings remain.

The internal Rust constructor for an unqualified wildcard is now
`ResultColumn::Star(None)` for generated statements. The PostgreSQL
parser and query generator passed Cargo checks. Both wildcard forms
retained their JSON representations and equality on a serialization
round trip. The pinned series verification reproduced the tree above.

Run the focused suite in the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures wildcard-diagnostics error-offset
```

## Remaining differences

In the expression-schema fixture the entire 528-line model output was
identical across patches 0178, 0179 and 0180. All 24 differences with
SQLite 3.50.4 concerned the prepare tail. The existing table error for
`CREATE TABLE t(v)` gave byte 17 instead of 15 in 22 attempts. At
expression depth zero the WITHOUT ROWID case gave byte 43 instead of
29 twice. A separate 35-statement schema probe found 25 differences,
including which error wins when the definition is also malformed.

A further 36-statement probe found 22 differences involving multiple
invalid functions, nested expressions or compound SELECTs. In one
expression with two unknown functions SQLite can report the second.
When the calls occupy separate result columns it reports the first.
The unused-collation comparison and wider recovery gates remain open.

The [manifest](wildcard-diagnostics-logs.sha256) covers the guarded runs,
source diffs, failed controls, probe inputs and outputs, build identities
and native comparisons. Local `/build/logs/sql-wildcard-*.json` records
contain the commands, environments and input hashes.
