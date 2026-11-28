# Dynamic shard registry

Status: complete.

Add and retire logical shards while existing applications stay running. Each
shard's replica group remains fixed; live Raft membership is a separate task.

## Delivery sequence

1. Add an independently tested and verified lifecycle contract: Joining,
   Active, Draining, Removing, Removed. IDs are stable and never reused. Separate
   the immutable catalog/cluster identity from a versioned, durable registry.
2. Persist registry operations in the manager's existing local/Raft state
   machine. Make retries idempotent, require readiness before activation, reject
   migration into a non-active shard, and retain retirement tombstones.
3. Distribute registry snapshots to running shards. Refresh peer discovery for
   each new transaction while retaining enrolled participants through completion.
   Replace bootstrap-count admission checks with registered-member checks.
4. Add drain and remove operations. Drain stops new coordinator work; existing
   ownership can still serve participants while ranges migrate out. Removal
   first closes new participant admission, then waits for existing pins and
   completes saved coordinator/participant obligations. A new data leader must
   refresh membership before admitting work. Removed shards retain their files
   and recovery endpoints for historical outcome queries; removal never erases
   transaction receipts or authorizes an unresolved Abort.
5. Qualify one-to-many growth, live migration to a new shard, empty-shard
   retirement, busy/prepared removal refusal, stale publication, manager restart
   and failover, and retired-ID rejection. Update the book and component census.

## Boundaries

The migration proof uses a fixed identity domain, separate from live membership.
Use the existing bounded runtime model, up to 256 distinct shard IDs over a
cluster lifetime, without prestarting or preconfiguring their endpoints. Only
registered, admitted shards may serve. Preserve the existing 256 participant
stream capacity and validate membership against its worker budget.

Catalog/warehouse dimensions remain stable when adding shards. Adding capacity
does not implicitly create tables, warehouses or data. Existing ranges move
through the current migration protocol; operators choose placement explicitly.
Joining shards with replicated reference tables need application loading before
activation. Automatic balancing and replica-group edits are outside this task.

Registry transitions and migration commands must be serialized against one
another at their admission points. Removing a shard requires zero owned ranges
and no active migration. Publication and removal checks are
retryable after manager failure. Frozen and prepared work retains its existing
range and epoch protection.

Tests/proofs stay separate from backend integration. Keep the upper gate's
five-minute deadline and semantic negative controls; run native cases in fresh
processes. Do not add performance testing to the development gate.


## Implemented

The durable manager registry now exposes versioned `Connection::registry` and
`Connection::change` operations and `mako_admin registry|membership`. Membership
refresh updates running transaction clients, gateways and migration peer lookup.
New leader admission requires a fresh read bound to that data term. Never-active
Joining identities can be cancelled; retired IDs/endpoints cannot be reused.
Removal reconciliation rotates pending operations so a blocked prepared shard
cannot prevent another shard from retiring.

Qualification completed in the development container. The full runtime, API and
workload regression passed 156 fresh-process cases. After transport reuse and
warehouse-growth coverage were added, the 76 affected cases passed again. Strict
Clippy passed across runtime, API and workloads with both engines. The final
upper gate passed in 162.547 seconds on 32 CPUs, including all four new semantic
negative controls, within its unchanged 300-second budget.

The dedicated manager build has no Masstree dependency or archive. All eight
RocksDB-only production binaries passed graph and symbol audits. The book and
component census are current. See the
[qualification record](../testing/dynamic-shard-registry/README.md) for evidence
and commands. No performance gate or Raft reconfiguration was added.
