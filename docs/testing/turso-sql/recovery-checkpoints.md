# SQL recovery checkpoints

Status: isolated implementation under test. Persistent SQL checkpoint calls
still report unsupported. This work does not establish SQLite compatibility.

The full Mako corpus exposed an unsupported `PRAGMA wal_checkpoint` in
`foreign_keys.sqltest::fk-defer-pragma-resets-after-statements-without-transaction`.
The unchanged captured runner reproduces that failure. The later foreign-key
assertions have not yet run successfully in that case.

## Storage contract

Mako already checkpoints its applied storage and protocol state, then durably
retires the covered recovery-log prefix. `Message::Checkpoint` routes this
operation through the participant control service to the local or Raft log
host. SQL must use that operation; adding a frontend WAL would introduce a
second persistence authority.

The private implementation adds `Backend::checkpoint_sql(scope)` and a runtime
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

The default backend implementation refuses the operation. The SQL frontend
does not call the new method yet.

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
close this failure. The implementation is not integrated into the feature
branch's production sources.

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

The initial eight modes and a later attachment mode now match SQLite in all
35 observations. Four expanded modes remain incompatible: paused constant
and TEMP statements wrongly block a main-database checkpoint; contended reader
and writer histories lack busy callbacks and partial frame counts. FULL also
returns success incorrectly if a previous PASSIVE call has backfilled all
frames while a peer writer remains active. The WAL fast path returns before
acquiring the required writer lock. Fixing these cases requires preserving the
checkpoint lock and partial-progress state across busy handling.

`bindings/c/tests/checkpoint_differential.py` is a reproducible driver in that
draft. Its default selection includes all thirteen modes and returns failure
for the four open cases. The selected nine-mode check exits with failure on
the original library and success on the draft. Records are
`sql-checkpoint-api-driver-01.json` and `sql-checkpoint-api-driver-02.json`;
the earlier discovery records retain every mismatch.

`sql-checkpoint-api-qualification-01.json` passes 18 binding unit tests,
1,882 core tests with nine existing ignores, strict binding Clippy, and four
C/C++ header checks. Core lint against its baseline, full frontend SQL,
sanitizers, native provider checks and the four differential failures remain
open. This draft is not integrated into the maintained frontend patch series.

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
