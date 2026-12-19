# SQL transaction state and retained readers

This first phase 2d checkpoint changes Turso's logical backend contract and
its instrumented model. It does not connect SQL to Mako or qualify the native
commit-with-retained-read behavior. Phase 2d remains open.

The fifth patch is
[`0005-retain-logical-read-views-across-writer-commit.patch`](../../../dependencies/turso/0005-retain-logical-read-views-across-writer-commit.patch).
Applied after the first four patches, it produces tree
`a649979a4dd8e3920d0b337939befeef4d35fd20` from the pinned Turso revision
`a574b02af3fd637a620b62525c6b62250c887654`.
Patch SHA-256: `bb103a77f66610a688508be3793cf1266e41869c76ff9db2c011139bf883943b`.

## Required behavior

The SQLite 3.50.4 oracle in
[`transaction_state.c`](../../../scripts/sql/oracles/transaction_state.c)
checks these histories with two connections to a WAL database:

- SAVEPOINT before any access takes no snapshot. The first read observes a
  writer that committed after SAVEPOINT. ROLLBACK TO preserves that read view.
- BEGIN IMMEDIATE excludes other writers while allowing readers. A failed
  competing BEGIN leaves autocommit enabled.
- A statement constraint failure inside BEGIN preserves preceding writes and
  leaves the explicit transaction open.
- A writer finishes and publishes its changes while another SELECT on the
  same connection remains active. That SELECT and new reads on its connection
  retain the old snapshot plus their own committed writes. External writes
  become visible after the last retained reader closes.
- Explicit COMMIT leaves an existing SELECT cursor usable with its old view.
- COMMIT with an active RETURNING writer reports busy and leaves the
  transaction open. Finalizing RETURNING permits a later COMMIT.
- A failed autocommit writer discards its partial writes while preserving the
  original sibling reader and its snapshot.
- A schema change committed after a pre-read SAVEPOINT is visible at the
  first read and survives rollback to that savepoint.

The oracle builder checks the pinned archive, source hash and source identity.
Failed fixtures remain on disk. `ci/sql.sh oracle` includes this oracle with
its existing read-view and RETURNING-finalization checks.

## Frontend changes

`Session::begin(false)` and pre-read savepoints now defer snapshot capture in
the model. At first storage access, earlier marks acquire the captured base
image so rollback cannot refresh the view. The model allows a read-only view
to finish after external writes, matching the retained-view contract.

`Session::commit(keep_read_view)` makes writer completion independent of open
readers. A true flag requires retaining the old snapshot plus the committing
transaction's own effects. Savepoints are cleared. Turso preserves its schema
view and changes the connection state to Read. Native pager and MVCC paths
keep their existing behavior.

A cursor opened inside BEGIN can become the owner of implicit read cleanup
after COMMIT. Its completion or drop releases the view when no sibling still
needs it. A writer's commit flag is fixed across I/O retries. If the last
reader closes during that wait, Turso completes the original commit and then
releases the unused read view as a separate resumable operation.

Four added model histories cover deferred SAVEPOINT capture, writer completion
with a surviving cursor, explicit COMMIT with a surviving cursor, and a reader
closing during a writer's pending commit. The last test pauses both commit and
subsequent read-view release with incomplete I/O completions. It keeps the
finished writer prepared while checking fresh visibility and committed rows.
The model asserts that commit retries keep their original retention flag.

The original three histories failed before the change. Follow-up tests caught
failure to release a reader opened inside BEGIN and failure to release the
view when its last reader disappeared during commit. Failed runs remain in
the evidence directory, including one compile error in the test assertions.

## Qualification

All checks below used the fixed patched tree above and Rust 1.97.1 in the
worktree's build container.

| Check | Result |
| --- | --- |
| Logical model | 22 passed, no failures |
| Native Turso core | 1,870 passed, nine ignored, no failures |
| Upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 99.90 seconds |
| SQLite 3.50.4 oracles | RETURNING finalization, retained views and all eight transaction-state histories passed |
| Formatting | Four changed Turso files passed rustfmt |
| Fresh source replay | Five-patch series applied and verified in `/build/turso-replay-2d-readers` |

Commands:

```sh
SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh model
SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh core
SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh conformance
SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh oracle
```

Corpus selection and exclusions match the baseline. The native core and SQL
corpus exercise Turso's existing storage, while the model exercises the patched
logical interface. Neither establishes SQL execution on Mako. No Mako runtime
or protocol code changed, so unrelated native and proof gates were not repeated.
Raw logs remain under `/var/tmp/mako-turso-sql-build`; relative paths and
checksums are in [transaction-state-logs.sha256](transaction-state-logs.sha256).
Mainline was fetched and remained `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

## Remaining phase 2d work

The model histories for failed autocommit writes with sibling readers and
schema changes after a pre-read SAVEPOINT are next. BEGIN IMMEDIATE and
EXCLUSIVE still fail explicitly on logical connections; their reservation
contract is not implemented by this patch. Active-write rollback and cursor
invalidation, stale upgrades, error mapping and uncertain SQL outcomes remain
part of phase 2d.

Mako must support a committed writer retaining the previous snapshot plus its
own writes, with bounded state, lease maintenance and route protection. Opening
a fresh snapshot after commit would admit concurrent changes and violate the
oracle. The current staged and queued sessions consume their native transaction
at commit, so they do not yet satisfy this new logical contract. Qualification
must include the real adapter, crashes and cleanup before phase 2d can pass.
