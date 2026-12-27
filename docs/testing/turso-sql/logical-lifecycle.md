# Logical savepoints and statement lifetime checkpoint

Phase 1c extends the model backend path with named savepoints, shared reader
lifetime, temporary result storage and cancellation checks. The backend is
still experimental and is not connected to Mako storage.

The change is tracked as
[`0003-support-logical-savepoints-and-statement-lifetimes.patch`](../../../dependencies/turso/0003-support-logical-savepoints-and-statement-lifetimes.patch).
Applying the three patches to the pinned upstream source produces tree
`0933386bd34735041c1fff1588b56dc368925b5e`.
Patch SHA-256: `125ee10ec25236fdb2b6085ad815af7fab8cabfa8ac017de16a0337178aa4588`.

## Behavior

Named savepoint frames hold a backend mark alongside Turso's existing schema,
foreign-key and hook snapshots. ROLLBACK TO restores storage and SQL state;
RELEASE removes nested marks. An outer savepoint commits through the normal
resumable commit path. It keeps its mark if deferred foreign-key checks reject
commit, allowing the application to roll back to that savepoint.

Logical cursors share one backend transaction per connection. Completing one
reader now leaves the transaction open for sibling readers. Cleanup recognizes
logical sessions as shared transactions, as it already did for native MVCC.
This is an extraction-stage lifetime rule. SQLite-compatible visibility and
commit timing with overlapping readers and writers still require phase 2
qualification; this checkpoint does not claim that broader guarantee.

Ephemeral result buffers use a local default page size when the connection has
a logical backend. RETURNING no longer reads a persistent page header to create
its temporary result table. This change does not enable SQL TEMP tables or
persistent attachments; their transaction dispatch remains phase 1d work.

## Validation

Use the container and toolchain in [baseline.md](baseline.md). Commands:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh model
SQL_BUILD_DIR=/build bash ci/sql.sh core
SQL_BUILD_DIR=/build bash ci/sql.sh conformance
SQL_BUILD_DIR=/build bash ci/sql.sh oracle
```

The model suite contains 14 tests, including seven additions:

- Nested savepoint rollback restores rows and schema. Releasing the outer
  savepoint resumes a yielded commit and persists only the retained row.
- A deferred foreign-key failure during outer RELEASE leaves the mark usable;
  ROLLBACK TO removes the violation and a later RELEASE succeeds.
- Finishing and dropping one reader preserves a sibling's open cursor.
- Dropping a partially consumed RETURNING result keeps completed writes.
- Dropping CREATE TABLE after allocation yields restores the allocated ID and
  leaves no catalog entry or orphan tree.
- Dropping a multirow insert at a pending I/O boundary rolls back its statement
  mark while preserving earlier explicit-transaction work, including reopen.
- Repeated stepping while an insert's completion is pending performs no second
  insert; completing the I/O resumes and commits exactly one effect.

Before implementation, the new SQL tests reproduced native-pager access from
named savepoints and RETURNING, and a missing transaction after one reader
finished. Two initial test assumptions also needed correction: a completed
I/O-yield token reports Yield, and finalizing RETURNING must keep its already
completed writes. The latter is independently checked against SQLite 3.50.4 by
[`returning_finalize.c`](../../../scripts/sql/oracles/returning_finalize.c).
The oracle prepares INSERT RETURNING, steps one row, finalizes, commits the
explicit transaction and verifies all inserted rows remain. The pending-insert
cancellation test uses a real incomplete Completion rather than RETURNING as
an approximation of an unfinished write.

| Check | Result |
| --- | --- |
| Logical model suite | 14 passed, no failures |
| Native core suite | 1,870 passed, nine ignored, no failures |
| Upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 97.10 seconds |
| SQLite 3.50.4 finalization oracle | Passed with the pinned source identity |
| Formatting | All four changed Turso files pass rustfmt |
| Fresh source replay | Three-patch series applies and verifies in `/build/turso-replay-1c` |

All three Turso suites used the final patched tree recorded above. Corpus
selection and exclusions match the baseline. Raw logs remain under
`/var/tmp/mako-turso-sql-build` on the host; checksums and relative paths are in
[logical-lifecycle-logs.sha256](logical-lifecycle-logs.sha256). Failed initial
runs are retained. Mako runtime/protocol code was unchanged, so this checkpoint
did not repeat unrelated storage or proof gates.

## Next checkpoint

Phase 1d must close remaining persistent backend dispatch paths and review the
native backend contract. Include attachments, TEMP tables, maintenance, raw
page/WAL access, blob operations, specialized indexes and extension hooks.
Unsupported operations must fail before changing storage while their complete
implementations remain in the compatibility plan. Failure during rollback or
commit, transaction mode semantics, and durable outcome resolution still need
shared Mako contract and real-adapter qualification.

Mainline was fetched at the phase 1b checkpoint and remained
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`. The merge reported already up to date.
