# SQL recovery checkpoints

Status: experimental logical checkpoint support is integrated. Both engines
pass the scoped native and corpus checks. Historical RPC failures and full
SQLite compatibility remain open.

The full Mako corpus exposed an unsupported `PRAGMA wal_checkpoint` in
`foreign_keys.sqltest::fk-defer-pragma-resets-after-statements-without-transaction`.
The unchanged captured runner reproduces that failure. The current candidate
passes the unchanged case, including its later foreign-key assertions, on both
engines. The original failing runner and history remain retained.

## Storage contract

Mako already checkpoints its applied storage and protocol state, then durably
retires the covered recovery-log prefix. `Message::Checkpoint` routes this
operation through the participant control service to the local or Raft log
host. SQL must use that operation; adding a frontend WAL would introduce a
second persistence authority.

The implementation adds `Backend::checkpoint_sql(scope)` and a runtime
client operation. It validates SQL table ownership, captures the participant
topology, discovers replicated owners' leaders, and requests each shard's
existing checkpoint. It retains coordinator authority and checks for a changed
managed topology before reporting success. Requests have a shared deadline;
a lost response is not silently resent to another authority.

Each result contains an owner, log index and term. These are independent Mako
recovery cuts. They are neither SQLite WAL frame counts nor an atomic cluster
backup. Maintenance covers whole shards, including shared recovery metadata.
It creates no SQL transaction and must preserve active transactions, retained
readers and caller-private writes. An error may follow completed maintenance
on some shards. It must not claim an unknown SQL commit or authorize replaying
the caller's transaction.

The default backend implementation refuses the operation. The Mako SQL adapter
calls the runtime backend through the logical catalog callback.

## Logical frontend bridge

The preserved frontend `/build/turso-sql-logical-checkpoint-bridge-draft` adds an
opt-in `Catalog::checkpoint` operation. SQL and the C checkpoint API dispatch
through the selected logical catalog. The provider must check its connection
fence and refuse its own open catalog transaction, preserve other connections'
views and private writes, and avoid starting or completing SQL transactions.
The default implementation remains unsupported. The Mako adapter checks its
original fence before maintenance, rejects a selected catalog with an owned
view or writer, and rejects SQLite WAL frame bounds. Other catalogs and peer
connections keep their existing ownership.

These logical catalogs have no public SQLite WAL. Success returns `0|-1|-1`
through SQL and unavailable frame outputs through the C API. Mako recovery-log
positions must not become SQLite frame counts. The SQL path converts Busy to
`1|-1|-1`; storage and authority failures propagate as errors. Bounded native
WAL operations remain separate.

Six model regressions reproduce the prior unsupported behavior and pass after
the bridge. All 226 logical models pass. They cover empty explicit transactions,
owned reads and writes, paused readers, unrelated constant statements, peer
private writes, the direct database API and distinct Busy/storage errors. The
initial test attempt failed to compile because five `StepResult` references
lacked their module prefix; that log is preserved separately from the six
runtime failures. The full model record also retains a copied scope-description
error; its audit verifies the actual 226 passing cases, source and executable
without rerunning or overwriting the original record.

The unchanged C fixture has five modes and 47 observations. Both pinned SQLite
libraries agree on idle calls, explicit transactions, paused readers, peer
private writes and selected attachments. All five modes match on both native
Mako engines, with 47 observations per engine.
PostgreSQL compilation and strict binding lint pass; core lint has the same 104
baseline findings. Owned formatting changes no production Rust bytes.
`sql-logical-checkpoint-bridge-stage-01.json` exports 91 files at tree
`6be6c532dbc3f1bb76ece20c13fd287d80220a31`. The maintained 119-patch series
reconstructs that tree exactly. The 24,489-case full SQL result belongs to the
parent synchronous stage;
this bridge has scoped model and compiler qualification.

