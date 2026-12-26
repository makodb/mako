# RocksDB-Cloud compatibility with Mako

Investigation on 2026-12-26 against Mako `a265ba514e`. All native experiments used
temporary files and a standalone C++ harness. No Mako runtime, dependency or
durability setting changed in that initial experiment. The subsequent
[integrated simulation](../s3-simulation/README.md) exercises the fixes and
the full runtime.

**Selected direction.** Extract the independent port's cloud layer for the
working database on unmodified RocksDB 11.8.1. The [design](../../architecture/rocksdb-s3.md)
and [roadmap](../../plans/log-centric-storage.md) cover manifest publication,
portable checkpoints and Rust integration. LocalLog and Raft retain authority
over committed ordering and replay.

## Versions and provenance

Rockset [merged 9.1.1 on May 15, 2024](https://github.com/rockset/rocksdb-cloud/pull/326),
soon after the [upstream release](https://github.com/meta/rocksdb/releases/tag/v9.1.1).
[RocksDB 11 arrived in 2026](https://github.com/meta/rocksdb/releases/tag/v11.0.4).
Rockset [continued adding patches](https://github.com/rockset/rocksdb-cloud/pull/367)
on the 9.1.1 base. I found no stated reason for stopping upstream upgrades.
The maintainers [explained the separate fork](https://github.com/rockset/rocksdb-cloud/issues/22)
in terms of SDK dependencies and cloud test infrastructure.

| Source | Compatibility result |
| --- | --- |
| [Mako's pinned engine](../../../third-party/rocksdb-rust/MAKO-PATCH.md) | Rust `rocksdb` 0.25.0 with `librocksdb-sys` 0.19.0+11.8.1. One native engine for rows, journals and migration metadata. |
| [Rockset 20a0918](https://github.com/rockset/rocksdb-cloud/tree/20a0918820ef89d71f4a059da4864db66678c38b) | Rust binding check failed. Its reader rejected new default-format SST files. |
| [Independent port 1ef4a5a](https://github.com/tdenton8772/rocksdb-cloud/commit/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b) | Smaller 11.8.1 port omitting Rockset replication. Used for the native tests below. |
| [Independent fork aa6d038](https://github.com/tdenton8772/rocksdb-cloud/tree/aa6d038c060555c09417181f0dc13bb690231b8a) | Also 11.8.1. Rust header and C++ syntax checks passed with its own source tree. No runtime test on this revision. |

### Scope of the 11.8.1 port

The [initial diff against upstream](https://github.com/tdenton8772/rocksdb-cloud/compare/abeebd9630f11bd08c28b7bd43c7bdfc62050654...1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b)
adds 46 files under the cloud directories, wires up CMake and changes one
native engine header. The [previous 9.1.1-based tree](https://github.com/tdenton8772/rocksdb-cloud/tree/9e5c751d281ed6715bd441258693e99e175048f7)
already included endpoint support and local SST mode options. Comparing its
cloud sources with the initial port isolates the following edits. Counts
include comments and exclude the removed replication test.

| Existing source file | Added / removed | Adaptation |
|---|---|---|
| [db_cloud_impl.cc](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/db_cloud_impl.cc#L195-L228) | +6 / −3 | Accept unique ownership from open and transfer it to the wrapper after reading identity. |
| [cloud_manifest.cc](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/cloud_manifest.cc#L21-L23) | +3 / −1 | Add the log number to the corruption callback. |
| [manifest_reader.cc](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/manifest_reader.cc#L21-L33) | +20 / −4 | Replace an inaccessible reporter and use upstream [next-file accessors](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/manifest_reader.cc#L245-L249). |
| [cloud_file_system_impl.cc](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/cloud_file_system_impl.cc#L1592-L1595) | +2 / −1 | Supply the temperature argument to `SetCurrentFile`. |

The sole engine change made [`OnAddFile` virtual](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/file/sst_file_manager_impl.h#L39-L42)
for optional file-size accounting. The experiment below omitted that feature.
The 31 additions and 9 deletions measure adaptation of existing cloud sources.
They exclude the integration, maintenance and qualification work in Mako.
The [author's merge report](https://github.com/tdenton8772/rocksdb-cloud/commit/2beffc1f02e27c80679cd722dc30b9b51df15082)
describes a successful service restart and says the full cloud suite had
not run at that point. [Later cache and remote compaction changes](https://github.com/tdenton8772/rocksdb-cloud/pull/1)
are outside the minimum port.

### Changes relevant to Mako

- **Tables.** Format 7 became available in 10.4 and [became the default in 10.11](https://github.com/meta/rocksdb/blob/v11.8.1/HISTORY.md#L182-L191).
  [Rockset's reader stops at 6](https://github.com/rockset/rocksdb-cloud/blob/20a0918820ef89d71f4a059da4864db66678c38b/table/format.h#L163-L167).
  Changing the write option leaves existing files untouched.
- **Build and APIs.** [10.7 requires C++20](https://github.com/meta/rocksdb/blob/v11.8.1/HISTORY.md#L245-L261).
  [11.0 removed older DB open overloads and a slice transform callback](https://github.com/meta/rocksdb/blob/v11.8.1/HISTORY.md#L155-L170).
  The cloud implementation also includes private RocksDB headers, so each
  engine upgrade needs a source-level check.
- **Defaults and I/O.** 10.7 switched the default block cache from LRU to
  HyperClockCache. [11.5 prefers LZ4 over Snappy](https://github.com/meta/rocksdb/blob/v11.8.1/HISTORY.md#L46-L64)
  for new tables when available. The [journal disables compression explicitly](../../../src/deptran/raft/store/src/rocks.rs#L42).
  [11.8 added asynchronous read APIs](https://github.com/meta/rocksdb/blob/v11.8.1/HISTORY.md#L4-L16).
  Benefits depend on the filesystem and caller.

## Checks performed

**Rust binding.** A temporary package used a copy of
[`mako-rocksdb-store/src`](../../../crates/mako-rocksdb-store/src/lib.rs),
the workspace's patched Rust wrapper and `self_cell` 1.3.0. I regenerated
`librocksdb-sys` bindings from each candidate's `include/rocksdb/c.h` before
`cargo check --lib` with Rust 1.97.1. This was a type check with external library
paths set to skip the bundled C++ build. Both 11.8.1 ports had byte-identical
C headers to Mako's dependency. The 9.1.1 fork produced 19 errors in the
wrapper, including 13 missing functions, four missing constants and two
signature mismatches. Mako uses the missing
[WAL verification setter](../../../crates/mako-rocksdb-store/src/lib.rs#L80-L93).
Neither port exposes `DBCloud::Open` through that C header.

**File compatibility.** I wrote a key with the 11.8.1 library, flushed, then
created a native checkpoint. I repeated this with explicit table format 6.
I compiled each version's `Footer::DecodeFrom` in isolation and fed it the
actual SST bytes. A successful footer decode covers only the file format.

| Input from 11.8.1 | Rockset 9.1.1 decoder | Independent 11.8.1 decoder |
| --- | --- | --- |
| Default format 7, database and checkpoint | Rejected as unsupported format 7 | Accepted |
| Explicit format 6, database and checkpoint | Accepted | Accepted |

**Native cloud build.** GCC 14.2, C++20, AWS SDK for C++ 1.11.931. With
`USE_AWS` enabled, syntax checks passed on all cloud sources listed in the
respective CMake files, 13 for the small port and 14 for the later fork.
To link the small port against the unmodified 11.8.1 engine I made two
adjustments in scratch space.

1. Omit the optional constant-size SST manager and reject requests for it.
   Its [override](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/db_cloud_impl.cc#L28-L55)
   depends on making an internal engine method virtual.
2. Link the existing unsupported Kafka and Kinesis controller stubs by
   compiling their two translation units without the streaming features.
   The [CMake source list](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/CMakeLists.txt#L1108-L1121)
   omits both factories, leaving two unresolved symbols when opening the
   cloud database. The S3 implementation retained AWS support.

## Cold reopen and crash results

The harness used Moto 5.2.7 on loopback with synthetic credentials, one writer,
one column family, remote-primary SSTs, local WAL, synchronous writes, strict
WAL recovery, WAL tracking and paranoid checks. Each reader ran in a new
process with a fresh directory, the same object prefix and creation disabled.

| Experiment | Observed outcome |
| --- | --- |
| Mako's `use_fsync=true`, flush and close | Cold open failed twice. The object trace showed the SST and CLOUDMANIFEST uploads but no MANIFEST upload. |
| Diagnostic control with `use_fsync=false` | The manifest was uploaded and cold reads worked. Synchronous writes remained enabled. |
| Scratch fix with `use_fsync=true` | Cold reads returned the flushed batch. The trace showed partial GETs for the remote table. |
| Flush position 100, sync-write 101, then exit immediately without destructors | Cloud-only reopen returned position 100 and the earlier value. These were synthetic row markers. No Mako journal was available to the reader. |
| Native checkpoint after the fix | Creation returned success. Plain 11.8.1 could not open the checkpoint. Its CURRENT named a numbered manifest, the directory held an epoch-named manifest, and the SST was remote. |
| Isolated one-SST export control | Copying the manifest and remote table under their logical names in a fresh directory let plain 11.8.1 read the original value. |

**Cause of the cold-open failure.** RocksDB [selects Fsync or Sync](https://github.com/meta/rocksdb/blob/v11.8.1/file/writable_file_writer.cc#L522-L534).
The port's [Fsync only calls the local file](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/include/rocksdb/cloud/cloud_storage_provider_impl.h#L76-L78).
Only [Sync renames and uploads the manifest](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/cloud/cloud_storage_provider.cc#L204-L238).
The scratch fix kept each local sync operation and shared the subsequent rename
and publication logic. Keep Mako's fsync policy.

## Remaining integration work

Extract the small port's file and open helpers behind the working store's
open and checkpoint operations. Keep the journal and migration stores local.
Give each writable replica and generation a distinct destination. Preserve
[strict startup](../../../crates/mako-runtime/src/node.rs#L432-L438) and
[native checkpoint validation](../../../crates/sto-rocksdb/src/checkpoint.rs#L311-L327).

Before adoption, test remote restore with an exact, pinned file inventory and
committed journal replay, including pending prepares, history, deletions and
receipts. The one-file export control cannot select the correct files across
compaction or writer epochs. Test multi-family atomicity, publication failures,
checkpoint transfer, replica replacement and real S3. The existing Masstree
mode [still scans every table on restart](../../../crates/mako-runtime/src/log.rs#L265-L294).
No full Mako cluster, production bucket or performance benchmark was exercised.
