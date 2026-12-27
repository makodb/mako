# SQL corpus runner over Mako

`mako-sql-corpus` connects the pinned upstream SQL test parser and runner to
`mako_sql::Database`. Each test executes through Turso's logical storage path
and Mako's native transactional KV backend. The adapter does not fall back to
Turso's native database for rejected SQL. Its backend name is `mako`; the
upstream `Rust` backend category only selects annotations and expectations.

A single native runtime owns the test node. Each writable memory/temp fixture
gets a fresh SQL namespace, its own connection and an input trace. The fixture
labels select isolation; their data resides in the durable Mako test node.
Closing a fixture rolls back unfinished explicit work and drops the connection.
The runner retains native files and traces under `MAKO_SQL_CORPUS_ROOT`.
Uncertain completion and serious storage failures become framework errors with
their original transaction IDs. They cannot satisfy an expected SQL error.
Set `MAKO_SQL_CORPUS_PORT_START` to reserve a 1,000-port listener range for a
corpus run alongside other native suites. Valid starts are 1024 through 64535;
unset runs retain the existing 41000 through 63999 search range.
The runner never retries a SQL body. A VM progress callback bounds query work;
timeouts are also framework errors.

Rows use the upstream corpus's string conventions, including empty NULL and
lossy UTF-8 blob display. These are test comparison conventions, not new storage
or application-value conversions. The subsequent [read-only](readonly.md) and
[typed-fixture](corpus-fixtures.md) checkpoints add fixed read-only handles and
imports of ordinary SQLite fixtures into isolated Mako namespaces. Unsupported
fixture forms still fail explicitly. The runner returns no pretend
SQLite file and refuses `--cross-check-binary`, whose upstream implementation
would otherwise omit a requested check when no file is returned.

## Initial qualification

Both RocksDB and Masstree pass the same 140 upstream cases with no failures,
errors or skips:

- `compare.sqltest`: 109 comparison cases.
- `rowid-text-bound-empty-table.sqltest`: three rowid bound cases.
- `composite-index-sort-elim.sqltest`: 28 ordering, expression-index, grouping
  and join cases.

One native runner test passes on each engine. It verifies separate namespaces,
actual SQL objects in Mako, ordinary raw-KV rejection, typed result formatting
including NUL/blob values, statement constraint failure preserving earlier
private work, rollback on close, reopening committed data, rejected fixture
modes and timeout classification. A separate regression preserves the original
UnknownCommit or CommittedFailure when the query deadline has already elapsed.
Completion errors take precedence over timeout reporting; a logging failure
also retains their original detail. Both engines pass both runner tests and
strict Clippy.
CLI controls reject a missing artifact root and physical file verification.
Normal SQL CLI dependency graphs contain neither corpus libraries nor test
helpers. The SQL lockfile adds 74 entries and preserves every prior entry.

The Masstree run exercises `ci/sql.sh mako-corpus` end to end. Inside the build
container, with the native link environment configured:

```sh
SQL_STORAGE_ENGINE=masstree SQL_BUILD_DIR=/build \
MAKO_SQL_CORPUS_ROOT=/build/sql-corpus-fixtures \
bash ci/sql.sh mako-corpus \
  sqlite-sqltests/compare.sqltest \
  sqlite-sqltests/rowid-text-bound-empty-table.sqltest \
  sqlite-sqltests/composite-index-sort-elim.sqltest
```

For long runs, set `SQL_CORPUS_OPTIMIZE=1` to build the native runner
with selected Mako packages at optimization level 1. See the
[measurements and compiler settings](fresh-payload.md). The runner
keeps the same deadlines and debug assertions. The default is 0.

Omitting paths selects all three upstream corpus directories and the owned
regressions in `sql/mako-sql-corpus/sqltests`. That full run is
not qualified yet. The CI mode also runs the adapter's native test, strict
Clippy and the production dependency check. `ci/sql.sh conformance` continues
to test Turso's native storage separately.

The implementation tree is `2e3a934599105a1d10e29efcbef35b48d6aac69c` over
`20e47000c16cba9d81f178e9137a5f08ae9c1db2`. Both CI runs repeat the 140-case slice after the deadline-reporting
fix. Source hashes match the capture made before those runs. The initial
passing runs and their source identities remain in the evidence. Turso stays at
patch tree `031524f8981e909bab945e17e7641671f697f5a8` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`.
The [artifact manifest](corpus-runner-logs.sha256) records source and corpus
hashes, commands, results, input traces and durable fixture hashes. Artifacts
live under `/var/tmp/mako-turso-sql-build`; native unit fixture paths appear in
the checkpoint JSON inside the container.

This checkpoint changes test tooling, its workspace and CI. Production Mako
and Turso sources are unchanged. It does not repeat the protocol, broad native
recovery, core/model, full corpus or sanitizer campaigns. The upstream runner's
bundled SQLite oracle is 3.50.2; the project's separate differential target
remains 3.50.4. These 140 cases do not close the compatibility inventory.

Read-only connections and ordinary typed fixture loading now pass their focused
gates. Next, run the full applicable corpus through Mako and reduce its failures
to concrete compatibility fixes. File corruption fixtures need Mako-specific invariant
tests; importing their rows would erase the corruption being tested. Snapshot
checks and experimental Turso features also require explicit coverage decisions.

The attachment discovery checkpoint uses frontend tree
`ef9024d404ae3629789825db7b202f0585f64427` and 947 frozen source inputs. Both
engines pass the runner's two native tests, strict Clippy and production graph
check. Listener ranges start at 30000 and 32000; three malformed or out-of-range
settings fail before runtime startup. Evidence is in
`/build/logs/sql-corpus-port-range-qualified-01.json`.

The unchanged upstream attachment directory and attached deferred-FK file run
160 cases per engine. Each reports 154 passes, five failures and one existing
materialized-view capability skip. The failures are main `max_page_count`,
three attached CDC histories and private `page_count`. These remain open;
`/build/logs/sql-private-attachment-corpus-discovery-01.json` records the failed
results, source hashes, exact executables, SQL traces and native artifact roots.
The selected corpus is not qualified yet.

The later RocksDB discovery campaign now reaches the end of all 601 selected
files across four captured segments. Its verified inventory contains 25,342
distinct file/name/occurrence keys: 22,973 passes, 198 failures, 55 errors and
2,116 skips. Repeated prefixes preserve the same outcomes, including 183
observations repeated in the final segment. Parameter-expanded names that
collide remain separate occurrences. The audit verifies 5,055 source files
and 4,329 logs for that segment; the earlier segment audits retain their own
source and runner identities. This inventory does not qualify one combined
candidate or turn filtered snapshots and skips into executed tests.

`sql-full-mako-remainder-audit-10.json` records the combined inventory and all
253 failing/error occurrences. Segment10 finishes normally with test-failure
status after 4,187 passes, 131 failures, nine errors and 2,061 skips. Segment09
stopped before SQL at its disk preflight and contributes no observations.
The captured inputs and original failures remain unchanged. Next, reduce
SQLite behavior differences, logical-storage invariants, fixture-import
errors and Turso extension differences into separately testable work.
