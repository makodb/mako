# Open cursors after schema rollback

SQLite invalidates persistent cursors when a rollback follows a schema change
in the transaction. Previously, the logical Turso frontend let those cursors
continue reading. That could expose a cursor for a removed tree or continue a
statement compiled against schema that no longer exists.

The frontend now records a connection-local cursor epoch. Opening a persistent
table or index cursor binds it to that epoch. A whole-transaction rollback or
ROLLBACK TO changes the epoch if the transaction changed its schema. Further
storage access through an old cursor returns SQLITE_ABORT_ROLLBACK, primary
code 4 and extended code 516. New cursors bind to the current epoch.

The check applies to the cursor, rather than every running statement. A query
that already copied its input into a local sort buffer can finish reading those
results. Row-only rollback keeps persistent read cursors valid and restores
rows under their saved positions. Cursors on another connection have their own
epoch and remain governed by their original retained view.

The pinned SQLite C oracle, logical model and native Mako test use the same
18-case matrix. Each combines one of three schema histories, whole rollback
or ROLLBACK TO, and a table scan, covering-index scan or local sort. Schema
histories include no DDL, DDL after the savepoint and DDL before the savepoint.
The last case matters because SQLite invalidates cursors even when that
particular rollback does not undo the earlier schema change. Every case checks
subsequent rows and whether the explicit transaction remains open.

Both model and native tests failed before the implementation. Each returned
another Row where SQLite returned SQLITE_ABORT_ROLLBACK. The native failed
fixture remains at `/tmp/mako-kv-history-607740-1795960293179581359` inside the
container. An earlier native test compile failure is also retained.

The patch does not remove the existing guard against explicit rollback while
a write statement is unfinished. SQLite permits buffered RETURNING results to
continue after its writes are rolled back. Correct support also needs statement
savepoint cleanup and invalidation of suspended write operations. That is the
next transaction checkpoint. Completed-reader write upgrades, strong begin
modes, and full application API error/reset semantics remain open.

## Qualification

The tenth patch produces Turso tree
`7cd4af3987535dfc7c72e98e425da668b3e9705c` from the pinned upstream revision.
A fresh checkout in `/build/turso-replay-10` accepted and verified the complete
series. All 38 source-manifest inputs matched after qualification.

- The SQLite oracle passed all 18 matrix cases.
- The complete logical model passed 33 tests.
- Native Mako SQL passed 22 cases, including the 18-case matrix, in fresh
  processes. All six differential entries passed afterward.
- Turso core passed 1,870 tests with nine existing ignored tests.
- The unchanged upstream SQL corpus passed 23,360 tests with 873 skips in
  96.38 seconds. Snapshot-only selection and exclusions match the baseline.
- Strict all-target Clippy passed for `mako-sql` and `mako-sql-cli`. The normal
  CLI build and affected-file formatting passed.

The model/core/corpus run directories are `runs/20261129T135524-KuBVdz`,
`runs/20261129T135618-nqMHNl` and `runs/20261129T135750-ysnc7T` under
`/var/tmp/mako-turso-sql-build`. Source identity, failed logs and successful
logs are hashed in [schema-rollback-logs.sha256](schema-rollback-logs.sha256).
The corpus and core suites exercise Turso's ordinary storage. Native Mako
histories qualify the logical backend; those counts are distinct.

No Mako transaction protocol, KV, physical storage or Rocks implementation
changed. Their preceding qualification remains applicable. Commands used the
worktree's build container with Rust 1.97.1:

```sh
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh model
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh core
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh conformance
python3 scripts/sql/build_sqlite_oracle.py --output /build/sqlite-schema-rollback-oracle --check-schema-rollback
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
export MAKO_SQLITE_DIFFERENTIAL=/build/sqlite-oracle/sql-differential
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test differential
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql -p mako-sql-cli --features test-hooks --all-targets --no-deps -- -D warnings
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql-cli
```
