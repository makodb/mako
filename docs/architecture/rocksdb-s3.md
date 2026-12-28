# S3 storage tiers for Mako’s working database and journal

**Design decision · 2026-12-26.** Keep durable local disks. Give the
working database and the shared LocalLog/Raft journal independent SST
placement choices. Use the opt-in `s3-sim` feature and a loopback emulator
for validation. Both paths share an
[extracted RocksDB-Cloud filesystem](../../third-party/rocksdb-cloud-adapter/README.md)
and an unchanged RocksDB 11.8.1 engine. The node supports both synchronous
journals and both transaction adapters in this exercise. Local storage
remains the default. Production AWS access is unavailable.

See the [roadmap](../plans/log-centric-storage.md), [test results](../testing/s3-simulation/README.md)
and [runbook](../operations/s3-simulation.md).

## Embedded database groups

**Decision · 2026-12-27.** Mako Cloud authenticates users, maps projects to
opaque database IDs, and decides which customers share an application
database. Mako accepts those IDs and a storage choice for each application.
The operator of a node controls its journal independently. User requests
have no field for journal placement, replica selection or Raft roles.

| Scope | Who decides | What is selected |
|---|---|---|
| Project or user | Mako Cloud | Authorized database and tenant key prefix |
| Application database | Cloud provisions the requested storage class | A separate RocksDB working image on local disk or the simulated object tier |
| Replica | Operator | The single LocalLog or Raft member and placement of its journal SSTs |

An application SSD choice describes the working image. A shared journal
can contain data from **every** database. If policy prohibits object copies
of any payload, use local journals on all replicas and check retention of
previous copies. An S3-tiered voter is eligible for leadership. A common
storage outage can affect several voters. Account for local WALs, portable
snapshots and retained remote objects when estimating savings.

Start one embedded host with a fixed catalog of database IDs and schemas.
Each handle owns a transaction namespace and accesses only its own tables.
Keep transactions within one database. Retain the current standalone
open path for existing directories. Each group starts empty under an
exclusive root, with one log, one election domain and one failure boundary.
There is no cross-database atomic batch or independent failover within it.

Commands carry a database ID. The dispatcher walks the committed prefix
in order, assigning a consecutive sequence within each database. For
example, A, B, A at global positions 1, 2, 3 becomes A1, B1, A2. A global
no-op advances only the group. Each database still commits its local
position, fingerprint, transaction metadata and rows in one RocksDB batch.
An idle database receives no writes for another database's commands.

One checkpoint binds a global position to the exact catalog and every
local position, including databases with no writes. Validate every image
before publication or trimming. On restart, restore the authoritative cut
and replay the committed suffix. Verify already materialized commands
against their saved fingerprints and reject images ahead of authority.
Placement is local to the replica and is excluded from replicated identity.
Membership and log retention remain host responsibilities.

### Provisioning and recovery

The [embedded API](../../crates/mako-rocksdb/src/runtime/group.rs) accepts
one operator-owned `GroupOptions` and a list of `ApplicationOptions`. Mako
Cloud can provision a pool of shared databases per storage class, then
reserve dedicated IDs for large or isolated customers. Two projects mapped
to the same ID share an engine, column families and compaction. Cloud must
isolate their key ranges and enforce access. Different IDs have independent
memtables, SSTs and compaction. They still compete for the host's resources.
Every open database consumes memory, files and worker resources. Choose the
pool size from measured demand. This design makes no capacity claim for
thousands of open engines.

The [runtime](../../crates/mako-runtime/src/node/group.rs) sorts nonzero IDs
and binds their schemas, format version and replication group to the host's
initial state. The local `GROUP` file binds this catalog to the replica,
native journal identity and application locations. It is written before
the first handle is returned. Restart requires all selectors, that file
and the original journal. The journal checks its own placement marker.
No database path or bucket is selected from a transaction request.

