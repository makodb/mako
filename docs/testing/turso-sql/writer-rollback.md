# Rollback with an unfinished SQL writer

Logical SQL connections now allow ROLLBACK and ROLLBACK TO while a write
statement remains open. Previously, both operations returned busy. SQLite
permits them and distinguishes buffered results from writes still in progress.

A connection rollback counter records which writes have been undone. The
executor records that counter when a statement starts writing. A suspended
writer whose counter is stale returns SQLITE_ABORT_ROLLBACK before executing
another instruction. It cannot resume an earlier mutation or open a new cursor
and continue writing into the restored transaction.

RETURNING already buffers its results before delivering the first row. Those
rows remain readable after rollback, as they do in SQLite. Finishing, resetting
or dropping the statement releases its old savepoint ownership without
restoring writes, schema or foreign-key counters. Pending index-method work is
discarded. The last statement can release its retained read view; it cannot
release a sibling's view or roll back work that survived ROLLBACK TO.

COMMIT, SAVEPOINT and RELEASE still return busy while a writer remains active.
The native pager/MVCC guard is unchanged. Mako supplies synchronous KV calls
behind this logical frontend. The logical backend contract now explicitly
requires rollback to settle or cancel accepted mutations before returning.
An asynchronous backend must meet that contract before using this path; a
pending commit must retain its original outcome and identity.

## Reproductions

The independent SQLite 3.50.4 oracle and both integration layers exercise:

- Twelve cases combining whole rollback or ROLLBACK TO, with or without DDL,
  and consuming, resetting or finalizing a buffered RETURNING statement. They
  check restored rows, remaining buffered rows, transaction state, busy guards,
  changes/total_changes and a subsequent committed write.
- Four cases combining rollback type and an earlier deferred foreign-key
  violation. A trigger writes an audit row for every inserted row. Rollback
  restores both tables; a prior violation still rejects COMMIT until corrected.
- Four additional logical-model cases pause an insert after a private effect,
  roll back, and then either resume or drop the old writer. Resumption reports
  SQLITE_ABORT_ROLLBACK. Cleanup preserves earlier savepoint work and permits a
  later write. These model I/O schedules are separate from the native cases.

Both original model cases and the native RETURNING matrix failed before the
fix with `StatementsInProgress("cannot rollback transaction")`. The native
failed fixture remains at `/tmp/mako-kv-history-643590-1795961000200736706` inside
the container. The first implementation compile failure is also retained.
It used equality on a savepoint enum without PartialEq and nested mutable
borrows in the halt path; both were corrected before passing runs.

The next work is cancellation and interrupt semantics. In particular, an
interrupted SQLite writer rolls back its whole explicit transaction, while a
read-only interruption preserves preceding writes. Completed-reader write
upgrades, IMMEDIATE/EXCLUSIVE reservations, broader error histories, Masstree,
distributed SQL recovery and full application API compatibility remain open.

## Qualification

The eleventh patch produces Turso tree
`947d6bc9318bb743ac4998d30af513252cf28c41`. A fresh checkout in
`/build/turso-replay-11` accepted and verified all eleven patches. All 45
source-manifest inputs matched after qualification.

- All sixteen new SQLite oracle cases passed, alongside the existing lifecycle,
  read-view, transaction-state and schema-rollback oracles.
- The complete logical model passed 36 tests.
- Native Mako SQL passed all 24 cases, and all six differential entries passed
  afterward, each in a fresh process.
- Turso core passed 1,870 tests with nine existing ignored tests.
- The unchanged SQL corpus passed 23,360 tests with 873 skips in 99.93 seconds.
  Snapshot-only selection and exclusions match the pinned baseline.
- SQL Clippy and affected-file formatting passed. The CLI gate passed its
  error-classification unit test, eight process histories with test hooks and
  seven normal production histories, plus strict Clippy and its dependency audit.

Run directories under `/var/tmp/mako-turso-sql-build` are
`runs/20261129T141328-OMJcKH` for the model,
`runs/20261129T141340-7GDqMr` for core,
`runs/20261129T141454-IHB78z` for the corpus and
`runs/20261129T141521-L90g2e` for the CLI. All raw logs, including failures, and
source identity are hashed in [writer-rollback-logs.sha256](writer-rollback-logs.sha256).
The native/corpus distinction matters: the corpus runs Turso's ordinary storage,
while the Mako histories exercise the logical backend. No KV, transaction
protocol, physical engine or Rocks implementation changed in this checkpoint.

Commands ran inside the worktree's build container with Rust 1.97.1:

```sh
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh model
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh core
SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/target CARGO_BUILD_JOBS=8 bash ci/sql.sh conformance
python3 scripts/sql/build_sqlite_oracle.py --output /build/sqlite-schema-rollback-oracle --check-lifecycle --check-read-view --check-transaction-state --check-schema-rollback --check-writer-rollback
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
export MAKO_SQLITE_DIFFERENTIAL=/build/sqlite-oracle/sql-differential
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test differential
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql --features test-hooks --all-targets --no-deps -- -D warnings
bash ci/sql.sh cli
```

