# SQL errors and transaction effects against SQLite

The native SQL adapter now has a sequential differential runner against pinned
SQLite 3.50.4. Each input frame contains one complete statement, including any
trigger body. The independent C runner prepares, steps and finalizes it, then
reports rows, the primary SQLite result code and autocommit state. The Mako
runner performs the same sequence through its public connection API.

Values retain their SQLite type. Integers use decimal strings, floating-point
values use their exact binary64 bits, and text/blob values use hexadecimal
bytes. The test verifies the oracle's version and source identity before
comparing every result. It preserves SQL input, both outputs and stderr on a
failure. Oracle children have a deadline and are joined by their owner.

Five histories cover:

- UNIQUE, primary-key, NOT NULL and CHECK failures, including the distinct
  effects of ABORT, FAIL, IGNORE, REPLACE and whole-transaction ROLLBACK.
- Deferred foreign-key violations that reject COMMIT while leaving the
  transaction open, correction before a later commit, savepoint restoration,
  and rollback/commit of cascading deletes.
- Trigger ABORT versus FAIL effects on both the original and audit tables,
  with earlier outer-transaction changes and nested savepoint rollback.
- AUTOINCREMENT, RETURNING, last_insert_rowid, changes, total_changes and
  sqlite_sequence through rolled-back allocations and committed deletions.
- A near-limit record followed by a multi-row insert whose later record is
  too large. Only that statement is undone and earlier transaction work
  remains usable and committable.

For the last case, the oracle uses SQLITE_LIMIT_LENGTH equal to the adapter's
current 1 MiB record limit. This checks atomic rejection at the advertised
capacity; it does not qualify SQLite's larger default limit. The runner compares
primary result codes deliberately. Extended codes, byte-invalid text, floating
arithmetic differences and overlapping statement lifetimes need further cases.
These sequential comparisons also do not establish concurrent transaction
correctness; existing native histories cover selected interleavings separately.

The focused differential run passed all five histories and its child-process
entry point. Strict all-target SQL Clippy and affected-file formatting passed.
The integrated gate then passed 21 native SQL cases, six differential entries
and 46 shared KV cases, followed by strict Clippy. Its run directory is
`runs/20261129T134414-8gLIQs`. All 27 inputs in the source manifest
matched after completion. No production SQL, storage, runtime or protocol
implementation changed.

Reproduce the integrated gate inside the worktree's build container:

```sh
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 \
    bash ci/sql.sh adapter
```

The gate builds the pinned oracle, runs native SQL and differential histories,
then the shared KV histories under the SQL lockfile and strict SQL Clippy.
Source identity and logs are listed in
[sql-differential-logs.sha256](sql-differential-logs.sha256), relative to
`/var/tmp/mako-turso-sql-build`. Full SQLite compatibility remains open.
The next transaction checkpoint is cursor behavior across explicit ROLLBACK
and ROLLBACK TO, including unfinished RETURNING statements and schema changes.
