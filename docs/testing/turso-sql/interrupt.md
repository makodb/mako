# Interrupting logical SQL statements

Logical connections now observe a connection interrupt on the next statement
step, including short statements that would otherwise finish before the periodic
check. Interrupting a read-only statement preserves earlier writes and an open
explicit transaction. Interrupting a writer rolls back the whole transaction,
clears its savepoints and deferred foreign-key state, and returns to autocommit.
The writer need not have reached storage admission yet.

The executor handles an interrupt as an operation error during logical cleanup.
A failed rollback retains both the interrupt and the cleanup failure. Accepted
I/O settles before cleanup starts. An interrupt after Halt begins cannot replace
a known or uncertain commit with a claimed rollback. Native pager and MVCC
interrupt behavior is unchanged in this patch.

Resetting or finalizing a buffered RETURNING statement before its next step
observes the interrupt keeps its completed changes. An old RETURNING writer
resumed after ROLLBACK followed by BEGIN still rolls back the new explicit
transaction when interrupted. These behaviors match the pinned SQLite oracle.

## Reproductions

The independent SQLite 3.50.4 C oracle and native Mako histories cover fifteen
cases. Twelve combine explicit or implicit transactions, readers or writers,
and observing the interrupt, resetting or finalizing the statement. They check
rows, changes, total_changes, autocommit, savepoint lifetime and subsequent writes.
Two progress-handler cases interrupt before the statement's first storage
operation. The final case interrupts an old buffered writer after a new BEGIN.

The logical model adds accepted insert I/O with successful or failed rollback,
and four late-interrupt cases combining connection or statement interruption
with acknowledged commit or lost commit reply. A lost reply retains the original
error and the committed row remains visible to another connection.

Before the fix, all four new model tests failed while all 36 existing model
tests passed. The native lifecycle and old-writer cases also failed. The native
runner stops at its first failure, so its second negative run did not reach the
progress-handler case. Failed native fixtures remain inside the container at
`/tmp/mako-kv-history-683363-1795962130999826707` and
`/tmp/mako-kv-history-684144-1795962290629829110`.

## Qualification

The twelfth patch produces Turso tree
`55e6b5ff41f8f5e2fb7257a153879f085dcf7a68`. A fresh checkout at
`/build/turso-replay-12` accepted and verified all twelve patches.

- All fifteen SQLite interrupt oracle cases passed, together with the existing
  transaction-state, schema-rollback and unfinished-writer rollback cases.
- The complete logical model passed 41 tests.
- Native Mako SQL passed 27 cases, the sequential differential runner passed
  six entries, and the shared KV contract passed 46 histories in fresh processes.
- Turso core passed 1,870 tests with nine existing ignored tests.
- The unchanged SQL corpus passed 23,360 tests with 873 skips in 95.23 seconds.
  Its snapshot selection and exclusions match the pinned baseline.
- SQL Clippy and affected-file formatting passed.
- The CLI gate passed one error-classification test, eight process histories with
  hooks, seven normal production histories, strict Clippy and its dependency audit.

These SQL corpus and core checks exercise Turso's ordinary storage. Native Mako
histories separately exercise the logical backend. This checkpoint changes no
shared KV, transaction protocol, physical engine or Rocks facade production code.

The next checkpoint adds completed-reader write upgrades. It must establish
that a replacement transaction sees exactly the original base plus the reader's
own committed changes. A fresh snapshot alone does not establish that contract.
Strong transaction modes, larger records, Masstree, distributed SQL recovery
and full application API compatibility remain open.

All 47 source-manifest inputs matched after qualification. Raw logs and source
identity are hashed in [interrupt-logs.sha256](interrupt-logs.sha256), relative
to `/var/tmp/mako-turso-sql-build`. The run directories are
`runs/20261129T143202-9eAHlA` for the model,
`runs/20261129T143229-6EjZvw` for core,
`runs/20261129T143207-SVFcuX` for the adapter,
`runs/20261129T143319-AcQFiF` for the corpus and
`runs/20261129T143914-jPs7JO` for the CLI.
Mainline was fetched at this checkpoint and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh model
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh core
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh conformance
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 bash ci/sql.sh adapter
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 bash ci/sql.sh cli
```
