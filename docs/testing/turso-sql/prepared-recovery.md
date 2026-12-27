# SQL recovery after a coordinator crash

Sharding recovery now installs the current routing snapshot into the local
transaction admission view before opening admission. A cold restart after a
completed range move exposed the bug: the process routing cache had version 1
while its admission view still held bootstrap version 0. SQL through the
restarted coordinator returned a routing retry even though another coordinator
could read the recovered data.

Bootstrap fetches routing before local metadata authority is available.
`install_snapshot` correctly refuses publication during that interval. Recovery
previously restored the participant but retained the old local snapshot, and
later polls of the unchanged global version did not republish it. Recovery now
pairs the current cache with the recovered participant before publishing
admission. Existing retained views, ownership checks, prepare protection and
transaction decisions keep their existing contracts. The production change is
in `src/cluster/runtime.rs`; it adds no SQL-specific routing path.

## Histories

The coordinator-crash history moves index objects to owner 1 while table and
catalog objects remain on owner 0. A SQL transaction coordinated by owner 1
increments a row, changes its unique-index key, creates a table and inserts a
single marker. The existing completion pause stops after owner 0 installs
Commit. Test-only journal inspection confirms the saved Commit decision, both
members, owner 0's completed outcome, and owner 1's prepared rows with no local
outcome. The test then kills coordinator 1.

A fresh SQL read while owner 1 is unavailable must fail before returning rows.
After reopening the original durable directory, resolution completes the same
transaction ID as Commit twice. Table scans and forward/reverse index scans
agree, the row increment and marker occur once, and both SQL processors see the
changes. A later increment survives another resolution of the original ID.
The SQL write body is never resubmitted. This schedule uses rollback policy so
the fixture's begin observer captures the actual writer ID.

A separate WAL-policy history restarts a processor after a completed index
move, without a pending SQL write. It compares both processes' current routing
with the restarted node's admission view, reads the complete index and performs
a later write. A surviving participant may still cache an RPC connection to
the killed process. A new schema-read completion can then return UnknownCommit
while checking the coordinator's saved decision. The fixture requires zero
returned rows, resolves that original ID as Commit, and verifies that the old
SQL connection remains fenced with no new capture. Only a fresh connection may
read again. It does not introduce automatic SQL or transport retries.

The initial crash and routing failures remain preserved, including the
version-0/version-1 admission mismatch. An initial post-fix run and the first
qualification attempt treated the uncertain schema read as unconditional
success and failed. The revised test handles the existing outcome contract
explicitly. The successful process logs record whether that branch ran.

## Qualification

Each engine passes seven SQL distributed target cases, including the child
entry point, and four production cases with test hooks disabled. Strict SQL
and shared-KV Clippy and production dependency checks pass. The sharding
component passes 75 tests across its executable targets; its native
Clippy check retains existing warnings. Six native migration cases, eight
durable migration/recovery cases and three RocksDB API migration cases pass.
The upper gate passes 116 stages, including its semantic negative controls.
The second qualification run resumed after correcting a Clippy command that
selected the shared KV package through the SQL workspace. Its source hashes
and staged tree remained unchanged; the passing RocksDB SQL tests were kept.
The native migration command also needed the target's `native-storage` feature
name. Its first invocation ran zero cases and the runner rejected it; the
corrected command ran all six. No passing target was repeated for either
command correction.

The frozen implementation tree is `8920161102e4fcd91a13d88215b12a0f2cb8dfe0` over `702c39fb7e941759f767e2165413f95a0e4fc72e`. Turso remains at the
19-patch tree `031524f8981e909bab945e17e7641671f697f5a8` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Final source hashes match the
qualification inputs. The [artifact manifest](prepared-recovery-logs.sha256)
records commands, source copies, test results, process logs, original outcome
identities and hashes of the preserved durable fixtures. Build artifacts live
under `/var/tmp/mako-turso-sql-build`; durable fixture paths are recorded in
the checkpoint JSON inside the build container.

No engine, wire/journal format, commit algorithm or Turso code changes. Full
native SQL, CLI, Turso core/model/corpus and physical sanitizer campaigns were
not repeated for this routing change. This covers one coordinator crash during
partial commit installation and a cold restart after a completed migration.
The following checkpoint covers loss of a remote prepared participant.
The final section covers a crash before the first prepare. Interrupted SQL
migration, active cursor partitions and cancellation, and full SQLite
compatibility still need further work.

## Crash of the prepared index participant

The coordinator on owner 0 stays up. Owner 0 holds the table and catalog.
Owner 1 holds the unique index. The new test changes a row and its unique key,
creates a marker table and inserts one marker in the same SQL transaction.
The test pauses the coordinator after it saves Commit and applies the local
participant's changes. It checks both members in the saved decision. Before
killing owner 1, the test reads its journal in the child process and confirms
the same ID has prepared rows and no outcome.

