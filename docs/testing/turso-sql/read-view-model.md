# Retained-view capture and certification model

The first candidate model passes. The verified `read_view::Round` requires all
participant captures before validation begins, then one successful check for
every participant before it reports ready. Missing, duplicate, out-of-phase or
failed replies refuse the round permanently. Its contracts specify exact member
state changes and require successful admission when the stated conditions hold.

`same_view` requires matching captured/current generations, matching storage
epochs and no outstanding writer. A separate lemma proves that a monotone
generation equal at capture and check is also equal at an intervening common
capture cut. Storage must establish the inputs and retain the actual snapshots;
this module does not supply that implementation.

## History model

The executable history model explores capture and certification against two
successive distributed writers. Each writer locks both participants before
installing either value, installs in either order, and releases each participant's
locks after that participant installs. Reader captures and checks interleave
with these steps. It explores 778 states and reaches 9 successful capture states. Every successful
view equals the state at the last capture and a complete writer state.

The initial model checkpoint explored 672 states and required every installation
to finish before either participant released its locks. Inspection of the native
completion path showed that this was too restrictive. The extended model allows
early release on each installed participant and preserves the same checks.

The model calls the verified predicate and checks the actual Round transitions.
It finds counterexamples when any of these rules is removed:

- Capturing every participant before checks begin.
- Rejecting a changed generation.
- Rejecting outstanding writers during a partial install.

This finite exploration assumes two known participants, monotone generations
and correct lock retention. It does not cover arbitrary topology, overlapping
nonconflicting writers, adapter memory ordering, immutable-snapshot retention,
transport failure, recovery or SQL lifecycle behavior. Those remain concrete
qualification requirements.

## Verification

The bounded upper gate passed all 78 stages in 235.370 seconds, under the
unchanged 300-second limit. Its production protocol proof now verifies 53
obligations. Seven added proof controls reject ignored generation/epoch/writer
facts, an omitted capture barrier, a failed check treated as success, refusal
of every otherwise valid round, and publication before all checks.

The four executable tests passed, including the finite histories and their
semantic controls. The full upper run also passed 183 distributed STO, 16
workspace and 29 sharding tests. Proof/test minima were increased; no existing
proof, control, scenario or dependency restriction was removed.

Report:
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T063516-7zv7p4v0/report.json`.
The recorded source fingerprints identify the initial model checkpoint. Logs, initial
proof syntax failures and the passing proof/gate runs are retained in
[read-view-model-logs.sha256](read-view-model-logs.sha256).

## Storage adapter checkpoint

The shared participant contract now has optional capture/check operations.
Unsupported adapters fail explicitly. Rocks captures the transaction's existing
immutable snapshot and returns its original generation and epoch with current
writer, generation and epoch observations. Repeating capture never refreshes the
snapshot. A stale or busy check returns facts with `is_current() == false` and
leaves the reader usable. Checking after private writes is refused.

The observation reads writer reservations first, then generation, then epoch,
with Acquire ordering and health checks. The native tests force a writer between
these loads in two schedules. One starts and commits during that interval; the
other already holds prepared locks and finishes during it. Both detect the
change, and the latter also records the pre-completion writer reservation.
Reading generation before reservations would admit the latter race incorrectly.
These tests exercise native metadata publication; they are not a weak-memory
model proof.

All 15 native Rocks behavior cases passed in separate processes, including the
two new races and existing checkpoint, recovery, phantom and uncertainty cases.
The shared storage adapter passed both its full conformance case and the new
retained-view case. The latter checks pending writers, a write to an unread
table, an unchanged old point/range view after installation, repeated capture,
and refusal after private mutation. New fixtures retain their files on failure.

Commands ran in the existing build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-rocksdb --features test-hooks --test behavior
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-storage-rocksdb --features sto-rocksdb/test-hooks
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The upper runner passed all 78 stages with all 313 checked source fingerprints
unchanged. It retained 53 protocol proof obligations and all semantic controls;
183 distributed STO, 16 workspace and 29 sharding tests passed. Its report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T070408-fsf6lozp/report.json`.
The runner reported 300.355 seconds including final bookkeeping, with the
300-second command deadline unchanged. Git working-diff capture took 89.770
seconds of that run. This is a passing correctness run with little timing margin.