The Mako adapter's original native test fails at the unsupported callback.
After the implementation, all twelve selected cases pass on each engine. They
cover idle modes, both journal policies across restart, attached-catalog
ownership, peer readers and private writes, and preservation of the original
commit identity after a lost reply. Production and consumer builds, fixture
compilation and strict SQL/C API lint pass. Strict shared-KV and runtime lint
also pass on the composed backend.

A fresh corpus runner passes eighteen selected occurrences per engine. It uses
the unchanged synchronous, TEMP checkpoint, active-transaction and foreign-key
cases, with no failures, errors or skips in that selection. These checks do not
cover SQLite file-WAL frame counts, remaining recovery faults or the full corpus.

Integration replays all 119 frontend patches from the pinned revision and
checks every captured source hash. It stages nineteen provider/backend files
while retaining the previously qualified C diagnostic and DDL groups. The
[bridge evidence manifest](logical-checkpoint-bridge-logs.sha256) records the
terminal qualification, preflight and verified integration. The first provider
preparation encountered an occupied record name after preparing its private
copy. The old record remained untouched; recovery verified the prepared files
and saved metadata under the new logical-checkpoint prefix.

## Evidence and unresolved failure

The draft is `/build/mako-sql-checkpoint-draft`, based on root commit
`7df2d0841a64c6341306cd10815cd609d7da0141`. Records and captured binaries are
under `/build/logs/sql-checkpoint-backend-*` and the corresponding artifact
directories. Draft source hashes are recorded before each build.

| Check | Result |
|---|---|
| New native regression before implementation | Fails with the default unsupported error |
| RocksDB retained-reader/private-write/restart history | Passes |
| RocksDB ownership refusal and unavailable-peer histories | Both pass |
| First Masstree retained-reader/private-write history | Fails on a subsequent metadata-read RPC timeout |
| Fresh Masstree run with the identical captured binary | All three histories pass; original failure remains open |
| Strict owned KV Clippy | Passes |
| Strict runtime library Clippy | Candidate and unchanged baseline both pass |
| Replicated and local owners, follower refusal, leader loss | Passes the strengthened failover history |
| Managed activation, drain, retirement and manager restart | Passes on both engines in fresh histories |
| Membership changes after topology capture | Both engines return RouteChanged rather than complete success |
| First Masstree managed recovery | Checkpoint passes; subsequent gateway GET times out |
| Replicated prepared Commit and undecided intent | Both histories pass on both engines through leader loss |
| Lost commit reply with all coordinator lanes occupied | Both engines preserve the original identity, fenced export and recovered Commit |
| Final draft strict KV and runtime library Clippy | Both pass |

The original Masstree failure occurs after the first checkpoint returns, at
the second certified metadata read. The error reports a coordinator abort
after an RPC deadline, without the transaction identity. The archived journal
identifies transaction `0:1:11536628144736428463:1`: both owners prepared it;
the coordinator durably chose Abort; both owners recorded completion. This
establishes its decision, not the cause of the lost response.

`sql-checkpoint-backend-recovery-01.json` reopens a copy of the checkpointed
history and resolves that identity twice. Both calls return Abort. The original
history and captured binaries retain their verified hashes; no SQL is replayed.

The original 31-second failing run, source and binary hashes, and durable
history are retained in `sql-checkpoint-backend-after-01.json` and
`sql-checkpoint-backend-follow-01.json`. The read-only WAL inspection verifies
record checksums and reports its scope in
`sql-checkpoint-backend-journal-inspection-01.json`. Fresh passing runs do not
close this failure. The later integration provides experimental support while
this original failure remains a recovery qualification gap.

`sql-checkpoint-replication-01.json` records the replicated check. It preserves
the existing gateway receipt and distributed transaction assertions, adds
checkpoint cuts before and after leader loss, and verifies that a follower
cannot coordinate maintenance. The replicated owner uses RocksDB and the
local coordinator uses Masstree. A failing run retains its data directory.