With owner 1 down, the original COMMIT returns an unknown outcome. Restart
uses the same peer directory. The coordinator resolves the original ID twice
and the restarted participant reports Commit. The old SQL handle still
rejects statements without capturing a new transaction. A fresh connection
checks integrity, compares forward and reverse index scans with the base table
and finds exactly one marker and one increment. The restarted processor reads
the same row through the index. Resolving the original ID after a subsequent
increment leaves that later change intact.

The first RocksDB run reached the crash, then encountered Busy during the
first resolution. Background recovery can claim the same coordinator lane.
The test now allows bounded retries of resolution on the original coordinator
for Busy, TryAgain or UnknownCommit. It checks any returned ID, requires one
for UnknownCommit, and never retries the SQL body. The participant's own
journal supplies independent evidence of completion.

The change is confined to the distributed test and its process fixture.
It uses the existing completion pause, transaction journal and real runtime.
The KV mock does not model crash recovery.

Both RocksDB and Masstree passed all nine distributed target cases,
including the child entry point, in fresh processes. Strict Clippy passed
on the distributed target. To run the suite inside the prepared build
container, select `rocksdb` or `masstree` for `MAKO_KV_HISTORY_ENGINE`
and run the following command.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks,masstree-engine \
  --test distributed --timeout 180
```

The [manifest](prepared-index-logs.sha256) records the guarded commands,
source hashes and fixture inventory. Each retained process directory has
its own command transcript. The inventory includes the before and after
journal observations and hashes of the durable files. The implementation
uses frontend tree `03df998580077e774df36d8356f07350beea7198` from
Mako commit `8096b5e52`. The mainline fetch found no new commits.

## Crash before the first prepare

The first attempt killed the index owner before issuing SQL COMMIT. SQL
returned a transport I/O error with the writer's ID. That schedule did
not establish that the coordinator had registered a distributed transaction.
It remains a separate case for error handling and cleanup.

For a precise boundary, the runtime's existing test hook now supports a
second pause. It fires for one exact transaction after the coordinator saves
the registration and before any prepare request. The test verifies the two
members, no decision and no local participant record. It kills the index
owner and resumes commit. The hook is compiled only with `test-hooks`.

SQL reports UnknownCommit with the original ID. After restart the coordinator
resolves Abort and both journals agree. The index participant has no prepared
rows. The original connection remains fenced. Fresh connections on both
processors read the old key and value. The new table is absent. Integrity
and forward and reverse index checks pass before and after an independent
write. Resolving the original abort again preserves that write.

On each engine the new abort case and the previous commit case passed in
fresh processes with the updated hook. Four shared KV histories per engine
covered lost registration, failure before prepare, reads during partial
installation and export activation after all acknowledgements. Strict Clippy
passed for the distributed test and runtime library. The earlier nine-case
run predates this additional test. The [before-prepare manifest](before-prepare-logs.sha256)
records both schedules, the initial failure and retained fixture hashes.

## Transport loss before SQL COMMIT

The index owner dies after the writer stages a row, a unique key and a
catalog change. There is no coordinator journal entry yet. On the initial
Masstree run, COMMIT returned SQLite I/O error 10 and left the writer active.
The two frontend regressions reproduced the problem without running Mako.

Patch 0155 rolls back the whole logical transaction if commit admission
reports an I/O error. This includes an outer RELEASE. The busy retry path
and recovery after submission keep their existing behavior. With confirmed
cleanup, autocommit resumes, temporary and persistent schema changes disappear
and the connection can write again.

If rollback also fails, the error retains both causes. On the next Masstree
run the test expected a plain I/O error, but the coordinator had recorded
Abort and lost contact with the remote participant. The test now requires
both the original I/O failure and UnknownCommit for cleanup, with the same
transaction ID. The old handle must refuse even a constant SELECT before
and after resolution. After restart the remote journal shows Abort with no
prepared rows. Both processors find the original key and value. No marker
table appears. A new write survives a repeated resolution of the old ID.
Integrity checks and forward and reverse index scans agree with the table.

The shared in-memory KV backend now injects reader exclusion failure and
a lost rollback reply independently. Run the adapter test in the prepared
container with `SQL_BUILD_DIR=/build bash ci/sql.sh dev precommit_io_failure`.
The test took 0.03 seconds after compilation. It checks writer ownership,
transaction identity and both cleanup outcomes. The frontend model initially
let a constant SELECT bypass failed cleanup, then blocked explicit rollback
after the simulated fault cleared. The final model permits that rollback and
continues to reject data access until cleanup succeeds.

All 259 frontend logical tests, 152 SQL and C API component tests and four
selected frontend binding tests passed. Strict lint passed. Both engines
passed the three index failure schedules in fresh processes. The RocksDB,
component and lint runs preceded the final frontend test-only correction.
Masstree and the logical suite ran after it. The
[manifest](early-index-loss-logs.sha256) includes failed attempts, guarded
runs and the retained fixture inventory. The frontend commit is
`8599f5942e4c93acd5c7f09c431f037ceca35146` and the series reconstructs tree
`9518a54092715a698566d6b0e94d7e3039c15cc6`.
