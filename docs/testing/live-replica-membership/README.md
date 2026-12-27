# Live replica membership qualification

Qualified on 2026-11-28 in the development container with Rust 1.97.1.
Worker branch `raft-live-membership`, commit `64f98c7d97a3fcd4e45e12542121f700d0800c50`,
was based on the older `c4c84df1e` architecture. Integration uses the current
manager/registry parent `60c09a35d`. The retired RocksDB/Raft service stays deleted.

The integration adds durable manager intents, endpoint reservation, serialized
Raft configuration CAS, startup identity checks, and recovery discovery for
immutable historical transaction descriptors. It adapts the worker's host to
the common RocksDB journal, native seed identity, checkpoint cuts and offline
engine conversion. Explicit core admission fixes late joins after every original
voter has left, through both log replay and snapshot installation.

## Results

| Check | Result | Evidence |
|---|---|---|
| Runtime, RocksDB API and Rust workloads | 159 passed, each in a fresh process | [Native log](native-qualified.log.gz) |
| Raft host | 38 passed; one child-process fixture invoked by its parent test | [Host log](host.log.gz) |
| Raft core, replay and store | 85 passed | [Core tests](core-tests.log.gz) |
| Full pinned Raft specification | 1,917 verified, zero errors | [Specification proof](spec-proof.log.gz) |
| Full Raft implementation | 473 verified, zero errors; all 430 required functions verified | [Core proof](core-proof.log.gz), [audit](core-proof-audit.log) |
| Upper protocol gate | Passed in 156.157 seconds, 32 CPUs, unchanged 300-second limit | [Report](upper-report.json), [log](upper-qualified.log.gz) |
| Strict Clippy | Host, runtime, API and workloads passed with `-D warnings` | [Clippy log](clippy-qualified.log.gz) |
| Component accounting | Inventory and logical tables refreshed; census check passed | [Inventory](../../architecture/component-inventory.json) |

The existing trusted `log.rs:blocks_for` assumption is unchanged. The explicit
core admission methods preserve core invariants. Fixed-membership refinement
does **not** prove the host's dynamic consensus protocol. Membership transitions
have host/process tests; manager admission and completion predicates also have
Verus proofs and semantic negative controls. Peer admission assumes trusted,
non-Byzantine nodes.

The process tests establish that an offline learner does not increase quorum,
promotion intent survives manager checkpoint/restart, copied voter identities
are rejected at learner startup, and leader replacement preserves committed
rows through checkpoint and restart. A separate test crashes a prepared
participant, saves Commit, replaces every endpoint in its saved coordinator
descriptor, then recovers the participant and checks the committed value.

## Failures investigated during qualification

The first concurrent host/native run observed a replicated TPC-C case with
zero commits and 40 definite aborts. Its cause was not established. Six isolated
diagnostic runs passed, as did both subsequent full-suite attempts at that case.
Temporary abort tracing was removed; failure assertions now include child
stderr. The final 159-case run passed without the tracing or competing Raft
tests. The original failure is retained in [this log](native-initial-failure.log.gz).
This is correctness qualification, not a performance measurement.

The new replica replacement test also exposed a readiness race: route lookup
completed before the survivor could execute a transaction. The test now waits
for a successful transactional read, retries only definite aborts, and still
fails on uncertain outcomes or incorrect values. The prior failure is retained
in [this log](native-readiness-failure.log.gz).

## Reproduction

Use the development container and native linkage environment described in the
[development guide](../../developer/development.md). Preserve fresh-process
isolation for native cases.

```sh
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --package mako-rocksdb --package mako-workloads \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine
cargo test --locked --manifest-path crates/Cargo.toml -p raft-host \
  --features test-hooks -- --test-threads=1
cargo test --locked --manifest-path src/deptran/raft/Cargo.toml \
  -p raft-core -p raft-replay -p raft-store --features raft-store/rocksdb \
  -- --test-threads=1
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p raft-host -p mako-runtime -p mako-rocksdb -p mako-workloads --all-targets \
  --features raft-host/test-hooks,mako-runtime/replication,mako-runtime/rocksdb-engine,mako-runtime/test-hooks,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine \
  -- -D warnings
python3 scripts/upper_check.py --cpus 32
```

The full Raft proof used the verifier pinned by the upper gate. Reconstruct
the specification from the base and five patches in `SPEC_VERSION.toml`; every
manifest file hash must match. Export/verify `glr`, import that verified artifact
into `src/deptran/raft/core/src/lib.rs`, and run `scripts/verus/verus_gate.py check`
with `verified_functions.txt` and the unchanged `core_trusted.txt`.

See the [completed plan](../../plans/live-replica-membership.md) and the
[book's administration section](../../mako-book.md#live-replica-membership).
