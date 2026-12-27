# Replaying earlier RocksDB corpus failures

The [occurrence table](corpus-replay.tsv) tracks all 253 failures and errors
from the earlier 601-file RocksDB discovery run. It preserves the original
outcomes and shows the first replay before the runner correction below.
A dash means the case was outside the targeted native checkpoint replay.
The [hash manifest](corpus-replay-logs.sha256) links the original audit,
input files, replay commands, runners, raw results and case journals.

## Selection and results

The shared KV model ran the production SQL adapter on all 57 affected
files in 64.8 seconds including the incremental build and fixture copies.
Each file used an isolated directory and a single runner job. Three
files could execute concurrently. The runner used the original SQL,
expected results, seed 42 defaults and 90-second query deadline.
Repeated filters selected names once per file. We matched each result by
file, name and one-based occurrence within that name. Two additional
first occurrences in `join/default.sqltest` passed as controls. The totals
below exclude both controls.

Of the 253 targets, 68 passed (41 previous failures and 27 previous
errors), 131 failed and 54 had execution or setup errors. All 26 cases
that stopped at the mock's missing recovery checkpoint operation ran
again on RocksDB. The foreign-key deferral case passed. Of the rest,
21 requested Turso MVCC and four checked physical WAL counters.

| Group after targeted native replay | Occurrences |
| --- | ---: |
| Passed on the KV model | 68 |
| Passed on RocksDB after a model limitation | 1 |
| Turso MVCC mode, including 21 native retries | 86 |
| Turso date and time types in STRICT tables | 61 |
| Corrupt SQLite fixtures | 29 |
| SQLite WAL frame counters | 4 |
| SQLite B-tree page allocation | 2 |
| Whitespace in query-plan JSON | 2 |

The groups describe what the cases exercise. They do not waive any
failure. In particular, a passing model result still needs native
qualification. The original survey also had 2,116 skips and filtered
snapshots outside this replay.

## Remaining differences

- Mako owns transaction ordering. Turso MVCC tests request its own
  journal mode or concurrent transaction behavior. Some also check
  result rows that deserve separate coverage under Mako.
- The date and time fixtures expect PostgreSQL-style types in STRICT
  tables. Enabling those types by default changes SQLite type checking.
- Of the corrupt fixtures, 26 stop at physical corruption the logical
  importer cannot preserve, two fail CHECK constraints during import,
  and one requests an unconfigured attached database.
- Four checkpoint cases return `0|-1|-1` where the tests expect
  `0|0|0` or `0|3|3`. [Mako recovery positions](recovery-checkpoints.md)
  cannot stand in for SQLite WAL frames.
- The [logical allocation ledger](capacity.md) reports 253 pages for
  a table expected to use 225 SQLite pages. The index case hits its
  43-page limit before inserting all 96 rows.

## SQL text in query plans

The two JSON failures contained three plans. Every field matched after
removing leading whitespace from the echoed SQL. Turso's upstream
Rust runner trims each extracted statement before preparing it. The
Mako runner passed indentation from the preceding separator to
`consume_stmt`. It now removes leading ASCII whitespace at statement
boundaries and leaves parsing to Turso. SQL inside quoted strings,
triggers and comments stays intact. Application statements and C API
tail offsets are unaffected.

The original 24 query-plan cases and five trigger controls passed on
the KV model, Masstree and RocksDB. This accounts for two additional
passing historical occurrences. The 182 remaining cases still need
work or an explicit compatibility decision.

Run the model selection inside the prepared build container.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh adapter-model-corpus \
    turso-sqltests/explain-query-plan-json.sqltest \
    ../../../../sql/mako-sql-corpus/sqltests/logical-triggers.sqltest
```