`sql-checkpoint-backend-stage-01.json` preserves the seven-file patch, source
hashes and qualification records. Its patch applies cleanly to the root
worktree. Passing these checks does not authorize treating the remaining
runtime and SQLite compatibility gates as complete.

`sql-checkpoint-backend-stage-02.json` preserves the expanded eleven-file
draft and its evidence. Managed tests use an empty static peer map, actual
manager changes, and a controlled pause after capturing membership. Joining
and retired shards are excluded; active and draining shards participate. A
changed registry prevents a complete-success result. Recovery uses a fresh
process because stopped migration owners retain their fences in the original
process. The first fixture incorrectly attempted an in-process restart; its
failed history remains archived.

`sql-checkpoint-managed-02.json` passes both RocksDB histories. Its Masstree
recovery child checkpoints successfully, then a gateway GET exceeds its
five-second RPC deadline. Both fresh Masstree histories pass with the same
captured binaries in `sql-checkpoint-managed-follow-01.json`. The original
GET timeout remains unresolved, separately from the metadata timeout above.

`sql-checkpoint-prepared-01.json` preserves prepared Commit and undecided
intent across checkpoint and leader loss on both engines, including unchanged
journal entries. Its first unknown-commit fixture failed before checkpoint
because it omitted joint write admission. The corrected fixture admits all
scopes before native writes; it passes on both engines in
`sql-checkpoint-prepared-02.json`. Checkpointing succeeds while all coordinator
lanes are occupied, does not release the finishing transaction's lane, and
does not alter its original commit identity or revive exported readers.
Restart resolves the saved Commit and reads each committed value once.

The second prepared run stopped at its disk-space guard before lint, after
all selected tests passed. `sql-checkpoint-prepared-02-audit.json` records
that boundary. After verified archival of inactive build-cache executables,
`sql-checkpoint-prepared-lint-01.json` runs only the two outstanding lint
checks. Both pass, with final source hashes matching the test inputs.

## C checkpoint API draft

`/build/turso-checkpoint-api-draft` isolates the C entry-point work from the
Mako storage draft. It starts at frontend commit
`8f233f15a316f3c356fe762394adbc07881d08d2`. The initial C probe found differences
in all eight selected modes; the pinned SQLite release and debug builds agree.
The draft initializes output arguments before rejecting invalid modes, updates
connection diagnostics, honors database names and attachments, reports total
backfilled frames, and refuses an open transaction on the selected database.
It suppresses private execution-pager counters for memory and TEMP databases.
Logical Mako databases still report unsupported.

The first draft matches nine modes in 35 observations. Its four expanded
failures exposed unrelated paused-statement exclusion, missing busy callbacks
and partial frame counts, and FULL returning before obtaining writer authority
when a previous PASSIVE checkpoint had already copied every frame.

The contention draft retains checkpoint ownership during callbacks and passive
fallback. It acquires writer authority for blocking modes even with no work
to copy. Refused waits return partial progress with BUSY, and the pager syncs
and publishes that progress without restarting or truncating the log. Busy
callbacks can inspect the same connection's diagnostics without deadlocking
its inner mutex.

Expanded tests found two restart defects. Restart wrote an unchanged read-mark
placeholder without exclusive ownership and aborted nine C cases. The fixed
placeholder is now checked without writing it. A writer also unnecessarily
upgraded its database-file read lock, preventing WAL reuse while another
database-file reader remained. Restart now excludes WAL readers while keeping
database-file readers' snapshots valid. Finally, the C RESTART operation waits
for WAL readers without resetting the current generation. A later PASSIVE
checkpoint still sees its frames until a writer reuses the log. The existing
internal restart operation retains its previous behavior.

`sql-checkpoint-api-contention-after-05.json` compares the formatted build07
with SQLite: 19 of 26 modes match in 99 observations. Seven modes still fail.
Paused constant and TEMP statements wrongly block a main-database checkpoint.
Five retry modes expose the difference between Turso's eager WAL open and
SQLite's unopened WAL on a fresh competing connection. Separate warmed
competitor controls pass; the cold cases remain required.

