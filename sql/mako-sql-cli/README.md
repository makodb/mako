# Embedded Mako SQL command line

`mako_sql` embeds one configured Mako shard and executes SQL through the Turso
frontend and shared transactional KV interface. The process owns that shard's
listeners, workers and storage files. Other configured shards must already be
available. A separate SQL client/server transport remains planned.

Build inside the container after preparing Turso:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql-cli
$CARGO_TARGET_DIR/debug/mako_sql \
  --config sql/examples/single-node.json --table 1 \
  --namespace 00000000000000000000000000000001 --init \
  --execute "CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES(1,'first'); SELECT * FROM items;"
```

The example writes under `build_sql/example`. For another database, copy the
configuration and change both storage paths. Set `persistence.create` to `false`
after initial setup to require existing durable files. The namespace is a stable
16-byte database ID, written as 32 hexadecimal digits. Several namespaces can
share a physical table configured with `access: sql`.

`--init` initializes SQL catalog metadata transactionally. Later runs can omit
it. New databases default to WAL-compatible concurrency. Use
`--init --journal-policy delete` to create a database with rollback-style reader
exclusion. `--journal-policy wal` selects WAL-compatible concurrency explicitly.
The policy persists in Mako metadata. An explicit selection must match an
existing database; it cannot switch that database's policy. Plain `--init`
preserves either existing policy. `PRAGMA journal_mode` reports `wal` or `delete`.

Without `--execute`, the program reads SQL from stdin. A semicolon completes
input outside strings, comments and unfinished trigger bodies. Multiline SQL
and a final statement without a semicolon at EOF are supported. `.quit` closes the
session when no SQL text is pending. EOF and `.quit` roll back an explicit
transaction that has not committed. Input awaiting execution is capped at
32 MiB; storage and transaction limits still apply separately.

The program stops at the first error. Earlier autocommit statements remain
committed; uncommitted work is rolled back when its outcome is known. An
uncertain outcome is reported with its original identity and is never replayed.

## Output

Each stdout line is a JSON event:

```json
{"type":"ready"}
{"type":"row","columns":["id","name"],"values":[1,"first"]}
{"type":"done","rows":1,"autocommit":true}
```

Rows stream as they are produced. Column names are a separate array, so repeated
names remain distinguishable. Integers, finite reals, strings and NULL use JSON
values. TEXT that is not valid UTF-8 uses `{"text_hex":"61ff0062"}` so every
byte survives and remains distinguishable from a BLOB. Valid UTF-8 TEXT,
including embedded NUL characters, remains a JSON string. Blobs use
`{"blob":"00ff"}` with hexadecimal bytes. Infinite reals use
`{"real":"+Infinity"}` or `{"real":"-Infinity"}`.

`done` means that statement finished. `autocommit: false` means an explicit
transaction remains open. Returned rows can precede commit, including rows from
RETURNING. An output failure can happen after a write committed; do not infer
rollback or replay SQL from a broken output stream.

Errors go to stderr as JSON, including the SQLite code, last storage error and
any cleanup failure. Native runtime diagnostics may also appear on stderr.

| Exit | Meaning |
| --- | --- |
| 0 | Completed successfully |
| 1 | Local input/output failure |
| 2 | Arguments or configuration rejected |
| 4 | SQL failure or definite abort |
| 5 | Uncertain transaction outcome; resolve the saved identity |
| 6 | Known commit, but its requested retained reader was lost |

## Resolving an uncertain outcome

Save `last_storage_error.transaction` from the error event. It has the form
`coordinator:worker:incarnation:attempt`. Reopen the same coordinator and durable
files with that exact identity:

```sh
$CARGO_TARGET_DIR/debug/mako_sql --config my-node.json --resolve 0:0:123:4
```

The command returns an `outcome` event with `commit` or `abort` after participant
completion. Resolution always requires existing durable state, even if the
configuration permits creation for ordinary startup. Missing authority cannot
be replaced by a fresh empty journal. Resolution cannot be combined with SQL
options, does not initialize a catalog, and does not replay statements.

`bash ci/sql.sh cli` runs owned-process histories with controlled failure hooks,
strict Clippy, the production build's process tests and its dependency audit.
The failure-injection command exists only with the explicit `test-hooks`
feature. This program retains the [SQL adapter's compatibility gaps](../README.md).
