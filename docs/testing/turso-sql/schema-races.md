# SQL catalog and unique-index races

Five new native SQL histories exercise the existing Turso/Mako integration.
They use explicit operation order across independent connections, with both
writers admitted before the first commit. They require no frontend or storage
implementation changes.

- Two transactions insert the same unique value under different row IDs. One
  commits; the other's definite Mako conflict ends its SQL transaction. Both
  the index and table scan contain only the winner. The losing connection can
  start a new transaction and insert a different value.
- Two transactions create different tables and insert rows. Catalog allocation
  conflicts abort the loser without publishing its schema or rows. Its cached
  schema is restored, it sees the winner, and it can create another table.
- A prepared `SELECT *` reloads column metadata after another connection's
  ALTER TABLE. After reset, the same statement also handles drop/recreate with
  a different table definition.
- An active index reader retains its old catalog and tree generation while
  another connection drops and recreates the table. Its remaining row and
  sibling query use the original view. Once it ends, new queries see the new
  schema and data.
- A failed CREATE UNIQUE INDEX rolls back its catalog and tree effects while
  preserving preceding work in an explicit transaction. Correcting duplicate
  rows and repeating index creation succeeds; a reopened connection uses and
  enforces that index.

The conflict cases qualify Mako's distributed OCC outcome mapping. They do not
claim that SQLite itself admits simultaneous ordinary writers with this
schedule. A definite distributed abort ends the SQL transaction, exposes the
stored Busy error, and requires an explicit new transaction. No SQL is replayed.

All five focused histories passed. The full native SQL suite then passed all 21
cases in fresh processes. Strict all-target SQL Clippy, affected-file formatting
and `git diff --check` passed. Production source remains at `27edb6c0b`, the
ownership/reopen checkpoint. Existing shared-KV, Rocks and upper qualification
remains applicable because this change adds SQL tests only.

Logs are under `/var/tmp/mako-turso-sql-build/logs`, with hashes and test-source
identity in [schema-races-logs.sha256](schema-races-logs.sha256). Commands ran in
the container using the same SQL lockfile and pinned Turso tree:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test native
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql \
  --features test-hooks --all-targets --no-deps -- -D warnings
```

The next work is the embedded SQL command-line program and process-level SQL
recovery histories. Strong transaction modes, completed-reader write upgrades,
large records, Masstree snapshots and the complete compatibility inventory
remain open.
