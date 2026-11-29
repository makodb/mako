# Deferred savepoints and failed writers

This phase 2d frontend checkpoint extends
[transaction-state.md](transaction-state.md). It preserves a logical reader
when a sibling autocommit writer fails or is abandoned, and lets savepoints
remain deferred through schema preparation. The backend remains an
instrumented model. Native Mako qualification is still required.

The sixth patch is
[`0006-defer-logical-savepoints-and-preserve-readers-on-abort.patch`](../../../dependencies/turso/0006-defer-logical-savepoints-and-preserve-readers-on-abort.patch).
The six-patch tree is `91db7d2b2afd5b0eda9899b70466f90f230eaf22` at the pinned
Turso revision `a574b02af3fd637a620b62525c6b62250c887654`.
Patch SHA-256: `434e8420a874de8be632b31939aee3b1b6731073f7392443460c46f45ed0deb3`.

## Deferred savepoints and schema

SAVEPOINT without a storage transaction now creates a connection frame with
no backend mark. Preparing SQL may temporarily read the catalog, but those
schema probes do not materialize the user's marks or retain their snapshot.
The first actual Transaction instruction creates pending backend marks.
After its schema cookie is validated, it fixes the saved schema for those
marks. A reparse in progress cannot publish a partially rebuilt schema into
them. RELEASE and ROLLBACK TO also work before any backend mark exists.

The probe guard stays active through schema reads and their completion, and
clears on errors. Existing marks keep their identities across a schema probe.
This distinction matters because the schema loader itself runs SQL statements.
An initial implementation materialized user marks during that internal work
and then discarded them when the probe committed. The regression caught the
missing mark; the failed log and destructor-panic trace remain available.

Two added tests follow the pinned SQLite oracle. One connection opens a
SAVEPOINT, another commits ALTER TABLE, and the first SELECT sees the new
column. Rolling back to the savepoint preserves that committed schema. The
second history prepares SELECT before ALTER TABLE but steps it afterward.
Reprepare returns the new columns, and rollback still retains the correct
schema. The SQLite oracle also checks that preparing the statement leaves
`sqlite3_txn_state` at NONE.

## Failed and abandoned writers

`Session::rollback(keep_read_view)` distinguishes discarding a writer's effects
from releasing every reader on the connection. A true flag restores the
original read view, including effects from earlier committed writes on the
same connection. It discards savepoints and releases write reservations.
Uncertain commit ownership still forbids a compensating rollback.

An ordinary failed or abandoned autocommit writer uses this mode when sibling
readers remain. Whole-transaction conflict handling, explicit ROLLBACK policy
and errors that invalidate the transaction retain their separate cleanup
paths. The logical connection restores its saved schema and remains in Read
state. The program records backend rollback failures instead of treating that
cleanup as successful; complete SQL outcome mapping remains pending.

The model keeps a write-start image to test this contract. A multirow UNIQUE
failure leaves no partial rows and preserves the sibling reader's snapshot
across a later external update. Another test suspends an INSERT on incomplete
I/O after its first private effect, then drops the writer. Its partial rows
vanish, while the reader still sees its old rows and an earlier committed
insert on the same connection. A fresh read after that reader closes observes
the external update.

These are model copies, not a proposed whole-database buffering strategy for
Mako. The native implementation must satisfy the same behavior with bounded
staging and retained storage views.

## Qualification

All checks used the fixed six-patch tree and Rust 1.97.1 in the build container.

| Check | Result |
| --- | --- |
| Logical model | 26 passed, no failures |
| Native Turso core | 1,870 passed, nine ignored, no failures |
| Upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 96.89 seconds |
| SQLite 3.50.4 oracles | Lifecycle, retained views and all nine transaction-state histories passed |
| Formatting | All seven changed Turso files passed rustfmt |
| Fresh source replay | Six-patch series applied and verified in `/build/turso-replay-2d-cleanup` |

Commands use `SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh` with
`model`, `core`, `conformance` and `oracle`. Corpus selection and exclusions
match the baseline. Mako runtime and protocol code were unchanged; their gates
were not repeated. This qualifies frontend/model behavior, not a Mako SQL
adapter. Raw logs remain under `/var/tmp/mako-turso-sql-build`; relative paths
and checksums are in [state-cleanup-logs.sha256](state-cleanup-logs.sha256).
The latest mainline fetch remained at
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

## Next work

Reprepare while sibling readers are active still needs a dedicated history.
Turso's generic autocommit reprepare cleanup can release connection-level
state, so that path must be checked against the retained logical view.
Explicit IMMEDIATE/EXCLUSIVE reservations, stale upgrades, active-write
ROLLBACK and cursor invalidation, cleanup failure mapping, and the real Mako
adapter remain required before phase 2d passes.