## Pager rollback follow-up

After patch 0123, the standalone frontend still rejects an explicit ROLLBACK
while a RETURNING writer remains open. Eight retained sibling modes reproduce
128 observations: six modes match SQLite and two retain the earlier rollback
mismatch. Every observation is identical to the captured text64 baseline.
These standalone results are separate from the logical Mako qualification above.

A new fixture covers INSERT, UPDATE and DELETE RETURNING on ordinary and TEMP
tables, then drains, resets or finalizes the writer. Half the cases start a new
transaction and attempt another write before closing the old statement. SQLite
3.50.4 release and debug builds agree on all 36 observations. The integrated
frontend differs in every case because it refuses the rollback.

An isolated draft in `/build/turso-writer-rollback-draft` allows pager rollback
and advances the existing writer invalidation counter. It retains the MVCC
guard and updates the old WAL test that expected BUSY. Its first C comparison
finishes all 44 cases and 164 observations. All 128 old sibling observations
and the 18 cases without successor writes now match SQLite. The other 18 cases
still reject the new write: the old statement remains in the active-writer
count after its transaction has been undone. All processes exit normally.

This first draft remains preserved and unintegrated. Its compatibility gate
is false. The original failures, source, captured library and all mismatches
are retained in the manifest.

The next draft tracks rolled-back SQL writers separately from writers that can
still mutate data. Registration, rollback and cleanup share a counter lock.
COMMIT still counts every open writer. Successor statements may share journal
references retained by invalidated statements; cleanup of the old statement
cannot release the successor's savepoint. An earlier version fixed admission
but still returned BUSY at journal acquisition. Its complete source and library
remain available.

This admission draft passes 98 C cases with 218 observations and another
18 cases with 144 observations across three rollback generations. Rust checks
pass 1,895 core tests, 18 binding tests and strict binding lint. The integration
selection passes 543 of 544 cases. The remaining native-extension test still
expects ROLLBACK to return BUSY. The C regression selection passes 103 of 106
cases, with 1,862 observations. Three BLOB-open contexts time out at the unchanged
180-second limit. These are standalone pager tests; their successful native
Mako counterparts do not close the standalone failures.

A file-backed comparison exposed a persistence bug in that admission draft.
After rollback, a successor autocommit INSERT returned success, but closing the
old RETURNING statement left the new transaction unfinished. A second connection
never saw the row, and reopening the database lost it. All three explicit
transaction variants matched SQLite; all three autocommit variants differed.
SQLite release and debug builds agreed on all 30 observations.

The completion draft retires the old write mark, then completes any successor
implicit transaction through normal Halt. Writer and logical-journal counts
still decide when it can commit. Normal completion retains deferred foreign-key
checks and commit error handling. Its first version also took this path when
no transaction remained, which lost SQLite's change-counter publication in
22 of 122 cases. That source, library and every mismatch are preserved.

The corrected completion draft passes all 122 cases and 392 observations.
Another 24 file-backed cases add 144 matching observations for live readers,
deferred foreign-key failure and statement constraint errors, with one or three
old writers. Each case checks another connection and a complete close/reopen.
The tests compare immutable results from both SQLite builds. The maintained
draft is `/build/turso-writer-completion-draft`; no new patch is integrated.
Suspended native callback writes and broader Rust, logical and native
qualification remain required.

A separate commit-hook fixture produces matching SQLite release/debug results
but cannot link against Turso. `sqlite3_commit_hook` and `sqlite3_rollback_hook`
remain missing APIs. Its linker failure is retained; the transaction fixture
above does not claim hook coverage. Mainline check 116 fetched `origin/mako-dev`
at `5f36c3724663a60540a3df29ffc55f6249da082b`, already an ancestor of this branch.

The completion candidate's broader Rust run passes 1,895 core tests, 18 binding
tests and strict binding lint. A new virtual-table test exposes a separate
failure: an INSERT suspended inside a scalar callback resumes after ROLLBACK
and reaches Done. The other 544 selected integration cases pass. The independent
callback draft checks writer invalidation before VUpdate invokes a C or native
mutation callback. It passes that new regression and all 545 selected integration
cases, all 1,895 core tests, 18 binding tests and strict binding lint. Its captured
C library also matches all 146 cases and 536 observations. The original failed test and
captured binary remain available. A replacement-script assertion stopped before
editing source; the corrected script changes only VUpdate.