An earlier run overlapped a native rebuild and exhausted the wall deadline at
`recovery trusts lost RAM progress`. Both reports and their logs remain in
[read-view-storage-logs.sha256](read-view-storage-logs.sha256). No source,
proof obligation, semantic control or deadline changed between the two runs.
The source audit now follows the storage predicate and native fact mapping;
its token checks do not claim a proof of native behavior.

The native capture/check implementation assumes the configured physical table
set stays fixed. SQL schema will be ordinary transactional records within that
set. The distributed runtime must keep prepared write protection until local
installation and restore it before serving after recovery. At that storage-only checkpoint,
no SQL or distributed read-view API used the new capability yet.

## Distributed runtime checkpoint

The shared KV session can now explicitly capture a retained view before data
access. The coordinator enrolls every owner in its fixed endpoint/replica map,
uses the verified Round to capture all of them before checking any, and requires
all checks before returning success. Requests carry the expected physical owner
alongside the existing stream, lease, attempt, term and sequence. Ordinary reply
identity validation remains in place. The owner set cannot grow after capture.
A repeated capture retains the original view.

The native KV command lane sends heartbeats every five idle seconds to the same
participants and endpoints. The receiver still expires abandoned unprepared
participants after 30 seconds. A heartbeat failure poisons the attempt; it never
replaces a lost snapshot. Direct runtime callers own their heartbeat schedule.
SQL BEGIN DEFERRED must delay creation of the KV attempt until first storage
access, since beginning a Mako attempt already captures its local participant.

Read-only completion uses an explicit LockReadView request. Storage must have a
captured, live view with no private writes, and sealing prevents further data
access. Prepare exports no redo. Begin, Prepare, Decide and Complete still use
the existing durable decision protocol. Later committed values do not invalidate
these reads. Physical completion checks the adapter mutation flag and the core's
authoritative write set before releasing read bookkeeping. That release uses
the core's checked cleanup path; it cannot discard writes and report success.
Writing attempts continue to use ordinary write locks and current read validation.

A stale read-to-write upgrade returns Busy before staging the first write and
leaves the old reader usable. The SQL layer still needs to map this to its proper
extended error and qualify write-transaction modes. Ordinary Rocks API calls do
not opt into this new read behavior.

The new wire variants append to existing enums. Golden tests retain the old
Begin, Abort, Lock and Timestamp tags. Deterministic transport tests require the
capture/check ordering and complete membership, reject changed generation,
epoch and writer facts, and retain every peer for cleanup after lost capture or
mismatched check replies. All seven read-view model/delivery tests and both wire
compatibility tests passed.

The real two-shard Rocks fixture passed 11 histories plus its child-process entry
case. Five histories preserve the existing OCC behavior. Six exercise retained
point/absence/range contents after a distributed writer, a stale upgrade that
keeps the reader and stages nothing, a successful writing transaction, refusal
of capture after access, 32 seconds without foreground requests, and a lost
read-only commit reply resolved as the saved Commit. The shared storage tests
also seal a stale but valid read, refuse access after sealing, and reject sealing
private writes.

The unchanged Rocks API regression suite passed all 43 fresh-process cases.
The six optional Masstree cases also passed, covering ordinary transactions,
mixed-engine conflicts, Raft, adoption and crash recovery. All eight Rocks-only
production executables rebuilt and passed dependency and symbol audits. These
Masstree results protect its existing behavior; they do not qualify a Masstree
snapshot implementation.

