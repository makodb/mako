# Predicate collation requests

[Patch 0185](../../../dependencies/turso/0185-check-commuted-constraint-collations.patch)
reconstructs Turso commit `92b864fd5ce9ab0915c9d4890b84970e1e8f2b75`,
tree `ca5b3061c6303db00db3768980c75a0afc51c12e`. It extends
[key collation requests](key-collation.md) to constraint analysis.

## Which comparisons need a collation?

On a fresh connection with a table `t(x)`, these two statements use the
same comparison. Only the second requires the application to register
`bb` for preparation to succeed.

```sql
SELECT x COLLATE BINARY = x COLLATE bb FROM t;
SELECT 1 FROM t WHERE x COLLATE BINARY = x COLLATE bb;
```

The result expression uses the left operand's explicit BINARY collation.
For the predicate, SQLite also considers reversing the comparison to put
the right column on the left of a search constraint. That check requests
`bb` even without an index. Unary plus on the right column prevents this
particular reversal.

| Predicate | Requests when declined | Requests when registered |
| --- | --- | --- |
| `x COLLATE BINARY = x COLLATE bb` | bb | bb |
| `x COLLATE aa = x COLLATE bb` | aa, aa, bb | aa, bb |

A compatible equality can also propagate a constraint to another column.
That test accounts for the extra lookup of `aa`. If the factory declines
both names, the final error identifies `bb`.

Turso now checks SQLite predicates for SELECT, UPDATE and DELETE before
lifting common OR terms. It skips clauses eliminated by a false condition
and preserves the existing outer join rules. The pass checks column
affinity, both comparison directions and the additional lookups for index
searches. It keeps collated BETWEEN bounds intact until the lower and upper
checks have run, then restores range planning. The comparison opcode still
uses the original operand precedence. The connection handles callbacks
outside the symbol table lock.

## Tests

Run the focused comparison in the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures predicate-collation error-offset
```

The `predicate-collation` C fixture opens a fresh connection to the same
registered database for each statement. It compares 100 statements with
and without a secondary index under three callback policies. Another 26
statements run against each schema with TEXT, INTEGER and REAL columns.
Checks include prepare status, byte offset, statement tail, diagnostic and
the complete request sequence. Eighteen executions use different sort
directions for `aa` and `bb`. They check column names, types, rows,
completion and finalization, including the effects of UPDATE and DELETE.

Development probes 12–18, 28–31 and 35–48 compare 772 preparations with
SQLite 3.50.4. Patch 0184 differed on 260 including 30 status differences.
The final draft matched all 772. The earlier OR failures covered repeated
arms and reversed terms with a known collation on just one side. The
first build of that correction needed the Optimizable trait import. The
first binding check captured the diff before the new C file was visible
to Git. The repeat used the complete diff and passed.

| Installed C comparisons | Passed cases | Matched observations |
| --- | ---: | ---: |
| KV model with preparation, schema and compound controls | 189 | 13,286 |
| KV model with collation registry and index controls | 222 | 1,496 |
| KV model with window and expression depth controls | 32 | 20,870 |
| RocksDB | 71 | 2,244 |
| Masstree | 71 | 2,244 |

The KV model passed 513 SQL cases from 21 files with no skips. The parser
passed 50 tests. Turso core passed 1,906 with nine ignored. The SQL
components passed 156 tests and strict Clippy passed on the selected SQL,
C API and KV targets. Dependency warnings remain.

With the model library already built, the nine new C cases took eight
seconds including the reference runs. The final draft build plus all 772
probes took 69 seconds. The guarded runs include different amounts of
compilation, and some Cargo jobs waited on the same build directory.

## Open positional references

Probes 49–54 apply the same 44 terms to each clause on the installed KV
model. A draft extension of the error-offset C fixture in
`sql-predcoll-baseline-01` reproduced the same 84 differences including
12 changes to prepare status. Counts can overlap across fields.

| Clause | Different preparations | Different status | Different offset | Different message |
| --- | ---: | ---: | ---: | ---: |
| Simple ORDER BY | 24 | 4 | 16 | 15 |
| GROUP BY | 22 | 4 | 14 | 13 |
| Compound ORDER BY | 38 | 4 | 34 | 23 |

For example, SQLite accepts `SELECT x FROM t UNION SELECT x FROM u ORDER BY +1`
and the adapter rejects it. A positive position above the result width
can have offset -1 in a simple SELECT. For a single output column,
SQLite reports -1 for position 65535 and the numeric token offset for
65536. Compound ORDER BY already reports the token offset at position 2.
The adapter must also preserve the ordinal of a failing term after a comma.

The [manifest](predicate-collation-logs.sha256) covers the probes, source
inputs, test logs, comparisons and native histories. The local records
in `/build/logs/sql-predcoll-*.json` include commands, environments and
source hashes. Full compatibility and recovery qualification remain open.
