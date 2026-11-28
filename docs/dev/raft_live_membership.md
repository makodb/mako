# Live Raft membership

`raft-host` supports changing a running group's replication factor. Configuration
records are replicated through Raft and recovered from the WAL and snapshots.
The RocksDB service exposes the same operations over its existing JSON RPC.
The older Mako shell in `src/deptran/raft/shell` still has fixed membership.

## Rust API

```rust,ignore
use raft_host::{MembershipChange, Peer, ProposalStatus};

let term = leader.status().term;
let added = leader.change_membership(term, MembershipChange::AddLearner(Peer {
    id: 4,
    address: "127.0.0.1:24004".into(),
}))?;
assert_eq!(added.wait(timeout), ProposalStatus::Applied);

// Retry LearnerNotCaughtUp after allowing replication to make progress.
let promoted = leader.change_membership(term, MembershipChange::Promote(4))?;
assert_eq!(promoted.wait(timeout), ProposalStatus::Applied);

let removed = leader.change_membership(term, MembershipChange::Remove(2))?;
assert_eq!(removed.wait(timeout), ProposalStatus::Applied);
```

`status().membership` reports the committed voter set, learner set, removed IDs,
and configuration log index. The quorum is a majority of the voters. Learners
receive entries and snapshots but never count toward commits, elections, or
read barriers until promoted in the leader or candidate's committed configuration. Promotion requires acknowledgement of the leader's entire
current log in its current term. A busy workload can therefore require retries.

Admission is leader-only and checks `expected_term`. It returns a proposal after
local persistence; it does not mean the change committed. `Applied` means the
configuration has committed and the application has advanced through its index.
`MembershipPending` means either a configuration entry remains uncommitted or
the leader has not yet committed an entry from its current term.
`LearnerNotCaughtUp` is retryable. Invalid changes return `InvalidMembership`.
Removed IDs cannot be reused, and the final voter cannot be removed.

A timeout or `Unknown` result does not cancel a change. Query the leader's
membership before retrying. Follower status may lag. The API does not offer a
force-remove path without the old quorum. In particular, a two-voter group
needs both voters to commit a removal. Prefer removing a follower when shrinking
to one voter. If a departing leader fails before the survivor learns the removal
committed, that survivor may still need the old quorum to elect a leader.

## Joining a process

1. Allocate a new, permanent node ID and an unused durable directory.
2. Start `Host` with `create: true`, its own node ID and listen address, and the
   current voter seed list in `Config.peers`. Exclude the joining ID. All original
   voters must agree on their bootstrap configuration. A joining process neither
   campaigns nor counts toward a quorum until its promotion commits.
3. Call `AddLearner` on the leader with the new ID and address. It is also valid
   to commit this step before starting the process.
4. Retry `Promote` until the learner has caught up, then wait for its proposal.

The host creates peer connections from the replicated endpoint records. It can
add endpoints absent from the original startup configuration. Restart with
`create: false`; recorded bootstrap metadata opens the original WAL identity,
and committed records determine active membership. The original seed list may
remain in the configuration file after live changes.

## RocksDB service RPC

The service's immutable `peers` directory supplies both Raft and client endpoints.
It is a directory of eligible nodes. Set the optional `initial_voters` field in
each group configuration to a nonempty subset, such as `[1, 2, 3]` when the
directory lists nodes 1 through 5. Omission preserves the previous behavior of
bootstrapping every listed peer as a voter. Nodes outside `initial_voters` start
as nonvoting joiners. Every process must use the same initial voter set.

Send these requests through `rocksdb_raft_client --request`, replacing the term
with the leader's current term:

```json
{"kind":"change_membership","group":1,"expected_term":7,"change":{"kind":"add_learner","member":{"id":4,"address":"127.0.0.1:24004"}}}
{"kind":"change_membership","group":1,"expected_term":7,"change":{"kind":"promote","member":4}}
{"kind":"change_membership","group":1,"expected_term":7,"change":{"kind":"remove","member":2}}
```

Success returns `membership_changed` with the applied position and committed
membership. `status` also includes membership. Pending changes and learners that
have not caught up return `busy`; uncertain completion returns `unknown_outcome`.
An added learner's ID and Raft address must match the service directory so clients
can discover it if it becomes leader. Expanding that directory or changing shard
ownership is a separate operation; this API changes Raft replication membership.

## Persistence and compatibility

Membership becomes active synchronously after its commit record reaches the
store, before the next protocol event. Only one configuration entry may be
uncommitted. A new leader must commit its current-term no-op before proposing a
change, which resolves configuration entries inherited from earlier leaders.

Each change retires old heartbeat and read-authority evidence. Reply messages
carry the configuration index that launched their transport worker; replies from
older workers cannot change progress or contribute to a new quorum. Removing a
leader makes it step down. Removed nodes cannot vote or campaign once they learn
the change, and current voters reject requests from removed IDs before adopting
their terms. An admitted learner can persist a vote for an eligible candidate
because that candidate may know its promotion committed when the learner does
not. Only candidates that have committed its promotion count that vote. This
avoids stranding a quorum when a leader fails before notifying the promoted node.
See the [etcd Raft vote-handler rationale](https://github.com/etcd-io/raft/blob/main/raft.go).

Snapshots contain `RAFT-HOST-MEMBERSHIP`, covered by the snapshot manifest hash,
at the application's exact snapshot cut. Recovery folds later committed
configuration records over that configuration. Configuration records are internal
entries; the application sees them as `apply(None)` to advance its durable prefix.

This change uses peer wire versions 3 and 4 for synchronous and asynchronous
durability respectively. Versions 1 and 2 cannot join the new protocol. Upgrade
the group together. Old WAL data/no-op records and snapshots can be read by the
new host. Opening a store upgrades `HOST_IDENTITY` to `raft-host/2` and records
`BOOTSTRAP_MEMBERSHIP`; older hosts reject the upgraded identity, including after
configuration records have been compacted. Downgrading an upgraded store is not
supported. Async durability retains its existing power-loss limitations.

## Verification scope

The single-voter, activation-on-commit protocol follows the approach described
in [etcd Raft's implementation notes](https://github.com/etcd-io/raft/blob/main/README.md).
The existing Verus refinement models fixed membership. It does not prove the
new host transition in `runtime_membership.rs`; its gates and proofs were not
weakened to claim otherwise. The host retains term, vote, log, and commit across
the transition, rebuilds the voter table, and clears outstanding quorum evidence.

Tests in `crates/raft-host/tests/protocol.rs` use real SRPC connections and the
durable store. They cover growth, shrinking, snapshot catch-up, stale seed
recovery, a removed node's restart, old-quorum requirements, stale read authority,
leader removal, conflicting changes, and failover before and after a configuration
commits. `crates/rocksdb-raft-service/tests/membership.rs` exercises the public RPC,
RocksDB checkpoint transfer, and a transaction after resizing.