The separate 21-mode lifecycle probe agrees between pinned SQLite release and
debug builds. Build07 matches 15 modes. A fresh open, plain BEGIN,
and prepared but unstepped schema-version or user-version pragmas leave
SQLite's WAL unopened. Preparing a constant SELECT, consulting table metadata,
and a schema rollback leave it open. This rules out using only the schema-cache
initialized flag as WAL visibility state. Paused constant and journal-mode
statements also expose the overly broad active-statement exclusion. Results
are retained in `sql-checkpoint-api-cold-lifecycle-01.json`; those cases do not
count toward the 26-mode driver above.

The sequential RESTART tests check a second checkpoint, subsequent WAL reuse,
and old and new reader values. Both fail against build05, while pinned SQLite
release and debug builds agree. The first debug control used a missing library
path; `sql-checkpoint-api-restart-before-02.json` repairs only that path and
runs the missing control. The original candidate failures and setup error are
retained. The earlier aborting implementation and databases are preserved in
`sql-checkpoint-api-contention-failure-01.json`.

`bindings/c/tests/checkpoint_differential.py` is a reproducible driver in that
draft. Its build07 selection includes all 26 modes and returns failure
for the seven open cases. The earlier selected nine-mode check exits with
failure on the original library and success on the first draft. Records are
`sql-checkpoint-api-driver-01.json` and `sql-checkpoint-api-driver-02.json`;
the earlier discovery records retain every mismatch.

`sql-checkpoint-api-qualification-01.json` covers only the first draft.
`sql-checkpoint-api-qualification-02.json` repeats the checks on the formatted
contention and restart implementation. It passes 18 binding unit tests,
1,882 core tests with nine existing ignores, strict binding Clippy, and four
C/C++ header checks. `sql-checkpoint-api-core-clippy-audit-01.json` finds the
same 104 core diagnostics as the recorded baseline, with none added or removed.
Strict core lint therefore still fails.

`sql-checkpoint-api-stage-02.json` preserves the eight-file patch and binds its
source and library hashes to these records. Full frontend SQL, fault and
multiprocess checks of the new API path, sanitizers, native provider checks
and the differential failures remain open. This draft is not integrated into
the maintained frontend patch series.

## WAL visibility and statement ownership

Build10 matches all 60 C differential modes in 261 observations. The expanded
driver includes 35 checkpoint cases and 25 WAL-lifecycle cases. Pinned SQLite
release and debug controls agree on the newly added cases. The earlier failed
comparisons remain archived.

The pager now records when application work opens its WAL. Connection setup's
internal statistics reads do not set that public state, and rollback does not
clear it. This distinguishes an unopened connection from one that prepared a
constant SELECT or consulted schema metadata.

Active statements retain their prepared program's database dependencies.
Reset, finalization, errors and schema reprepare update that ownership. A
checkpoint can proceed while a constant, TEMP or unrelated attached reader is
paused. It still refuses readers of its target database. SELECT uses each
table's own catalog instead of acquiring an extra main-database read merely
to coordinate a secondary reader. Existing internal checkpoint exclusion
continues to use its global statement count.

`sql-checkpoint-api-statement-after-02.json` records the 60-mode comparison.
`sql-checkpoint-api-qualification-03.json` passes 18 binding tests, 1,882 core
tests with nine existing ignores, strict binding lint and four C/C++ header
checks. `sql-checkpoint-api-core-clippy-audit-02.json` retains the same 104 core
diagnostics, with none added or removed. Strict core lint still fails.

`sql-checkpoint-api-regressions-01.json` passes 53 statement-lifecycle tests,
11 reset tests, 20 statement tests, 187 logical-storage tests, 89 external API
tests, 48 native-extension tests and 18 WAL tests. PostgreSQL frontend
compilation passes. The native SQL selection reports 24,464 passes and 873
skips. These are native Turso results, not Mako corpus results.