The [dispatcher](../../crates/mako-runtime/src/log/group.rs) wraps the
existing command in a versioned envelope with a big-endian database ID.
A membership entry or host no-op has no database envelope. A malformed
route, diverging replay, incomplete checkpoint or failed materialization
prevents the group from serving. Checkpointing waits for every member,
including the slowest. A healthy database cannot advance shared retention
on its own. The host validates the entire [checkpoint vector](../../crates/mako-runtime/src/log/group/checkpoint.rs)
before installing a single image. Interrupted publication resumes from
the host's durable snapshot reference. The host admits work only when
every member matches the local position derived from the committed history.

An unclean simulated S3 writer stays fenced. The operator can
[rebuild dirty members offline](../operations/s3-simulation.md#repair-an-embedded-database-group)
from the stopped journal. All groups start empty, so replay can start at
zero until the first snapshot. After trimming, the published group image
is required. Recovery verifies the whole cut in temporary local storage
and imports only the dirty members into new, private object prefixes.
The resulting space requirement includes a temporary copy of every database.

## What moves to S3

```text
                 Distributed STO · OCC + 2PC
                              |
                LocalLog or ReplicatedLog
              local WAL or Raft quorum
                  journal RocksDB 11 ── optional S3 SSTs
                  local MANIFEST, WAL and snapshot references
                              |
                     committed commands
                              v
                         State::apply
                        /            \
               direct writes        full Masstree image
                        \            bounded batches
                         v           v
                     Working RocksDB 11
                  one filesystem per database
                      /                  \
              local filesystem       cloud adapter
                   (default)          /          \
                            local WAL, staging     S3 SSTs and
                            and optional cache     file metadata
```

The journal orders transactions, records their outcomes and supplies committed
replay. RocksDB continues to index rows, compress blocks, compact tables and
store Mako's transaction metadata. Either database can fetch a block
from an immutable remote SST. The working database and journal use separate
namespaces and recovery rules even on the same machine.

| Resource | Owner and placement |
|---|---|
| LocalLog or each Raft replica's log, vote, membership and commit position | The host persists a single RocksDB batch to the local WAL before reporting persistence. Flushed records can subsequently move to remote SSTs. Preserve the existing quorum and read rules. |
| Working rows, history, catalog, intents, receipts and applied position | One RocksDB database per replica. Preserve native user column families and `__mako_internal_v2`. |
| Working WAL, locks, generation selector and temporary output | Local storage with the existing durability checks. Only the cache is disposable during ordinary operation. |
| Working SSTs and file metadata | Private S3 prefix per writable replica and generation. Keep an immutable object identity for every referenced table. |
| Journal SSTs | Optional immutable remote objects. Local table references, CURRENT, MANIFEST, IDENTITY, directory lock and WAL stay on durable storage. |
| Host recovery checkpoint | A complete local, transferable image. The host publishes its reference and decides when to trim. |
| Manager authority and migration records | The manager keeps its own local storage and replication policy. Records inside a shard's journal or working database follow that store's placement. |

S3 placement adds no journal driver or new 2PC round. An S3 outage can still
block a read, a flush or application of an already committed command. Bound
retries, propagate errors and fence a failed apply until recovery. Resolve an
uncertain result through its saved transaction identity. Never reinterpret a
durable Commit as Abort.

## Journal placement and the recovery boundary

The two flags are independent. They can share a base scope. The node
separates object paths by shard, Raft member and store. The default remains
entirely local.

| Node flags | Working files | Journal files |
|---|---|---|
| Neither | Local | Local |
| `--s3-sim` | Remote SSTs and cloud file metadata | Local |
| `--journal-s3-sim` | Local | Remote SSTs only |
| Both | Remote working generation | Separate remote journal tables |

**Full recovery needs durable local state.** A tiered journal also needs
the objects referenced by its local tables. Local state alone cannot
regenerate a lost remote table. Neither a bucket listing nor a remote
MANIFEST establishes a safe committed prefix or a Raft member's latest vote.
After total local loss the bucket may contain older data, uncommitted entries
and superseded files. No point-in-time restore or bounded loss is guaranteed.
Use the normal replacement protocol for a lost member with a surviving quorum.
Never rejoin a member by guessing a previous term or vote.

[LocalLog](../../crates/raft-host/src/local.rs) and the
[Raft host](../../crates/raft-host/src/durable.rs) share
[RocksLog](../../src/deptran/raft/store/src/journal.rs). Keep the same
atomic batch for entries, hard state, snapshot reference and sequence.
A successful append still relies on synchronous local WAL persistence.
There is no per-append S3 upload. A slow flush can eventually stall writes
and a tier outage can prevent a restart, checkpoint or quorum from progressing.

**How Raft rewrites work.** A leader can replace an uncommitted suffix.
RocksDB records the range deletion and new entries in a local batch. Reads
then see the new values, even if an older table still contains the previous
suffix. Flush and compaction produce new immutable tables. The local
MANIFEST selects the current set, so replacing entries never requires
patching an S3 object. Checkpoint-based trimming works the same way.

The journal cannot use the working store's policy of discarding an unclean
generation and reconstructing it from the log. It **is** that log. Use the
same S3 provider with a filesystem that intercepts only completed tables.

1. Finish a table locally. Upload it under a unique, immutable name and check
   the upload before exposing a local reference. A crash or a reused RocksDB
   file number cannot make an old PUT replace a newer table.
2. Sync and atomically install the reference under the logical SST filename.
   RocksDB then publishes it in the local MANIFEST. Local WAL replay uses the
   local version history on restart. The log directory is durable data.
3. Serve reads through the bound namespace and verify object identity and
   byte ranges. Propagate missing data or corruption. A failed upload must
   not authorize advancement of the checkpoint or loss of the prior WAL.
4. Keep the complete checkpoint, its membership and the image catalog local. Snapshot
   transfer uses the existing portable image. Removing a local reference never
   issues a remote delete. Old and abandoned objects accumulate in the private
   simulator namespace until it is discarded.

The [journal filesystem](../../crates/mako-rocksdb-cloud/native/journal.cc)
intercepts numeric SST filenames. Each upload uses a fresh random suffix and
a conditional create. The 52-byte reference includes the length, suffix and
digest. Its CRC covers the reference, filename and scope. The reader checks
the size and ETag, then uses conditional range reads. This simulation assumes
Moto's single-part MD5 ETags. A production provider needs its own verified
content identity contract.

Enable tiering explicitly while opening a stopped synchronous journal.
The [placement check](../../src/deptran/raft/store/src/journal/placement.rs)
validates the prior authority and probes the simulator before cutover.
Under the existing exclusive lock the node syncs `JOURNAL-S3` with the exact
scope and native identity, then atomically switches `FORMAT` to a version
that includes a checksum of the binding. Older readers reject the format.
Reopen requires the same identity and scope. Existing local SSTs
remain readable until replaced by flush or compaction. Changing the working
store's placement or rebuilding it leaves the journal binding in force.
Reversing journal placement requires materializing all referenced tables
under the original authority. It is never a command-line toggle.

**Capacity tradeoff.** Savings depend on how much journal history remains
after trimming. A shard that checkpoints frequently may retain few tables.
It still needs local space for active WALs, portable images, the largest
concurrent flush and compaction outputs, and any rebuild in progress.
Measure these peaks before sizing disks. Replicas sharing a bucket can
also lose access together, even with a healthy Raft network.

## What we reuse

Use the [small 11.8.1 port](https://github.com/tdenton8772/rocksdb-cloud/commit/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b)
as the extraction reference and [Rockset's tree](https://github.com/rockset/rocksdb-cloud/tree/20a0918820ef89d71f4a059da4864db66678c38b)
for provenance. The [port review and experiments](../testing/rocksdb-cloud-compatibility/README.md)
separate compatibility changes from features added later. This preserves the
native table format and Rust API while keeping upstream thread pools,
write stalls and compaction policies. [SlateDB](../testing/slatedb-compatibility/README.md)
remains an alternative if the adapter cannot meet recovery or cost goals.

- **Native boundary.** Keep one [pinned native library](../../third-party/rocksdb-rust/MAKO-PATCH.md)
  per executable. Build the selected C++ cloud sources against that exact
  engine's headers and build flags. Track their origins, licenses and local
  patches. Reject the constant-size SST manager option so upstream
  `OnAddFile` can remain unchanged. Resolve unsupported streaming factories
  without adding Kafka or Kinesis. Retest private headers on every upgrade.
- **Rust boundary.** Add a narrow optional bridge for cloud setup, family
  discovery, open and checkpoint capture. The maintained binding retains
  ownership of DB, family and snapshot handles. Keep the filesystem, SDK and
  callbacks alive until all dependent handles close. Keep unsafe code out of
  [RocksBlobs](../../crates/mako-rocksdb-store/src/lib.rs) and
  [sto-rocksdb](../../crates/sto-rocksdb/src/lib.rs). The stock C API has no
  `DBCloud::Open`. The bridge must perform its directory and manifest setup.
- **Selection.** Thread placement from [node startup](../../crates/mako-runtime/src/node.rs)
  through [direct and backing opens](../../crates/mako-storage-rocksdb/src/lib.rs),
  [generation management](../../crates/sto-rocksdb/src/directory.rs) and
  [family discovery](../../crates/sto-rocksdb/src/layout.rs). Never change
  the process-wide filesystem. A local-only binary rejects S3 configuration.
  Preserve the public facade, regular local open and engine-free proof build.

## Working database and offline recovery

The [Rust bridge](../../crates/mako-rocksdb-cloud/src/lib.rs) prepares the
environment and cloud mapping before family discovery. The existing binding
owns its C handles. A pinned wrapper definition from the same engine build
avoids a second native DB owner. Each node appends the shard, journal type,
Raft group and member where applicable, then a random generation identifier,
to the operator's prefix. No AWS profile or real endpoint is required.
Direct RocksDB and Masstree backing share this path.

The [local controller](../../crates/mako-rocksdb-store/src/cloud.rs) holds an
exclusive lease and persists a location and dirty marker before cloud open.
A clean shutdown requires an all-family flush and no background error.
A crash or uncertain write leaves a fence. Operators must keep one trusted
controller and stop the old process. Neither a copied controller nor another
machine is excluded by a filesystem lock.

The [offline tool](../../crates/mako-runtime/src/bin/s3_recovery.rs) enrolls
a healthy pair by binding journal identity, owner, replica, schema, original
seed and an applied-prefix digest, and testing a separate reconstruction.
Rebuild locks the journal and destination, validates the host checkpoint and
replays only committed commands. It verifies a strict local reopen and
persists a sealed receipt. The subsequent optional import copies each
family in bounded batches, flushes, reopens with creation disabled and
checks every key and value before selection. It preserves the Mako position
and metadata while allowing the new engine to choose its own file layout.

## Working file operations and isolation

**Open.** Separate fresh creation, strict reopen and explicit rebuild. Verify
the configured database, history, group, replica, generation and sync policy
against trusted local authority before any cleanup. Use a fresh prefix for
each new writable generation. Fence the previous process before replacement.
Reuse a prefix only after a clean shutdown with all requests settled and
exclusive ownership established. After an unclean shutdown or ambiguous
metadata upload, rebuild into a fresh prefix. A delayed PUT can still reach
the old key after the process exits. Keep each replica's writes and deletion
rights independent.

Mako's `<data>.mako/CURRENT` selects a local generation. Native `CURRENT`
names the RocksDB MANIFEST, which describes the live files. CLOUDMANIFEST
maps logical file numbers to cloud object names across epochs. Discover and
validate all families from the selected metadata before opening. A missing
local `CURRENT` must never silently create a default-only database.

**Read.** RocksDB serves cache hits. On a miss the adapter reads the requested
byte range of the exact SST object. Verify lengths, identity and block
checksums. Propagate missing data, access errors and truncated responses as
storage errors. Add a bounded, evictable SSD cache later, keyed by immutable
object identity. Masstree remains a full in-memory image and scans its
backing store on cold start.

**Write.** Keep ordered cross-family batches, WAL verification, synchronous
writes, paranoid checks and `use_fsync=true`. Stage flush and compaction
output locally. Upload each completed SST before publishing metadata that
references it. Preserve the requested local durability operation in both
`Sync()` and `Fsync()`, then share the manifest rename and upload logic.
A failed or ambiguous publication cannot justify deleting the last good copy.
Persist and check the cloud mapping needed to resolve every published name.

**Reclaim.** Live deletion is disabled. A separate [offline tool](../../scripts/s3_sim_cleanup.py)
only reclaims entire superseded, clean generations with durable retirement
evidence, a grace period and conditional deletes. Before enabling it, protect
live versions, open readers, in-flight compactions, pinned checkpoints,
transfers, previous generations and pending publications. Collect only
unreferenced objects within the writer's own namespace after a grace period
and a fresh reference check. Cache eviction never deletes an S3 object.

## Working checkpoint and recovery contract

For a single journal history, let **C** be the committed index, **A** the
applied index, **D** the position in the working database and **K** the last
checkpoint published by the host. Compare terms as well as indices.
At a healthy boundary `K ≤ D ≤ A ≤ C`. Direct mode has `D = A`. A completed
SST upload or a newer cloud MANIFEST does not advance K.

1. **Capture.** At a fixed [application cut](../../crates/mako-runtime/src/log.rs#L401-L425),
   drain pending Masstree batches and verify D equals A. Capture a consistent
   inventory across **all** column families. Pin its files against both local
   and cloud cleanup.
   Include logical names, exact object identities, sizes, checksums, required
   metadata bytes and any needed WAL bytes. Omit WALs only after proving a
   complete flush. A default-family flush cannot establish this cut.
2. **Materialize.** Resolve epoch names and reconstruct a standalone native
   directory with logical SST names, correct CURRENT and exact MANIFEST
   contents. Preserve `STO-CHECKPOINT` and the [host snapshot](../../crates/raft-host/src/snapshot.rs)
   identity, position, checksums and membership where applicable. A bucket
   listing cannot select this inventory.
3. **Validate and publish.** Sync files and directories. Strictly reopen an
   independent copy with stock RocksDB and no S3 access. Verify schema, history,
   group, term, index and protocol metadata using [native checkpoint validation](../../crates/sto-rocksdb/src/checkpoint.rs).
   Both hosts must pass validation before recording snapshot authority.
   Only then can the host trim covered entries. Preserve the prior usable base
   and required history on failure. Release pins after all consumers finish.
4. **Recover.** With the writer stopped, restore the verified base at K into
   a private generation. Replay every committed entry in `(K, C]` using
   [offline recovery](../../crates/raft-host/src/offline.rs). Check D = A = C,
   restore prepared write protection and verify the clock floor, tombstones,
   history, receipts, replay identities and migration state before admission.
   A pre-journal seed needs its actual contents or a covering checkpoint.
   Reject gaps, foreign histories and images ahead of authority. Preserve
   Raft hard state and leave uncommitted entries unapplied.

**Installing a cloud generation.** A portable image opens locally. For an
offline rebuild, first replay into that private local database through C.
Hold the local locks and import its logical contents into a fresh S3 prefix. Reopen
through the adapter with empty caches and creation disabled. Verify placement,
family contents and position before publishing the local selector and public
link. For a Raft snapshot install, import at the host's snapshot position,
honor the host's publication order and let Raft replay its committed suffix.
Keep the portable image intact for retries. An ordinary local open cannot
complete a cloud installation.

For example, if the host checkpoint covers 100 and the journal commits 101
before a crash, a rebuild needs entry 101 even if its SST never reached S3.
Losing the working directory is recoverable with the base and journal.
Losing the only LocalLog and its checkpoint can lose acknowledged work.
A lost Raft member rejoins through the existing replacement protocol.

## Operational limits

Budget disk for WALs, cache, concurrent flush and compaction output, a full
checkpoint and validation or restore copies. Measure the pause while the host
holds the checkpoint barrier. Range reads reduce steady-state SST residency.
The first release still requires full-image staging capacity and stores
replica-specific copies. Track S3 requests, transferred bytes, compaction
amplification and restore time before offering capacity or cost guarantees.

Cut over offline into a new generation under the same journal. Retain the
previous generation until validation. After any new commits, rolling back to
local storage requires a checked rebuild through the latest C. A configuration
change alone can expose stale rows. A remote journal, remote-only snapshots,
automatic writer takeover and managed disaster recovery are separate designs.
