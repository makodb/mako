# S3 storage for Mako's working RocksDB database

**Implemented for simulation · 2026-12-26.** The opt-in `s3-sim` feature
connects the working store to a loopback S3 emulator through an
[extracted RocksDB-Cloud filesystem](../../third-party/rocksdb-cloud-adapter/README.md)
and an unchanged RocksDB 11.8.1 engine. The node supports both synchronous
journals and both transaction adapters in this exercise. Local storage
remains the default. Production AWS access is unavailable.

See the [roadmap](../plans/log-centric-storage.md), [test results](../testing/s3-simulation/README.md)
and [runbook](../operations/s3-simulation.md).

## What moves to S3

```text
                 Distributed STO · OCC + 2PC
                              |
                LocalLog or ReplicatedLog
              local durable log or Raft quorum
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
store Mako's transaction metadata. S3 stores files for that **working database**.
It can serve a table block even when the corresponding SST is absent locally.

| Resource | Owner and placement |
|---|---|
| LocalLog or each Raft replica's log, vote, membership and commit position | Existing log host and local durable RocksDB. Keep the same acknowledgement and read-authority rules. |
| Working rows, history, catalog, intents, receipts and applied position | One RocksDB database per replica. Preserve native user column families and `__mako_internal_v2`. |
| Working WAL, locks, generation selector and temporary output | Local storage with the existing durability checks. Only the cache is disposable during ordinary operation. |
| Completed SSTs and file metadata | Private S3 prefix per writable replica and generation. Keep an immutable object identity for every referenced table. |
| Host recovery checkpoint | Initially a complete local, transferable image. The host publishes its reference and decides when to trim. |
| Manager authority and migration control stores | Keep their existing local storage and replication policies. |

S3 placement adds no journal driver or new 2PC round. An S3 outage can still
block a read, a flush or application of an already committed command. Bound
retries, propagate errors and fence a failed apply until recovery. Resolve an
uncertain result through its saved transaction identity. Never reinterpret a
durable Commit as Abort.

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

## Implemented boundaries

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

## File operations and isolation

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

## Checkpoint and recovery contract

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
