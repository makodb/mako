# Live Raft membership

Historical worker record for `raft-live-membership` at `64f98c7d9`, based on
`c4c84df1e`. The results below describe that branch and its now-retired service.
Current integration replaces its file WAL/service adapter and adds manager
controls, endpoint recovery and late-join admission. See the
[current plan](../plans/live-replica-membership.md).

At the branch base, the Rust core loaded a fixed voter set during setup.
`raft-host` had no membership API and bound its durable identity to the bootstrap
voter IDs. The
older membership chapter describes deleted APIs that changed only local memory.
It is not evidence of a supported replicated protocol.

## Implementation

- [x] Add typed, versioned membership log records and public leader-only APIs for
  adding a learner, promoting it, and removing a learner or voter. Expose the
  committed membership and its log index through status.
- [x] Commit one change at a time under the old configuration. Require a
  committed entry from the leader's current term before admitting a change.
  Apply committed membership synchronously before processing another protocol
  event. Reject a second change while any configuration entry is uncommitted.
- [x] Replicate learners without giving them election, commit, or read-quorum
  credit. Require exact catch-up before promotion. Keep stable node IDs and
  reject reuse of a removed ID. Refuse removal of the last voter.
- [x] Update transport connections and voter progress at runtime. Invalidate
  outstanding read authority and RPC correlation when membership changes.
  Fence removed nodes' campaigns and votes; step down a removed leader.
- [x] Recover membership from bootstrap metadata plus committed log entries.
  Include membership at the checkpoint cut in snapshot transfer and recovery.
  Retain the original durable identity while allowing stale seed configuration
  on restart. Distinguish wire versions to prevent mixed protocol operation.
- [x] Exercise expansion, contraction, learner catch-up, concurrent admission,
  leader failure, lost quorum, restart, snapshots, and removed-node fencing over
  real sockets and the durable store. Run the existing host and core tests.
- [x] Document the API, join procedure, compatibility rules, proof coverage, and
  integration limits; correct the obsolete documentation.

Implemented in `crates/raft-host` and exposed through the RocksDB service. Its
peer directory remains fixed for client discovery; `initial_voters` selects the
bootstrap voter set from that directory. The host itself supports adding new
endpoints. Assessment of the old Mako shell found a separate runtime and wire
protocol; it remains fixed-membership. Neither its integration nor a dynamic
membership Verus proof is claimed by this branch. See [usage](raft_live_membership.md).

## Protocol and proof boundary

Use single-voter changes with activation on commit, following the approach
described in [etcd Raft's implementation notes](https://github.com/etcd-io/raft/blob/main/README.md).
Membership records contain complete voter and learner endpoint sets. Learner
changes do not change the voting quorum. Promotion and voter removal change it
by exactly one. The leader must first commit a current-term entry, which closes
the inherited uncommitted configuration prefix before another change.

The existing Verus refinement assumes a fixed configuration. Passing its tests
does not prove reconfiguration. Keep that distinction explicit and test the host
transition boundary without weakening or bypassing the existing proof gates.

## Validation record

Commands, run from the worktree with system RocksDB:

```bash
ROCKSDB_LIB_DIR=/usr/lib/x86_64-linux-gnu cargo test --locked \
  --manifest-path crates/Cargo.toml -p raft-host -p rocksdb-raft-service \
  --features raft-host/test-hooks,rocksdb-raft-service/test-hooks \
  --all-targets -- --test-threads=1

cargo test --locked --manifest-path src/deptran/raft/Cargo.toml -p raft-core

ROCKSDB_LIB_DIR=/usr/lib/x86_64-linux-gnu cargo clippy --locked \
  --manifest-path crates/Cargo.toml -p raft-host -p rocksdb-raft-service \
  --features raft-host/test-hooks,rocksdb-raft-service/test-hooks \
  --all-targets --no-deps
```

The core regression suite passed all 30 tests. Host and service validation includes
six live-membership protocol scenarios and the public service RPC test. The
existing ignored snapshot child-process entry point is invoked by its parent
crash-recovery test.

Two regression tests exposed implementation errors during development. One caught
a heartbeat finishing against cleared round state after singleton reconfiguration;
ticks now end when their configuration changes. The other stranded a surviving
quorum when a promoted learner had missed its commit notification; admitted
learners now persist votes for eligible candidates, while candidates count only
their committed voter set. Both regressions pass after their fixes.

Final validation on 2026-11-27:

- Host: 11 unit tests and 18 protocol tests passed. One snapshot child-process
  entry point remains intentionally ignored as a standalone test.
- Service: 7 configuration tests and 1 real RPC/checkpoint/transaction test passed.
- Core: 30 regression tests passed.
- Clippy completed. The host has no warnings; existing warnings remain in
  dependencies and untouched service code.
- Formatting and `git diff --check` passed.

There are 67 passing tests across these suites. Logs for this worktree are under
`/var/tmp/mako-raft-membership-final-validation.log`,
`/var/tmp/mako-raft-membership-core-tests.log`, and
`/var/tmp/mako-raft-membership-final-clippy.log`.
