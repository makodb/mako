# Embedded Raft for Mako Cloud

Every application replica links `mako-rocksdb`, owns a private RocksDB directory,
and runs Mako/Raft inside its process. Application reads and writes remain local
library calls. Only replication and existing transaction-protocol traffic cross
the network. No remote RocksDB facade or child-process launcher is introduced.

## Delivery sequence

- [x] Add validated replication options to `Options` and the normal DB opening path.
  Local mode remains the default. Replicated open must not wait for election.
- [x] Expose replica health, leadership, term, membership and applied/committed
  positions, bounded change notifications, and an explicit fresh-quorum check.
  A cached leader bit is never a grant of authority.
- [x] Expose guarded membership changes through the linked handle and document
  offline seeding, bootstrap, learner promotion and replacement.
- [x] Integrate Cloud configuration, follower startup, leadership transitions,
  accounting/recovery and background work without changing its database API.
- [x] Test three independently linked application processes, leader loss, quorum
  loss, restart, catch-up, membership and saved transaction outcomes. Keep small
  lifecycle/configuration tests independent of native storage.
- [x] Update both books, component accounting, and record validation results.

## Contracts

Healthy followers keep their process and replication listeners alive. Serving
requires recovered application state and fresh leader authority. Leadership
changes invalidate application initialization and stale background-work claims.
Transaction admission and log proposals retain their existing term fences;
unknown commits are resolved by identity and never replayed as new bodies.

Raft membership uses the existing add-learner, catch-up, promote/remove path.
Group/replica IDs and storage identities are persistent. Never reinterpret a
local journal as a Raft journal or replace a lost log with a fresh store.

Cloud routes database-dependent traffic to the appropriate service leader.
Leadership is per database group. SQLite and complete Cloud-site failover are
outside this change. Replication ports remain on a private trusted network.

## Validation

Use the existing container runner with 32 build jobs. Run focused configuration
and lifecycle tests first, then native API and Cloud process tests. Run the upper
protocol gate when shared protocol code changes. Performance/soak qualification
remains separate and is not implied by development correctness results.

## Result

The linked options/status/membership APIs and Cloud integration are implemented.
The Mako facade suite passed all 50 cases in fresh processes, including the new
embedded application election/membership test and existing native adoption,
large-value, migration, snapshot and crash tests. Cloud's seeded process test,
follower graph startup, configuration and HTTP admission tests also passed.
The books document deployment routing and SQLite limitations. Cloud records its
final regression and published-dependency checks with its own change.
