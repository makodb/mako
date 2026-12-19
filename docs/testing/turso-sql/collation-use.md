# Resolving collations when SQLite uses them

[Patch 0183](../../../dependencies/turso/0183-resolve-collations-when-used.patch)
reconstructs Turso commit `0cbf791cf55b7987bad539606202052b9aa476b0`,
tree `e518f951c60c43ed4d992ce288a5b8f21acc7c44`. The original 64 statements
from the [SELECT comparison](select-resolution.md) now match SQLite
3.50.4 with and without an index on `t(x)`. Before the change there were
30 differences without the index and 31 with it.

## When a name matters

Consider a table `t(x)` with no collation named `absent` registered.

| SQL | SQLite behavior |
| --- | --- |
| `SELECT x COLLATE absent FROM t ORDER BY x` | Sort by the source column |
| `SELECT x COLLATE absent FROM t ORDER BY 1` | Report the missing collation |
| `SELECT x COLLATE absent IS NULL FROM t` | Test for NULL |
| `SELECT 1 FROM t WHERE x COLLATE absent` | Test the truth of x |
| `SELECT x COLLATE absent FROM t UNION ALL SELECT 1` | Return both inputs |
| `SELECT x COLLATE absent FROM t UNION SELECT 1` | Report the missing collation |

The SQLite expression translator carries the name until a consumer needs
a comparison. Both the optimizer and the bytecode generator handle
`IS [NOT] NULL` without looking up an explicit collation on the left.
A bare collated predicate evaluates the operand and tests its truth.
A merge for `UNION ALL` resolves the sort keys only. A key with an
explicit collation overrides the individual arms. Set operations still
resolve the keys used for duplicate detection.

## Evidence

Deferring expression lookup alone left ten differences per schema.
The second draft matched all 128 preparations. The `collation-use` C
fixture checks those preparations, 97 additional preparations with a
collation callback and 20 executions with NULL, integers and text.
It records the return code, diagnostic, error offset, tail, request count
and last requested name. Execution also checks column names, row order,
types, values and finalization. The fixture opens a registered database.
Some existing controls open private in-memory databases.

Run the focused comparison in the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures collation-use error-offset
```

| Installed C comparisons | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with C API, schema and compound controls | 175 | 12,308 |
| KV model with collation controls | 222 | 1,496 |
| KV model with window and expression depth controls | 32 | 20,870 |
| RocksDB | 57 | 1,266 |
| Masstree | 57 | 1,266 |

All 374 SQL cases in 17 selected files passed with no skips. A separate
search of the SQLite corpus first used an exact name that matched no
tests. With `--filter '*collat*'`, 679 of 682 passed. The two
`select-binary-collation` setups needed generated database fixtures.
Both passed on rerun with `MAKO_SQL_CORPUS_DEFAULTS` set to
`/build/sql-corpus-default-fixtures`. The selections overlap.

The remaining upstream test,
`alter-table-add-column-preserve-schema-collate-locale`, requires
implicit ICU support and declares a skip for SQLite. Mako runs the
test and rejects the unregistered name. Probe 19 verified that the
pinned SQLite library and the adapter both reject CREATE TABLE with
`fr-FR` or `en` and accept `NOCASE`. This follows the
[registration rule in patch 0133](collations.md). The original test
and the failed report are preserved.

The parser passed 50 tests. Turso core passed 1,906 tests with nine
ignored. The SQL components passed 156 tests. Strict Clippy passed for
the selected SQL, C API and KV targets. Dependency warnings remain.
An initial regression invocation selected the
compound suites from the wrong registry and exited before running any
comparisons. The corrected runs used both registries independently.

## Remaining callback differences

These probes are separate from the passing fixtures. The callback in
probes 12 through 16 records each request without installing a collation.
The indexed run in probe 13 differs for `x COLLATE absent BETWEEN 1 AND 3`.
Probe 14 has three differences for a reversed NULL comparison, an ordered
UNION ALL with two missing names and an ordered UNION. SQLite makes two
requests in each of these four cases. The current compiler returns the
first unresolved error after a retry.

Probes 15 and 16 expand the comparison to 30 statements per schema.
Status, offset and tail match throughout. Without an index, 16 cases
differ in the count or last name, including 15 different error texts.
With the index, the counts are 20 and 17. For example, sorting a UNION ALL
by an output with `COLLATE absent` on the left and `COLLATE missing` on
the right reports `missing` in SQLite and `absent` in the model.

Probes 17 and 18 use fresh connections and register every requested
name immediately. All 60 preparations succeed. Both schemas differ in
the request count for `WHERE x COLLATE absent = x COLLATE missing`.
The indexed case `WHERE x COLLATE absent = 1 OR x COLLATE missing = 2`
also differs in which name is requested last. Any correction needs to
preserve successful registration and bound failed compilation retries.

The [manifest](collation-use-logs.sha256) covers the probes, draft diffs,
patched sources, logs, SQL inputs, comparison reports and native histories.
Local `/build/logs/sql-lazycoll-*.json` files record commands, environments
and source hashes. The full compatibility and distributed recovery gates
remain open.