All five suspended-checkpoint tests fail in that same run. The new execution
guard rejects the checkpoint statement itself when it resumes after I/O.
`sql-checkpoint-api-resume-fix-01.json` preserves the failing source and patch.
The correction passes the statement's retained checkpoint guard into the
execution check, allowing that owner to resume while excluding unrelated
statements. It does not identify persistent ownership by a movable statement
address.

Build11 retains all 60 matching modes in 261 observations. Qualification04
repeats the binding, core, lint and header checks successfully; the core lint
audit still reports the same 104 baseline diagnostics. Regression02 now
passes all five suspension tests. Its 483 passing integration tests include
the earlier groups plus four checkpoint write-failure tests, seven crash
atomicity tests and 41 multiprocess tests. These existing fault and process
tests exercise the internal checkpoint paths. The repeated full native SQL
selection also passes 24,464 cases with 873 skips. Its frozen source hashes
match build11.

`sql-checkpoint-api-sanitizers-01.json` repeats all 60 C differential modes
with ASan, UBSan and leak detection enabled. All 261 observations match. The
linked SQLite and Rust database libraries are uninstrumented; this result
covers the C fixtures rather than library or native Mako sanitizers.

Ten additional tests now call the database-selecting API directly, while
retaining the existing assertions for failed and short writes, simulated
power loss and readers in another process. The four process cases cover
PASSIVE, FULL, RESTART and TRUNCATE, including refused busy callbacks. Their
qualification passes in `sql-checkpoint-api-fault-tests-01.json`: eight
write-failure cases, nine crash cases and 45 multiprocess cases. This includes
all ten new histories and all 52 prior cases. Production Rust and the
differential C fixtures remain byte-identical to build11.

`sql-checkpoint-api-stage-03.json` preserves the sixteen-file patch, updated
README, source hashes, captured library and qualification records. It retains
the failing build10 source and its five suspension failures alongside the
successful correction. It does not mark the draft ready for production
integration.

The draft remains isolated. Native-provider checks, library sanitizers and
the logical Mako checkpoint contract remain required.

## Reprepare allocation failure

The dependency-map review found a reproducible failure. Schema recompilation
took the statement's parameters and reset its execution state before reserving
space for the new database dependencies. If that reservation failed, a bound
`SELECT ?1` changed from `SELECT 42` to `SELECT NULL`.

`sql-checkpoint-api-allocation-before-03.json` injects a real global-allocator
failure at that reservation and reproduces the lost binding. The first two
attempts did not reach their intended allocation; they remain fixture failures.
Their logs do not count as evidence of the production bug.

Replacement now reserves and registers the new dependencies before changing
execution state. A temporary guard retains those dependencies while the old
guard remains alive. The caller installs the new guard after reset succeeds;
dropping an uninstalled replacement releases its registration.

The maintained regression uses the existing `allocation_metric` allocation-site
mechanism to select the real allocation without depending on stack symbols.
It changes a TEMP view from one main-table reader to eight attached readers,
forcing both dependency growth and new result registers. The unchanged fixture
reproduces binding loss against the old transition in
`sql-checkpoint-api-allocation-before-04.json`. The corrected transition passes
in `sql-checkpoint-api-allocation-after-02.json`, including checkpoint cleanup,
preserved parameters, reset, and execution of the new nine-column program.
Run it from the frontend with:

```sh
cargo test --locked -p core_tester --features io_memory_yield,allocation_metric \
  --test checkpoint_allocation_tests -- --test-threads=1
```

Build12 repeats the 60-mode C comparison successfully in 261 observations.
Qualification05 passes 18 binding and 1,882 core tests, strict binding lint and
four C/C++ header consumers. Regression03 passes all 493 selected integration
tests, including the ten direct API fault cases, and PostgreSQL compilation.
The full native Turso SQL run passes 24,464 cases with 873 skips. Core lint
still reports the same 104 baseline diagnostics, with none added or removed.
Sanitizers02 passes the 60 C modes with ASan, UBSan and leak detection; linked
database libraries remain uninstrumented.

