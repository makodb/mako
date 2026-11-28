# Live replica membership integration

Completed 2026-11-28. All five steps below are delivered. The book and component
tables are current. [Qualification](../testing/live-replica-membership/README.md)
records 159 native tests, 38 host tests, 85 core/replay/store tests, the full Raft
proof, strict Clippy, and the upper gate at 156.157 seconds on 32 CPUs. It also
records failures found during integration and the limits of the proof claim.

Integrate worker branch `raft-live-membership` (`64f98c7d9`) into the current
standalone-manager architecture. Its Raft host work is useful; its service
adapter targets the retired RocksDB/Raft service and must stay retired.

1. Preserve the completed manager and logical registry changes. Merge the host
   implementation, retaining native RocksDB identity, common log storage,
   application seed checks and offline conversion. Persist bootstrap membership
   atomically with log creation. Checkpoint the configuration at the exact cut.
2. Add manager-controlled, durable replica-change requests. Add a learner's data
   endpoint to discovery before asking Raft to admit it. Serialize changes per
   group, retry after outages, and preserve request receipts. Raft owns voter
   safety and catch-up; the manager never forces a quorum or changes ownership.
3. Make new replicas start as nonvoters and make historical transaction recovery
   discover replacement endpoints in the same permanent logical group. Retain
   endpoint identities for recovery and prohibit their reassignment.
4. Exercise host membership tests against the maintained RocksDB dependency,
   then test real manager/data processes, checkpoint/restart, leader removal,
   pending requests and transaction recovery after replacing replicas. Run the
   upper protocol gate without native engines and keep its negative controls.
5. Update the book, contracts and component inventory. Record exact validation
   results and commit the integrated implementation. No push is requested.

Completion requires working runtime controls and recovery, not just a Git merge.
The existing fixed-membership Raft refinement does not prove reconfiguration;
keep that scope explicit and use separate host transition tests.
