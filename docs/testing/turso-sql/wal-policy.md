# WAL-compatible SQL policy and BEGIN EXCLUSIVE

Mako now reports `wal` through `PRAGMA journal_mode` and implements BEGIN
EXCLUSIVE using the same namespace writer reservation as BEGIN IMMEDIATE.
Existing and new readers remain concurrent. This follows SQLite's WAL-mode
transaction behavior. Mako's transaction log and deployment configuration own
durability; no SQLite WAL or local Turso pager persists user data.

The logical provider's journal-policy callback runs when the statement steps.
Preparing a statement does not invoke it. Querying the policy, requesting WAL
again and using an unrecognized mode preserve the current transaction and return
the effective mode. The provider checks its existing uncertainty fence, so a
policy query cannot reactivate a connection after a lost commit reply.

Mako rejects recognized modes that it does not implement: DELETE, TRUNCATE,
PERSIST, MEMORY, OFF and Turso's native MVCC mode. These remain compatibility
work. Logical connections also reject native locking_mode, synchronous,
wal_autocheckpoint and WAL checkpoint controls. Previously some of these
reported or changed the local execution pager's settings without configuring
Mako. Refusal preserves an existing transaction and its writer reservation.

The frontend callback defaults to unsupported for other logical providers.
The model tests record exact query/set requests, return a distinctive provider
value and verify execution timing and transaction preservation. They also
check that native controls remain rejected when a provider implements journal
policy. Native Turso storage retains its existing path.

## Qualification

Three negative native histories failed before implementation: journal query
hit the unsupported guard, locking_mode incorrectly succeeded, and EXCLUSIVE
hit its unsupported guard. Their logs and all three fixture directories remain
available. The focused native tests then passed journal reporting, unsupported
control refusal, concurrent readers, stale upgrade, repeated BUSY retry,
nesting-error precedence, live RETURNING promotion, retained-source successors
and exact-ID resolution without replay. The CLI covers both modes through
commit, reopen and rollback on EOF.

The pinned SQLite 3.50.4 C oracle now runs its six reservation lifecycle cases
for both IMMEDIATE and EXCLUSIVE in WAL mode. It also checks journal queries,
idempotent requests and unknown modes outside a transaction and inside read
and write transactions. Every case passed in the focused run.

The fourteen-patch source reproduces from a fresh upstream checkout, producing
Turso tree `0020574cd0c9960060d56aa413ff7245ea98eca4`. Qualification starts from
Mako commit `603944385242c5d324b293477d946e688a08c40b` plus the frozen source
manifest. All 49 native SQL histories, six SQLite differential cases and 66
shared-KV histories passed, along with the pinned C oracles and strict SQL
Clippy. The CLI passed one unit test, ten process tests with failure hooks and
nine production process tests. Strict CLI Clippy passed, and the production
dependency graph excludes test hooks.

The logical model passed all 43 tests. Turso's core suite passed 1,870 tests
with nine existing ignored tests, and the SQL corpus passed 23,360 cases with
its existing 873 skips unchanged. Formatting and source whitespace checks
passed. All 5,267 frozen inputs matched after qualification, as did 342 inherited
upper-gate inputs and 337 shared source files.

The 45 retained artifacts are hashed in [wal-policy-logs.sha256](wal-policy-logs.sha256).
The adapter, CLI and corpus runs are `runs/20261129T203111-tyG45y`,
`runs/20261129T204024-e8ERB4` and `runs/20261129T203231-EmY2NJ`, relative to
`/var/tmp/mako-turso-sql-build`. Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

The shared protocol, storage and root runtime are unchanged. Their previous
[IMMEDIATE checkpoint qualification](immediate.md) remains applicable; the
source verification also checks its upper-gate inputs and shared source hashes.
The SQL adapter, CLI, logical model, core and full SQL corpus are rerun because
the frontend and SQL-visible behavior changed.

Commands run inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
bash ci/sql.sh adapter
bash ci/sql.sh cli
export CARGO_TARGET_DIR=/build/target
bash ci/sql.sh model
bash ci/sql.sh core
bash ci/sql.sh conformance
```

## Remaining work

Rollback-journal modes need a separate reader-admission contract. SQLite probes
show that fresh EXCLUSIVE refusal releases its candidate, but an existing
reader's failed exclusive upgrade can keep a pending lock that blocks new
readers. An already admitted writer does not strengthen its reader lock merely
because BEGIN EXCLUSIVE is issued. Own retained readers must remain usable
across a successor. These differences cannot be implemented by treating every
exclusive request as the same lock upgrade.

This checkpoint does not close rollback-journal policies, full SQLite
compatibility, Masstree snapshots or distributed SQL recovery.