All three BLOB context timeouts also reproduce with the captured integrated
UTF-16 library at the same 180-second bound. They remain open baseline failures.
Native qualification is prepared for
247 fresh-process cases per engine, including 2,279 C observations and two full
participant restart histories. Each restart history covers twelve combinations
of cleanup method, writer generations and successor transaction type. Those
native tests are in progress. The unchanged standalone SQL selection passes
24,496 cases with the same 874 skips. Its source hashes remain unchanged.

All 146 focused C cases also pass with ASan, UBSan and leak checks on the
fixtures, against both SQLite and the captured candidate. These 292 runs
match 536 observations per implementation. The database libraries themselves
remain uninstrumented.

An additional fixture checks old and successor writes across main, TEMP and
attached databases. It compares explicit and autocommit successors, all three
cleanup methods, separate readers and complete file reopen. SQLite release,
SQLite debug and the captured candidate agree on all 54 cases and 270
observations per implementation. An independent frontend/provider copy now
maintains the fixture and its 54 native modes, along with the corrected SQL
transaction reference. Its 108 additional C fixture runs pass ASan, UBSan and
leak checks against SQLite and the captured candidate. The libraries remain
uninstrumented. A scoped formatting check fixes two new Rust hunks and proves
complete rustfmt-normalized equality; existing unrelated formatting is retained.
Native coverage of this fixture remains pending.

The first native launcher stopped at test-name validation after three successful
build steps. It generated the wrong names for eight existing numeric-hyphen
modes. No Mako case or history ran in that attempt. The corrected launcher reads
identifiers from the maintained Rust macro, verifies source and binary hashes,
and uses cloned reference fixtures. Its two RocksDB participant-restart tests
pass. BLOB-open contexts then reproduce the standalone timeout pattern; the
native campaign is still running, and every failed history remains retained.

Source inspection found that `sqlite3_blob_open` keeps the diagnostic mutex while
schema loading creates internal C statement handles that lock the same mutex.
The independent `/build/turso-writer-blob-schema-draft` releases that mutex while
the engine runs, retaining API admission and the owner guard as preparation does.
This correction is not yet qualified. A debugger attachment attempt was refused;
it provides no runtime stack evidence. Validation is queued after the unchanged
native campaign: 335 standalone C cases, allocation and lint checks, then 338
native cases per engine. The original failures remain open until the correction
passes. Full SQLite compatibility remains incomplete.


