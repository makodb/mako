# Automatic completion of abandoned sessions

Each `RuntimeBackend` now owns one cleanup thread. It visits pending coordinator
slots in round-robin order, claiming at most one per one-second tick. Resolution
uses the saved transaction ID and the existing authoritative completion path.
It does not execute a transaction body. An unavailable participant or missing
registration leaves the slot pending and retains its pins. The existing RPC
deadlines bound each call; a round's duration also depends on membership size.

The worker holds a weak runtime reference while idle. Dropping the backend
stops and joins it. Live sessions keep their existing shared runtime ownership.
There is no thread per failed transaction or unbounded retry queue. Explicit
resolution and background resolution claim the same slot under the same mutex.
An overlapping explicit resolver can receive Busy and retry that resolution.

A finishing state separates a terminal body from an owner thread that has
actually been joined. Background recovery cannot claim that state. Both normal
session completion and failed startup publish Pending only after joining their
owner. This prevents a recovery worker from releasing a slot while the old
session can still overwrite its state. A recovery guard restores Pending on
unwind; failed resolution never releases the slot.

The before-fix history dropped a captured view while its remote owner was down.
After that owner restarted, the pin still had not drained after the test's
15-second recovery deadline. The log is `mako-cleanup-worker-before-01.log`, and
the failed fixture remains at
`/tmp/mako-kv-history-238109-1795943330605310967` inside the build container.

That same history now passes without calling `resolve`. It reserves every other
coordinator slot, verifies that unavailable cleanup remains fenced, restarts the
owner, then observes the old epoch drain and the exact slot become reusable.
Neither participant exposes abandoned writes.

A second controlled history saves Commit and drops its reply, then pauses the
command owner before it returns. After two cleanup intervals, its slot remains
unavailable. A different transaction overwrites both rows. Releasing the owner
allows automatic recovery to complete the original Commit and free its slot;
both later values remain intact. The pause is exact-attempt, bounded, released
on guard drop, and absent from production builds.

All 28 KV histories and all 30 Rocks API integration cases passed in fresh
processes. The latter include ownership after dropping API handles, reopen,
process crash, remote conflicts, migration, dynamic membership, replicated
failover and large values. Six optional Masstree regressions also passed through
the same runtime. Those six qualify existing Masstree transaction behavior;
Masstree retained views remain required before the phase 4 two-engine exit.

Strict `mako-kv` Clippy passed with and without test hooks. All eight production
executables were rebuilt with Rocks-only dependencies and passed the dependency
and symbol audit. The unchanged audited Masstree archive supplied the optional
engine tests.

The fixed-source upper gate passed all 79 stages in 207.817 seconds under its
unchanged 300-second deadline. All 317 source fingerprints match. It passed
190 distributed STO, 36 workspace and 30 sharding cases, retaining all 53 protocol
proof obligations and semantic controls. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T091442-t0t9hgmx/report.json`.
Logs and the report are recorded in [cleanup-worker-logs.sha256](cleanup-worker-logs.sha256).

Commands in the pinned build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Phase 2c's Rocks staging, cursor, queued-operation and cleanup gates have passed.
SQL transaction-state mapping follows. In particular, the current logical
Turso path delays a writer's commit behind sibling readers. The pinned SQLite
oracle commits that writer at its own statement completion and keeps the read
cursor alive. The SQL adapter must implement that distinction; these KV checks
do not claim SQLite statement compatibility or SQL execution on Mako.
