# Log-centric storage roadmap

**Decision · 2026-12-26 · baseline `a265ba514e`.** Add independent S3 placement to the
working database and journal through an extracted RocksDB-Cloud adapter on **unmodified
upstream RocksDB 11.8.1**. Keep LocalLog and ReplicatedLog as the durable
journal choices. The earlier proposal to implement `S3Log` first is deferred.
Local storage remains the default. **M1–M9 passed in the requested loopback
simulation.** M10 is deferred. The `s3-sim` feature exposes no AWS endpoint. See the
[reproduction guide and results](../testing/s3-simulation/README.md) and
[offline runbook](../operations/s3-simulation.md).

The [storage design](../architecture/rocksdb-s3.md) defines file ownership,
failure handling and checkpoint invariants. The [current runtime](../mako-book.md#durability-and-recovery)
continues to use one OCC + 2PC protocol, one journal per shard and either
direct RocksDB or a full Masstree image with bounded RocksDB batches.

## Embedded multi-database delivery

The [group design](../architecture/rocksdb-s3.md#embedded-database-groups)
builds on M9. **G1–G5 passed on 2026-12-27** with local disks and the
[loopback simulator](../testing/s3-simulation/README.md#embedded-database-groups).
The live provider milestone remains deferred.
The [group suite](../../crates/mako-rocksdb/tests/group.rs) exercises the
public API. The [checkpoint tests](../../crates/mako-runtime/src/log/group/checkpoint.rs)
exercise interrupted publication and failure handling inside the dispatcher.

| Done | Step | Evidence to advance |
|---|---|---|
| [x] | G1 · Separate operator and application configuration | Fixed database catalog, exclusive ownership, independent placement, strict reopen and unchanged single-database API |
| [x] | G2 · Dispatch one committed journal | LocalLog and Raft route by stable database ID. Alternating writes and recovery preserve independent transaction metadata and consecutive local positions |
| [x] | G3 · Checkpoint and replay the group | Checkpoint binds all images, including idle databases. Validate before install, replay after crash, rebuild dirty simulated images and reject missing or foreign histories |
| [x] | G4 · Expose grouped handles in `mako-rocksdb` | Cloud can use ordinary DB operations on several independent working databases backed by one host |
| [x] | G5 · Qualify placement and failover | Local and simulated application placements, mixed journal voters, checkpoint transfer, leader loss and default builds without the SDK |

The next integration step belongs in Mako Cloud. Map projects to a
storage pool or a dedicated ID, enforce authorized key ranges and grant
only a database handle. Before sizing pools, measure resident memory,
open files, background work and checkpoint pauses as the catalog grows.

Cloud owns user mapping, tenant key encoding, quotas and billing. Dynamic
catalog changes, live migration between groups and cross-database transactions
are separate extensions. Keep native application image placement independent
of operator-controlled journal tiering, even for a one-database group.

## Delivery order and pacing

| Done | Milestone | Depends on | Evidence to advance |
|---|---|---|---|
| [x] | M0 · Assess the port | Existing native stack | [Source comparison and isolated experiments](../testing/rocksdb-cloud-compatibility/README.md) |
| [x] | M1 · Extract the file adapter | M0 | One stock engine, working remote reads and correct manifest publication |
| [x] | M2 · Open the working store from Rust | M1 | Test-only direct store with multiple families, strict reopen and local isolation |
| [x] | M3 · Prove local rebuild | Existing local stack | Empty working directory recovered from a verified base and committed journal |
| [x] | M4 · Produce a portable checkpoint | M2 | Validated native image usable with S3 disconnected |
| [x] | M5 · Recover one S3-backed shard | M3, M4 | Direct RocksDB plus LocalLog survives crashes, cutover and rollback |
| [x] | M6 · Qualify Raft and Masstree | M5 | Three-voter snapshot transfer, failover, recovery and engine switches |
| [x] | M7 · Qualify operations and cost | M5 for the pilot, M6 for other modes | Moto fault matrix, retired-generation cleanup, measured budgets and rollback runbook |
| [x] | M8 · Tier journal SSTs | M7 | Explicit placement for both journal drivers with local WAL and local recovery metadata |
| [x] | M9 · Qualify tiered recovery | M8 | Crash, flush, compaction, checkpoint, failure and quorum tests using the simulator |
| [ ] | M10 · Qualify a real provider | M9 | Separately enabled AWS connectivity, isolation, cost controls and production gates |

The checkmarks cover the simulation scope. M1 and M3 proceeded
independently. M4 closed the native checkpoint blocker before combining
the two paths. M5 and M6 exercised real processes against Moto. The
[M7 measurements](../testing/s3-simulation/measure.json) use synthetic
request and storage units. No provider qualification or production release
is implied.

## Decisions made during implementation

- The [extracted sources](../../third-party/rocksdb-cloud-adapter/README.md)
  and [bridge](../../crates/mako-rocksdb-cloud/src/lib.rs) link one stock
  11.8.1 engine. The maintainer-facing build consumes private headers from
  the exact locked version. Fresh opens require private prefixes. Working
  generation reopen fetches both remote manifests and checks identity.
- [Journal placement](../../src/deptran/raft/store/src/journal/placement.rs)
  keeps the WAL and MANIFEST local. Only the shard's immutable journal
  tables move. Full recovery needs both the local authority and any
  referenced objects. S3-only salvage is outside this roadmap.
- [Rebuild](../../crates/mako-runtime/src/log_rebuild.rs) requires an enrolled
  identity and a published checkpoint. It never guesses the initial state.
  Imports copy logical rows from **all** families, including protocol metadata,
  into a fresh database. Physical SST layout and sequence numbers can change.
  A cold comparison against the sealed source precedes selection.
- The [portable checkpoint](../../crates/mako-rocksdb-cloud/native/checkpoint.cc)
  preserves logical native files, unlike an import. It validates the copy
  with the default local filesystem before returning. A stale or failed
  publication cannot replace the host's trim boundary.
- The [fault suite](../../crates/mako-runtime/tests/s3_faults.rs) checks the
  stored authority even when the failed node drops its RPC connection.
  A lost working MANIFEST response requires an offline rebuild. A failed
  journal flush fences writes until journal recovery. Live remote deletion is off.
- The numbered tasks below retain the implementation constraints and
  production acceptance criteria. Outstanding release work includes provider
  behavior, operational budgets for real workloads, cross-host fencing and
  combined failure races beyond the tested simulator cases.

## M1 · Extract the file adapter

1. Pin the [small port](https://github.com/tdenton8772/rocksdb-cloud/commit/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b)
   and record source origins, licenses and local changes. Import only required
   cloud filesystem, S3, manifest, scheduling and open helpers into an isolated
   adapter under `third-party/rocksdb-cloud-adapter/`. Keep Mako's
   bridge and tests separately owned. Leave fork replication, remote compaction,
   custom backpressure and alternative sync policies out.
2. Use a disabled-by-default native build with the same C++20 settings, headers
   and ABI as [the pinned engine](../../third-party/rocksdb-rust/MAKO-PATCH.md).
   Omit the constant-size manager and reject requests for it. Resolve the two
   unused streaming factories with unsupported stubs. Audit a **linked**
   executable for one native RocksDB. Local builds require no AWS SDK.
3. Convert the [scratch failures](../testing/rocksdb-cloud-compatibility/README.md#cold-reopen-and-crash-results)
   into repeatable tests. Fix MANIFEST publication after both local sync
   methods. Inject failures at close, upload, rename and publication. Disable
   destructive remote cleanup during the pilot.

**Exit** — a fresh process against an S3 emulator can open the flushed fixture
with creation disabled, no local SSTs and `use_fsync=true`. Verify byte-range
reads, both sync paths and failed-upload behavior. A remote-only control sees
the flushed marker 100. It must never claim recovery of a local-WAL-only 101.

## M2 · Open the working store from Rust

1. Expose safe, per-database cloud setup, family discovery, open and capture
   through the maintained binding and a small optional bridge. Preserve the
   existing DB, column-family, iterator and snapshot lifetimes. Exercise close,
   errors and partial opens under sanitizers. Do not cast a C++ pointer into
   a Rust-owned C handle.
2. Pass placement through [node configuration](../../crates/mako-runtime/src/node.rs),
   [storage construction](../../crates/mako-storage-rocksdb/src/lib.rs),
   [generation selection](../../crates/sto-rocksdb/src/directory.rs) and
   [RocksBlobs](../../crates/mako-rocksdb-store/src/lib.rs). Start in the
   direct-store harness. Test the working store with local journals and a
   local manager before adding M8. Reject unsupported combinations
   and overlapping writable prefixes before modifying storage.
3. Preserve strict startup. Load and check the cloud mapping and all native
   families, including `__mako_internal_v2`. Preserve ordered atomic batches,
   WAL tracking, fsync, paranoid checks and schema validation. Separate create,
   reopen and explicit rebuild. Refuse missing identity, unexpected prefixes,
   default-only fallback and silent creation on an I/O error.

**Exit** — exercise point reads, scans, snapshots, catalog changes, overwrites,
deletes, history and receipts across flush, compaction and cold SST-cache loss.
Compare with local [native layout tests](../../crates/sto-rocksdb/tests/native_layout.rs).
A simultaneous local DB performs no S3 calls. No production selector is enabled.

## M3 · Prove local rebuild

1. Extend the [materialization crash fixture](../../crates/mako-runtime/tests/materialization.rs)
   with a synchronous LocalLog checkpoint, an overwrite and delete in the
   suffix, an unresolved prepare and a saved Commit awaiting completion.
   Remove access to the working directory and its control tree. Keep the
   journal, referenced checkpoint and trusted bootstrap identity.
2. Bind a stable history ID to the base, journal and working generation. Two
   independent histories can share schema, owner, group, index and term.
   Enroll existing data only from a checked pair. Preserve adopted rows or
   a covering checkpoint. An empty base requires proof of empty initialization
   and complete replay history. Keep ordinary missing-directory checks intact.
3. Separate identity preflight, private construction, recovery and admission in
   [node startup](../../crates/mako-runtime/src/node.rs) and
   [Log::start_backing](../../crates/mako-runtime/src/log.rs). Lock a stopped
   shard's existing log and destination. Use [offline recovery](../../crates/raft-host/src/offline.rs)
   with the existing state machine and creation disabled on the journal.
   Check the final index and term before durably switching the generation
   selector and repairing the public link.

**Exit** — compare to a normal restart, complete the saved transaction exactly
once, admit a new write and restart again. Refuse foreign histories, gaps,
lost seed data, missing checkpoints and images ahead of commit. Interrupt
staging, replay, selector replacement and link repair. Every retry retains a
valid source or finishes the checked installation.

## M4 · Produce a portable checkpoint

1. Reproduce the false success where the native checkpoint returns OK yet
   stock RocksDB cannot reopen it. Freeze application at an exact position,
   drain batches, pin live files locally and remotely, then capture a complete
   inventory across all families. Evaluate `GetLiveFilesStorageInfo` with
   deletion guards, replacement contents and required file lengths. Retain
   needed WAL data or prove a complete flush. Include files being compacted
   only if they belong to the captured version.
2. Reconstruct a private native directory under logical filenames. Verify
   each object, preserve exact MANIFEST bytes and CURRENT, write the Mako
   identity, then sync and [validate the image](../../crates/sto-rocksdb/src/checkpoint.rs).
   Keep application position, term, schema and protocol metadata together.
   Budget full staging and validation space. Record pause time and disk peaks.
3. Require an independent strict stock reopen **before** returning a successful
   cloud checkpoint to either host. Cover [LocalLog](../../crates/raft-host/src/local.rs#L158-L217)
   and the [Raft creation path](../../crates/raft-host/src/runtime.rs#L840-L861),
   which can record authority directly from the creation result. Preserve host
   membership and checksum validation. Hold pins until copy and validation
   complete. Keep the previous usable base and suffix on any failure.

**Exit** — a new process without credentials or S3 access installs the result
using the [engine checkpoint suite](../../crates/mako-runtime/tests/engine_checkpoint.rs).
Test multiple families, concurrent compaction, stale objects, missing metadata,
short reads, disk exhaustion and a crash before and after host publication.
A failed capture never advances the trim boundary.

## M5 · Recover one S3-backed shard

1. Stop and fence the old writer. Rebuild locally through the same LocalLog's
   committed position. Import and compare all logical contents in a fresh S3 prefix.
   Reopen through the adapter with creation disabled and empty caches. Verify
   remote reads, data and protocol state before switching. Test a clean
   restart with empty caches separately from a complete rebuild.
2. Force a checkpoint at 100, commit 101, then kill the process before the next
   cloud flush. Rebuild with the old working directory unavailable. Replay
   exactly the committed suffix through 101. Verify rows, tombstones, HLC
   history and clock floor, receipts, prepared protection and migration state
   before admitting a new transaction.
3. Delay an old MANIFEST PUT until after the new writer starts. Require a
   fresh prefix after an unclean stop or uncertain metadata publication.
   Inject lost responses, throttling, missing files and access denial during
   reads, manifest changes and apply. A failed apply fences service and
   preserves the journal outcome. Reconcile unknown transactions through
   the original IDs.
4. Exercise rollback before and after new writes. Before switching, retain the
   checked local source. After any new commits, stop the writer and rebuild
   local storage through the latest committed position. Never resume from
   stale files by flipping a configuration flag.

**Exit** — pass the [log contract](../../crates/mako-runtime/tests/log_contract.rs),
[reopen](../../crates/mako-runtime/tests/reopen.rs) and
[native API](../../crates/mako-rocksdb/tests/native.rs) suites plus a clean
process restart after rollback. The pilot requires its authoritative journal
and base. Loss of all local durable storage is outside its guarantee.

## M6 · Qualify Raft and Masstree

1. Give each replica an independent destination. Rebuild a stopped replica
   against its own intact journal. Preserve term, vote, membership, committed
   prefix and uncommitted suffix. Use normal learner replacement when the log
   is lost. Transfer a portable checkpoint to a lagging peer after trimming.
   Extend [snapshot installation](../../crates/sto-rocksdb/src/checkpoint.rs#L152-L205)
   to import and verify the recipient's own cloud generation at the snapshot
   position. Test a crash after authority publication, retry, committed replay
   and quorum rejoin in the [host suite](../../crates/raft-host/tests/protocol.rs).
2. Enable the same placement for Masstree's batched backing. Recover pending
   batches through committed replay. Rebuild the full in-memory image, restore
   prepares and test direct ↔ Masstree switches under both journal modes.
   Measure RAM, scan volume and cold-start time.
3. Exercise leader changes during capture, delayed publication by a previous
   process, membership changes, migration pins and repeated receipt retries.

**Exit** — qualify each journal × transaction adapter pairing separately.
Verify no uncommitted entry becomes visible and no replica can overwrite or
reclaim a peer's files. Test recovery and rollback on each supported pairing.

## M7 · Qualify operations and cost

1. Add scoped cleanup with durable pins, a grace period and a final reachability
   check. Race deletion with slow readers, restores, transfers, compactions,
   uploads and writer replacement. Rehearse recovery from interrupted cleanup.
2. Run the crash and fault matrix against a disposable Moto bucket. Reserve
   live AWS, scoped credentials and rotation for production qualification.
   Compare local and remote modes on the same workload. Report p50/p99 latency, throughput, requests and bytes per
   operation, compaction traffic, retained bytes per replica, peak disk,
   checkpoint pauses, restart time and estimated cost per workload.
3. Evaluate [bounded SSD caching](https://github.com/tdenton8772/rocksdb-cloud/commit/9ff32fbd36cfa316f471cb9c2d4fc0512d5c6af0)
   and [two-stage prefetch](https://github.com/tdenton8772/rocksdb-cloud/commit/4bf616c40aa3f6970c6165e001825c4e038a715d)
   separately against the range-read baseline. Keep them optional. Prefer
   adapter-level changes and retain the upstream engine constraint.

**Simulation exit** — publish results, simulator regression thresholds,
failure signals and a tested cutover and rollback runbook. Compare stock
block cache and readahead settings. Keep the SSD cache and two-stage prefetch
experiments optional.

**Production exit** — agree on workload budgets, real provider costs,
alert routing, credential rotation and durability targets before launch.
Withhold any mode that misses recovery or resource budgets. Repeat build,
cold reopen, checkpoint, fault and rollback tests at every engine upgrade.

## M8 · Tier the shared RocksDB journal

Keep local storage mandatory. Extend the shared `RocksLog` open path, so
LocalLog and Raft use the same optional SST placement. Preserve WAL sync,
batch atomicity, persistent term and vote, membership, trim authority and
checkpoint directories. Keep the journal MANIFEST local even when the
working database uses cloud metadata. See the [recovery boundary](../architecture/rocksdb-s3.md#journal-placement-and-the-recovery-boundary).

- Select each store independently. Default local builds remain free of SDK
  dependencies. Keep the manager local. Shard migration records follow the
  placement of the store containing them.
- Bind each journal to one random prefix under its existing exclusive lock.
  Fail closed on an incorrect position, identity, endpoint or durability mode.
- Upload only immutable tables. Publish durable local references before
  RocksDB can retire the WAL. Retain existing unmodified local tables through
  upgrade. Reuse the same placement on offline opens and working-store rebuild.

**Implemented.** Both journal hosts use the same [table filesystem](../../crates/mako-rocksdb-cloud/native/journal.cc).
The [runbook](../operations/s3-simulation.md#choose-the-two-placements-independently)
covers new journals, one-way opt-in and working-store rollback.

## M9 · Qualify local recovery with remote tables

Exercise the direct and Masstree paths with both journal drivers. Cover a
process killed after a synchronous append, reopen with the WAL intact, table
rotation and compaction, cold reads, missing objects, failed uploads, rejected
configuration changes, trimmed snapshot transfer and leader replacement.
Verify that a tiered journal cannot be silently reopened without its binding.
Check a working-store rollback against the same journal.
The pass criterion is recovery of the acknowledged suffix with the original
local authority and referenced tables intact. Full disk loss is excluded.

See the [M8–M9 test matrix](../testing/s3-simulation/README.md#journal-tiering)
for the simulator results and limits.

## M10 · Qualify a real provider

Keep AWS disabled for this simulator exercise. A future production profile
needs opt-in HTTPS endpoints and region selection, scoped role credentials,
bounded retries, object identity checks independent of Moto ETags, observability
and object retention. Provide a verified path back to fully local journal
tables before a migration and rollback rehearsal. Qualify both stores under
representative workloads and enforce the deployment's operating budget.
Keep the default local build unchanged. This milestone does not introduce
remote commits or make local durable state optional.

## Remaining release checks

Before enabling any external endpoint, explicitly authorize a disposable
provider environment. Test IAM, TLS, credential refresh and real throttling.
Repeat cross-host race tests with prior writers fenced, simultaneous
membership changes, active migrations and leader loss during capture.
Measure live-node RAM, Masstree rebuild scans, end-to-end checkpoint pause,
tail latency, storage growth and restart time at deployment scale. The
current benchmark covers only the underlying working database.


Use the [development container](../developer/development.md) and fresh-process
runner for affected suites. Before release run the existing gates.

```sh
./docker_build.sh ci upper
./docker_build.sh ci replication
./docker_build.sh ci nativeRust
```

Keep native and S3 tests separate from the engine-free proof suite. Preserve
[build audits](../../scripts/check_native_rust_build.py) for default binaries
and add explicit coverage for the enabled profile. Extend the checked
[recovery rules](../../crates/sto-core/src/protocol/verified/recovery.rs)
and negative controls if assumptions change. Update the book, support matrix
and component inventory as implementation lands.

## Deferred work

Remote-only recovery, including best-effort restore with potential data loss, is out of scope. None of the following gates storage tiering.

- **Remote recovery archive.** Export pinned immutable bases and contiguous
  committed segments, including membership changes. Bind lengths, checksums,
  history, group and predecessor ranges. Publish an immutable inventory last.
  Track remote coverage separately from host checkpoints. Bound the backlog
  and report gaps honestly. Test total disk loss in an isolated verifier
  through the advertised position. A live member still uses Raft replacement.
- **Managed cluster restore.** Once all groups have export coverage, freeze
  routing and membership changes, drain transactions under valid authority,
  pin the manager and all shard positions, then verify and publish one cluster
  manifest. Test cross-shard Commit, migration and manager election. Refuse
  partial sets. Fence old authority before bootstrapping a restored cluster.
- **S3Log.** A future S3 commit driver needs a separate protocol for fenced
  ownership, immutable segments, conditional head publication, unknown outcomes,
  late requests, read authority and handover. It would change acknowledgement
  and failover semantics. Live file placement supplies none of those guarantees.
- **WAL savings.** Retain synchronous journal and application settings. Any
  later experiment needs a separate durability policy, forced discard of
  untrusted generations, power-loss tests and measured rebuild costs.