The upper gate passed all 78 stages in 250.829 seconds under its unchanged
300-second limit. It passed 187 distributed STO, 16 workspace and 29 sharding
tests, with 53 protocol proof obligations and all semantic controls retained.
All 313 recorded source fingerprints match. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T073221-oe50b_j2/report.json`.
Clippy passed with warnings denied for `mako-kv` and `mako-storage-rocksdb`,
including their test targets. The component inventory was refreshed.

Reproduction commands, in the same pinned build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-storage-rocksdb --features sto-rocksdb/test-hooks
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features mako-rocksdb/native-fixtures
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p mako-kv -p mako-storage-rocksdb --features mako-kv/rocksdb-engine \
  --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The optional Masstree run used the same six cases and native archive/link
environment recorded in the shared KV runtime checkpoint. Production builds
followed `cmake/RocksdbRuntime.cmake`. Logs and the upper report are retained in
[read-view-runtime-logs.sha256](read-view-runtime-logs.sha256).

These retained-view results cover Rocks participants. Masstree still explicitly refuses the
optional read-view capability. Capture is eager and costs one retained attempt
plus two requests per configured owner, including owners a query never reads.
An unavailable owner can therefore prevent capture. At this checkpoint partial
installations were covered by the finite history model and native pending-writer
facts. The next section adds controlled native failure and migration schedules.
SQL result delivery, savepoints and
resumable frontend I/O remain later plan checkpoints.

## Native failure schedules

The next checkpoint extends the real Rocks histories beyond the finite model.
A test-only coordinator hook pauses one exact transaction after owner zero's
Complete reply. That owner has installed the saved Commit and released its
locks. Owner one is still prepared with old data and its writer reservation.
A new capture returns Busy and exposes no rows. Resuming completion lets a
fresh capture read both new values. The hook is excluded unless the explicit
runtime `test-hooks` feature is enabled. Its release also runs on test unwind,
and its wait is bounded below the participant idle timeout.

A second case kills and restarts an owned participant process against its saved
data. The original reader fails and cannot capture a replacement view. A new
transaction can write and a fresh reader sees its result. Another case removes
the remote leader from a real three-replica Raft group while its coordinator
survives. The successor retains committed data and serves fresh views, while
the old view refuses further reads. Neither case treats endpoint rediscovery
as permission to replace an existing snapshot.

Both authority-loss cases leave the old coordinator stream fenced when its
lost lease cannot acknowledge Abort. The error is UnknownCommit. An unprepared
attempt has no durable coordinator Begin entry, so ordinary decision resolution
cannot yet reclaim this abandoned session. The tests establish refusal and
continued service on other streams, not bounded reclamation. Phase 2c must
address that resource lifetime without inventing a terminal acknowledgement.

The live migration case opens a retained view, requests movement of a range,
and waits until fresh source admission is observably frozen. The migration is
still pending. The existing view reads its original bytes and commits read-only.
Migration then finishes, routing names the destination, and a new retained view
scans both the stationary and moved rows. No arbitrary delay stands in for the
source admission or migration completion checks.

All 14 KV history cases passed in fresh processes. Both new shared-runtime
cases passed separately. Strict Clippy passed for the KV package and its test
hooks. The first migration build failed on a test assertion that addressed
`RoutedGrant.owner` instead of `RoutedGrant.grant.owner`; its log is retained.

Commands in the pinned build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native \
  --case shared_runtime::retained_kv_view_holds_migration_until_read_only_completion \
  --case shared_runtime::retained_kv_view_refuses_to_follow_a_new_raft_leader
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The bounded upper gate passed all 78 stages in 203.938 seconds under its
unchanged 300-second deadline, including 187 distributed STO, 16 workspace and
29 sharding tests. It retained all 53 protocol proof obligations and semantic
controls. All 313 source fingerprints match. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T075509-gcr59hhg/report.json`.
Logs and that report are recorded in
[read-view-failure-logs.sha256](read-view-failure-logs.sha256).
