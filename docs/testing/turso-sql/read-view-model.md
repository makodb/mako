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
installation and restore it before serving after recovery. No SQL or distributed
read-view API uses this new storage capability yet.

## Runtime work next

Bind each capture/check reply to its attempt, owner and routing context. Capture
all relevant participants before checking any, and withhold SQL rows until all
checks pass. Masstree needs qualified historical visibility and retention too.

The runtime currently abandons inactive executing participants after 30 seconds.
A pinned SQL view needs explicit lifetime management, including idle connections
and failures. Read-only completion needs a checked no-writes path for a certified
historical view. Validating against the latest rows would incorrectly reject
reads merely because subsequent writers committed. Writing attempts must retain
the existing global lock/validation and durable decision protocol.