Stage04 preserves the nineteen-file patch and verified source identities. It
applies cleanly to the managed frontend but is not integrated. Native Mako
qualification03 uses current provider sources and unchanged fixture bodies.
Two earlier driver setup attempts stopped before Mako cases: the first guessed
invalid names for numeric fixture groups, and the second mishandled inline
declarations. The corrected driver validates every declared suite/mode pair
and reuses the captured RocksDB library and test executable. Neither setup
failure is classified as a Mako compatibility result.

The corrected native run has an unresolved RocksDB timeout in
`c_deterministic_functions_define_generated_columns_and_indexes`. Its
180-second deadline stops after 159 of 192 observations, all matching so far.
`sql-checkpoint-native-ddl-timeout-03.json` verifies a copy of the original
history, including files behind relative RocksDB data-directory symlinks.
The original history and captured binaries remain unchanged. This result
does not identify a transaction decision or timeout cause; the remaining
native cases continue independently.

The final C output and journal modification occur less than one second before
that deadline, so the retained timestamps show progress until the timeout.
Eight smaller DDL groups preserve the full test's 192 observations in exactly
the same order. All groups match SQLite release, SQLite debug and frontend
build12. The full native test remains required, and the new groups still need
native compilation and execution. `sql-deterministic-ddl-groups-01.json`
records the partition and comparisons.

The RocksDB native run also finds failures in the two projection order groups.
An unused expression inside an ordered UNION ALL invokes a callback that
SQLite skips when an outer sort replaces the inner one. Both the integrated
parent frontend and checkpoint build12 reproduce the same failure. Both
SQLite reference builds pass all 110 order-error observations. The original
native histories and binaries are preserved in
`sql-checkpoint-native-projection-failure-01.json` and `-02.json`; the standalone
comparison is `sql-projection-regression-diagnostic-01.json`. This is an open
frontend regression predating the checkpoint draft, not a passing native gate.

Native03 is now terminal with verified unchanged sources and 481 result rows.
RocksDB has the DDL timeout and both projection failures. Masstree has the two
projection failures; its full DDL test passes in 48.28 seconds. Both owned lint
runs pass. The Masstree projection histories are preserved in
`sql-checkpoint-native-projection-failure-03.json` and `-04.json`. The isolated
[compound order correction](compound-order-elision.md) passes standalone
checks and still needs corrected native verification.

After the terminal audit, `sql-record-rejection-provider-01.json` archives all
owned provider inputs before adding the captured record-rejection tests and
DDL groups. Its baseline keeps checkpoint build12 production unchanged.
That baseline is running; neither frontend correction is applied to it yet.

## Remaining work

1. Diagnose the metadata-read and managed recovery GET timeouts. Qualify data
   migration during maintenance and malformed or rejected replies. Preserve
   the original transactions and recovery data; passing fresh histories do not
   close the timeout causes.
2. Add the frontend/provider checkpoint contract, including connection and
   statement lifecycle, attached catalogs, busy callbacks, interrupts and
   error reporting. Confirm that maintenance never commits caller writes.
3. Define SQLite's observable checkpoint modes and counters for logical
   storage. SQLite specifies physical WAL frames; Mako log positions cannot
   be substituted. The SQL journal policy's `wal` name does not create a
   SQLite WAL. Counter compatibility remains an explicit open requirement.
4. Compare C API and pragma behavior with the pinned SQLite release and debug
   builds. Then rerun the original foreign-key failure, the affected corpus
   selections, native engine histories, and recovery checks before integration.

The reference contracts are SQLite's
[checkpoint C API](https://www.sqlite.org/c3ref/wal_checkpoint_v2.html) and
[checkpoint pragma](https://www.sqlite.org/pragma.html#pragma_wal_checkpoint).
Use the pinned SQLite 3.50.4 implementation for differential expectations;
newer documentation can describe modes absent from that release.
