# Embedded SQL command and process recovery

The SQL workspace now includes `mako-sql-cli`, which builds `mako_sql`. This leaf
application opens the configured embedded Mako runtime, selects a SQL-owned
table and logical namespace, and uses the existing SQL library. It adds no
transaction protocol, persistent SQL pager or recovery implementation. Its
direct SRPC dependency configures logging only.

The command consumes one SQL statement at a time through Turso's public API and
drives the public blocking statement interface. Input completion uses the pinned
SQLite parser's scanner, including strings, comments and trigger bodies. Result
rows stream as JSON with separate column-name and value arrays. Blob bytes and
infinite real values have explicit JSON representations. Pending input has a
32 MiB bound. The embedded library now re-exports its statement/value/error
types so callers need not name an additional frontend dependency for those types.

EOF and `.quit` roll back an unfinished explicit transaction. The first error
stops a batch. Earlier autocommit effects remain committed. Error reports retain
the SQL error, storage identity and a separate cleanup failure. A late uncertain
rollback discovered while dropping a statement cannot become an ordinary output
error or lose its identity. Uncertain completion stops further SQL execution.

`--resolve` uses the saved coordinator/worker/incarnation/attempt identity. It
cannot be combined with SQL options, does not connect a frontend or initialize
a catalog, and forces existing durable storage even when the ordinary config
allows creation. Missing authority is not treated as an empty journal. Outcome
resolution finishes the original attempt and never replays SQL.

This command owns its embedded shard. Other configured shards remain ordinary
Mako peers. A separate transport for external SQL client sessions remains open.
See [usage and output](../../../sql/mako-sql-cli/README.md) and the
[single-node configuration](../../../sql/examples/single-node.json).

## Process histories

Eight owned-process cases exercise:

- Durable table/index reopen, repeated column names, NULL, binary values and
  infinities in result output.
- Multiline strings, comments and an AFTER INSERT trigger containing multiple
  statements. Both trigger effects belong to the SQL operation.
- SIGKILL after private row/schema changes, followed by recovery without those
  effects. Another SIGKILL after acknowledged commit retains the committed row.
- EOF and `.quit` rollback, including input following `.quit` remaining unused.
- Stopping a failed batch, preserving preceding autocommit work and rolling back
  the still-open explicit transaction.
- Rejecting invalid table selection/arguments before creating storage.
- Refusing outcome resolution when the original durable authority is absent.
- A lost commit reply, process exit, repeated saved-identity resolution after
  reopening, and exactly one application of the original update.

The fixture owns each child, bounds readiness/exit waits, logs input, output,
configuration and commands, and preserves its directory on failure. The
lost-reply case uses an explicit `test-hooks` build. Its injection command is
compiled out of the production binary; the other seven cases run again against
that binary. A separate error-classification case checks that output failure and
late uncertain cleanup retain both messages and the first unresolved identity.

These are single-shard SQL process histories. They do not establish arbitrary
crash points within distributed prepare/install, replicated SQL failover or
migration. Those remain required despite existing shared KV coverage.

## Qualification

The initial seven process histories passed. The first compile referenced a
nonexistent connection I/O method; the command now uses the frontend's public
`run_one_step_blocking` API. The failed compile log is retained. A first complete
CLI gate passed the added missing-authority case, strict Clippy, seven production
process cases and the normal dependency audit. Final qualification then passed
the late-cleanup case, all eight hook-enabled process cases, strict Clippy, all
seven production process cases and the dependency audit. The final run is
`runs/20261129T133118-z53K8L`; the earlier run is `runs/20261129T132841-FAVPVs`.
The production graph contains no `test-hooks` feature.

The checked-in single-node example also passed using isolated storage paths in
`runs/sql-cli-example-zjmp952y`. Affected-file formatting, shell syntax and
`git diff --check` passed. All 18 final source inputs matched after the gate.
Hashes are in [sql-cli-logs.sha256](sql-cli-logs.sha256).

The final source manifest has 18 inputs in `logs/sql-cli-source-01.json` under
`/var/tmp/mako-turso-sql-build`. The SQL lockfile only adds the CLI package; no
existing resolved dependency version changed. The shared runtime, KV and SQL
implementation remains at the previously qualified checkpoints, apart from the
library's public type re-exports. No Turso patches changed.

Run the gate inside the container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
bash ci/sql.sh cli
```

Mainline was fetched and remained `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.
The next work is differential SQL coverage for conflict policies, foreign keys
and trigger rollback, plus atomic rejection of oversized records. Remaining
transaction modes and distributed SQL failure histories stay open.
