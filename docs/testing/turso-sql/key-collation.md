# Collation requests for SQL keys

[Patch 0184](../../../dependencies/turso/0184-collect-key-collation-requests.patch)
reconstructs Turso commit `63d525d04109782d5e011cf2aa3343d0412e4a57`,
tree `1dda436911b67e6bcfcd4486f5433bf2c40383cc`. This extends
[deferred collation lookup](collation-use.md) to keys that consult several
expressions during a single prepare.

## Observable behavior

Consider the following statement on a fresh connection with tables
`t(x)` and `u(x)`.

```sql
SELECT x COLLATE aa FROM t
UNION
SELECT x COLLATE bb FROM u ORDER BY 1;
```

| Factory policy | Requested names in order | Prepare result |
| --- | --- | --- |
| No callback | None | Missing bb |
| Decline every request | aa, bb, aa, bb | Missing bb |
| Register every requested name | aa | Success |
| Register only on the second request | aa, bb, aa | Missing aa |

SQLite looks for a comparator across the arms from left to right.
An ordered UNION needs both a merge key in sort order and a duplicate
key in result order. Each search stops at the first usable comparator.
A later success cannot erase an earlier failure. The diagnostic names
the last failed lookup. UNION ALL uses only the requested sort terms.
For a set operation with an explicit sort collation the materialized
output takes its column metadata from the first arm.

The planner retains the candidates for a failed lookup and the sequence
of key uses. The connection releases the symbol-table lock before calling
the application. It checks the registry again after each call. During a
retry each name has the existing per-prepare guard. After the first
unresolved request the remaining uses can call the factory again, bounded
by the key list. That failed pass cannot restart. SELECT checks explicit
names in ORDER BY, DISTINCT and GROUP BY order before optimization can
combine or rearrange those terms.

## Tests

Run the focused C comparison in the prepared build container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures key-collation error-offset
```

The `key-collation` fixture uses the registered database path. It opens
a fresh connection per statement to isolate registration state. Each of
74 statements runs under the four policies above. Checks include return
codes, offsets, statement tails, diagnostic text and the entire request
sequence. Twelve executions also compare column names, types, rows,
sort order and finalization with forward and reverse comparators. Some
older controls use private in-memory databases.

| Installed C comparisons | Passed cases | Matched observations |
| --- | ---: | ---: |
| KV model with preparation, schema and compound controls | 180 | 12,616 |
| KV model with collation registry and index controls | 222 | 1,496 |
| KV model with window and expression depth controls | 32 | 20,870 |
| RocksDB | 62 | 1,574 |
| Masstree | 62 | 1,574 |

The adapter over the KV model passed 513 SQL cases from 21 files with
no skips. The parser passed 50 tests. Turso core passed 1,906 with nine
ignored. The SQL components passed 156 tests and strict Clippy passed
on the selected SQL, C API and KV targets. Dependency warnings remain.

Probes 33 and 34 matched all 40 nested prepare cases. Each outer callback
prepares another ordered UNION on the same connection. The longest trace
had 40 requests. The first reference probe hit its 80-byte trace buffer
assertion. Probe 34 increased that buffer to 256 bytes and kept the same
SQL, callback and assertions.

## Remaining differences

The development probes compare the model with SQLite 3.50.4. Probes
12 through 18 and 20 through 27 contain 444 preparations, including
repeated SQL with different callback policies. Patch 0183 differed on
143. Patch 0184 differs on 17. Thirteen involve predicates. The other
four are the error offsets for two out-of-range compound ORDER BY terms
under two callback policies. Their messages now identify the correct
ordinal. The model still gives offset -1.

Probes 28 through 31 expand the predicate comparison. Each runs the
same 40 statements, including four controls that project the comparison.

| Callback | Index on t(x) | Differences | Different diagnostic text |
| --- | --- | ---: | ---: |
| Declines | No | 18 | 10 |
| Declines | Yes | 25 | 14 |
| Registers | No | 11 | 0 |
| Registers | Yes | 12 | 0 |

With either schema, a declining callback exposes a status difference for

```sql
SELECT 1 FROM t WHERE x COLLATE BINARY = x COLLATE bb;
```

SQLite checks the reversed comparison when it considers the right column
for a constraint. It requests bb and fails. The current adapter prepares
the statement. Projecting the same comparison as a result needs only
BINARY. Probes 35 and 36 repeat eight comparison pairs per schema
without a callback. All eight projections agree. Five predicates per
schema incorrectly succeed. Parentheses preserve the issue and unary plus
on the right operand prevents it. Preserve these distinctions when fixing
constraint analysis.

The [manifest](key-collation-logs.sha256) covers the probes, drafts,
source inputs, logs, comparisons and native histories. Local
`/build/logs/sql-keycoll-*.json` records contain commands, environments
and source hashes. The full compatibility and recovery gates remain open.
