# SQLite error positions

[Patch 0179](../../../dependencies/turso/0179-report-sqlite-error-offsets.patch)
adds `sqlite3_error_offset` to the C binding and header. The patched Turso
tree is `16851dcf58d736a33fa5a718d5b554822ffb110c` at commit `1b9cddd42a7e64d93428c5876a074cf479231e2e`.

An invalid token and the first unread byte can be in different places.
For `SELECT FROM t`, SQLite reports the error at byte 7 and leaves the
prepare tail at byte 11. For `SELECT '😃', bad;`, the error starts at
UTF-8 byte 15 even when the application supplies UTF-16. The UTF-16 tail
still points into the caller's original buffer.

The parser saves token starts before consuming lookahead. Expression
binding preserves the original identifier before rewriting it into a
column reference. The C connection retains the position along with its
diagnostic and returns -1 when no position is available. Statement
reset, binding, execution and reprepare can affect that state differently.
An error inside a stored trigger or view must not expose a position in
the definition as a position in the caller's SQL.

## Development evidence

The previous library lacked the symbol. The first two drafts matched
92 and 106 of 112 lines in three direct probes against SQLite 3.50.4.
The final draft matched 107. Three further probes matched 48 individual
observations and 231 positions across 21 statements and 11 initial
connection states. For example, with the variable limit set to 1, a
fresh connection reports -1 for the first `SELECT ?,?5` and 9 on
retry. When the variable ends the statement, initial schema loading
clears the position. A following comma can prevent that schema read.

The first fixture run caught this initial-load difference. Two additional
cases then exposed regressions. With a cached table definition a query
failed to resolve a column added by a peer. A trigger error returned byte
49 for a 23-byte INSERT. The resolver now preserves schema refresh for
errors with positions and clears positions at stored SQL boundaries.
The expanded fixture matched all 60 observations in eight cases.
The first build of the correction needed an explicit Rust type annotation.
The final draft model build and probe run took 69.3 seconds with Cargo
incremental compilation disabled. Reusing that library for the eight
fixture cases took 1.7 seconds. The binding tests shared a Cargo target
directory and waited for its build lock.

## Open comparisons

The direct probes retain these differences outside the passing fixture.

| Input or condition | SQLite | Current frontend |
| --- | --- | --- |
| `CREATE TABLE t(a,a)` with existing t | Offset 13, tail 15 | Offset 13, tail 19 |
| `SELECT 1 COLLATE absent` | Succeeds | Missing collation |
| `SELECT unknown(1) + unknown(2)` | Offset 20 | Offset 7 |
| `SELECT y FROM t UNION SELECT y FROM t` with missing y | Offset 29 | Offset 7 |
| `SELECT * FROM t,t WHERE x=5` with t(x) | Ambiguous main.t.x at 7 | Ambiguous t.x at -1 |

A follow-up wildcard probe matched six of 24 lines. The 18 differences
include qualified wildcards, aliases and subqueries. SQLite points to
the star in `t.*` and includes the database qualifier in the diagnostic.
For `SELECT 1 * 4, /* * */ * FROM t,t` the position is 22. The parser
needs to keep the wildcard token distinct from multiplication and comments.

## Installed checks

| Library and scope | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model with preparation, error and limit controls | 155 | 5,797 |
| KV model with trigger, ALTER and BLOB controls | 159 | 1,502 |
| RocksDB native library | 86 | 1,219 |
| Masstree native library | 86 | 1,219 |

The parser passed 50 tests and the C binding passed 23. The core suite
passed 1,906 with nine ignored. The SQL component suite passed 156.
Strict Clippy passed for the binding and the selected Mako targets.
Dependency warnings remain. Both native libraries passed the C and C++
header checks and the utility comparisons. Both now export 192 functions
in the reference library. Their shared declarations match on this target.

Reproduce the focused comparison in the prepared container with

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures error-offset legacy-prepare prepare16 prepare16-bounds
```

The [evidence manifest](error-offset-logs.sha256) identifies the draft
diffs, direct probe sources and outputs, failed comparisons, installed
tests and [C symbol inventory](c-api-symbols.md). The local
`/build/logs/sql-erroffset-*.json` records contain the commands,
environment, source hashes and log hashes. The comparison suites exercise
the registered Mako database paths. Several older controls also use
private in-memory databases. The tests do not qualify distributed
recovery or establish complete SQLite compatibility.
