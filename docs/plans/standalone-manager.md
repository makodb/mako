# Standalone cluster manager

Status: complete. All five stages are implemented and qualified. The manager
uses metadata-only local/Raft replay and no user-row engine. Its dedicated build
has no Masstree dependency. See the
[qualification record](../testing/standalone-manager/README.md) for 147 passing
native cases, the 158-second upper proof gate, strict Clippy, process failure
coverage and launcher/restart results.

Run cluster authority in `mako_manager`, separately from applications embedding
the RocksDB-compatible API. Data shard zero is an ordinary data shard. Keep
transaction coordination, participant recovery, range guards and row transfer
on the data shards. Reuse the existing migration actors and local/Raft log.

## Delivery sequence

1. Extract migration coordination and routing publication from the data-shard
   runtime. Define a storage-independent manager host and explicit manager RPC
   contract. Remove implicit authority based on data shard ID zero.
2. Add the standalone process, durable metadata state machine and LocalLog/Raft
   ownership. Bind persisted state and RPCs to the cluster identity. Recover
   active migrations before accepting new control decisions.
3. Add manager discovery/configuration to node startup and the embedded API.
   The manager supplies the configured schema, members and endpoints. Data
   shards cache routing, validate ownership, and communicate directly for OCC
   and 2PC. Migration participants keep their existing durable journals.
4. Move migration integration fixtures and launchers to an explicit manager
   process. Cover ordinary RocksDB adoption through an embedded managed shard,
   manager restart/outage, durable migration recovery, and manager Raft failover.
5. Run independent protocol/proof checks and affected native tests. Update the
   book, build profiles, administration commands and component accounting.

## Acceptance contracts

- The manager has no user-row store, transaction participant, or Masstree.
- Every data shard, including zero, has the same role and explicit manager
  configuration. Fixed single-shard RocksDB opens remain available without a
  cluster; they never implicitly start a manager.
- The configured catalog and membership are authoritative and durable. This
  revision does not promise live Raft membership changes or automatic balancing.
- No manager RPC is required for each ordinary transaction. Existing valid
  ownership remains usable during manager outage; new control decisions wait.
- Stale manager terms cannot publish decisions. Uncertain metadata submissions
  fence the actor until authoritative recovery. Saved Commit never becomes Abort.
- Cached routes cannot override participant ownership generations or frozen
  admission. Prepared transactions retain migration protection across failures.
- Manager recovery, failover and checkpoints preserve routing, active plans and
  idempotent administrative replies. Peer RPC effects remain retryable.
- Component tests retain synthetic storage/transport contracts. Process tests
  exercise the real manager executable separately from embedded shard hosts.

The book documents configuration, the embedded API, failure behavior, bootstrap
membership limits and the process diagram. Component accounting includes the
manager host interfaces. Performance checks remain separate from this change.