The ordinary overlapping-writer gap has a separate reference follow-up. An
isolated build of SQLite's upstream RETURNING correction passes all 184 cases
and 304 observations in both release and debug configurations. Both captured
frontend candidates still return BUSY in all 24 new file-backed modes. The
maintained oracle is unchanged, and all three pinned-debug assertions are
retained. See the [live-writer investigation](window-callbacks.md#open-compatibility-work).
This does not change or qualify the active rollback/BLOB candidates.

The RocksDB batch has now finished all 247 cases: 242 pass and five fail. Three
failures are the retained BLOB-open timeouts. The other two are
`writer-completion-transaction/1-0-1` and `/1-0-3`. In both, draining the old
writer commits the successor, but resetting that finished writer makes a paused
SELECT fail. The expected three remaining rows become zero, with SQLITE_ERROR
from step and finalize. Full reopen still finds the committed four rows and
sum 150. The failed histories remain untouched. Masstree qualification is still
running, so this is a per-engine result rather than a terminal campaign audit.
`sql-writer-native-rocksdb-partial-audit-01.json` verifies all 247 results and
2,270 captured C observations against 2,279 expected observations. The three
timeouts account for the nine missing observations. The audit records
compatibility failure and retains all five failed histories.

A fresh RocksDB diagnostic uses the captured library and an isolated port range.
It preserves the SQL and adds only stderr output after the reader step. The
failure reproduces with `Internal error: logical transaction has not begun`.
Source inspection identifies a completion flag that remains set after Done;
reset consults it and claims cleanup of the retained sibling view. The proposed
correction clears that flag at the interpreter's Done boundary, retaining it
across I/O waits. `sql-writer-retained-reader-diagnostic-01.json` captures the
diagnostic, source, binary and new failed history.

A second fresh history changes only cleanup timing: reset and finalize wait
until the paused reader finishes. With the same library and SQL, all five
observations now match SQLite, including all three remaining reader rows.
`sql-writer-reader-diagnostics-audit-01.json` verifies both diagnostic records,
the precise source difference, captured outputs and the original failed history.
This control supports the cleanup diagnosis; it is not a production correction.

The independent `/build/turso-writer-reader-draft` now reproduces the
drain-then-reset regression and fixes it by clearing the completion flag after
Done. The three tests cover drain/reset/drop, one or three rolled-back
generations, and a successor commit that can yield. The baseline fails exactly
the drain/reset test; all three pass after the fix. The affected suites pass
548 unique integration cases, 1,895 core tests with nine existing ignores,
18 binding tests and strict binding lint. The live-writer prototype receives
this correction and passes all 519 C cases with 3,127 observations. Its wider
qualification remains open. Neither draft is integrated.

The reader delivery queue now follows the reader Rust gate and the independent
live-writer C comparison. It requires the reader gate to pass, then prepares a
provider copy and runs 335 C cases with 2,823 observations, six allocation-failure
cases, PostgreSQL compilation, core lint, the unchanged standalone corpus and
338 native cases per engine. A live-writer prototype failure does not qualify or
disqualify the separate reader source. All 335 C cases pass with 2,823 matching
observations. The remaining delivery checks are running or queued.

The December 13 scheduling change preserves the old idle-waiter records and
starts reader frontend checks during BLOB native execution. Their build
directories are separate. Reader native execution still waits for the BLOB
campaign to release the shared ports and native build directory. Collation
qualification now follows reader frontend completion rather than the entire
native campaign. Test drivers, failure expectations and bounds are unchanged.

Review of the waiting BLOB native launcher found that it omitted the C case
identifiers and appended the manifest test inside the suite loop. The repair
preserves the original launcher and verifies all 338 unique identifiers against
the maintained Rust cases before that queued job starts. It changes no frozen
candidate source or running test. The record is
`sql-writer-blob-native-launcher-repair-01.json`.

Disk maintenance replaced seven duplicate RocksDB archive caches with reflinks
to byte-identical copies. Every archive path, byte hash, mode and timestamp stays
available; the active archive was not replaced. No failure history or captured
binary was removed. `sql-native-archive-cache-dedup-01.json` records the operation.
Mainline check 120 found the remote branch already included.

The original native campaign is now terminal. Both RocksDB and Masstree pass
242 of 247 cases and fail the same five cases: the three BLOB-open contexts and
the two drain-then-reset reader cases. Both restart histories and strict owned
lint pass on each engine. `sql-writer-native-failures-audit-01.json` verifies all
494 case results, the source/archive/binary identities and all ten failed
histories. It captures 2,270 C observations per engine against 2,279 expected;
the three timeouts account for the nine missing observations. Its evidence
verification passes while its compatibility result remains false.

The BLOB correction now passes all 335 standalone C cases and 2,823 observations.
All seven BLOB-open contexts match SQLite, including the three former timeouts.
`sql-writer-blob-schema-after-01.json` retains the corrected library, source hashes
and complete results. Six allocation-failure cases, 18 binding tests, PostgreSQL
compilation and strict binding lint pass. Core lint retains exactly its 104
baseline findings. All 670 C fixture executions pass ASan, UBSan and leak checks,
matching 2,823 observations per library. The database libraries remain
uninstrumented. Native validation is running. Reader and live-writer validation
follow those jobs.
At that checkpoint, no rollback, BLOB or reader correction was integrated.
Mainline check 123 found the remote branch already included.

RocksDB has now finished all 338 cases of that native campaign. It passes 336,
including both full participant restart policies, and strict owned lint passes.
The two failed cases are the known drain-then-reset retained-reader cases.
All 335 C cases finish and capture their 2,823 observations; the BLOB context
timeouts from the original campaign do not recur.

`sql-writer-blob-schema-rocksdb-checkpoint-02.json` audits that completed engine
against an immutable campaign snapshot. It verifies every case, captured C
output, source/archive/binary identity and both retained failed histories. Its
compatibility result is false. The first checkpoint audit incorrectly expected
the live campaign to have populated its history hashes, which it only does after
both engines finish. That failed audit remains retained. The corrected checkpoint
uses the same snapshot and captures and rechecks the closed RocksDB histories.
Masstree is still running. A separate read-only failure audit is queued for the
terminal two-engine campaign; it does not require the compatibility checks to
pass and does not rerun SQL.

## Integrated reader correction

Patch 0127 now composes the corrected reader and preceding rollback/BLOB changes
with the extracted frontend model. Patch 0128 adds the separately qualified
collation work. The 128-patch series reconstructs
`f1ee91800d2c3714856ed06f7ef59ddbd80bc62f`; 270 composed logical/model cases,
12 C API/model cases and the 24,496-case standalone SQL selection pass.

The corrected reader's broad native C campaign now passes all 335 C cases and
the fixture-manifest case on each engine. A read-only completion audit verifies
all 674 command logs, the case inventory and four reused focused cases. This
campaign uses the reader candidate before the collation composition. Its original
restart gate passed RocksDB WAL and both Masstree policies but hit an RPC
deadline after the RocksDB rollback-policy restart. The failed transaction is
`0:0:1342924863345933885:1`. A read-only inspection verifies six journal entries
and a durable abort on both participants, with no written rows. It does not
establish why the RPC timed out. No SQL was replayed, and the failure remains
open despite later successful restart tests. The preserved history and journal
records are `sql-writer-reader-restart-history-copy-01.json` and
`sql-writer-reader-restart-journal-inspection-01.json`.
