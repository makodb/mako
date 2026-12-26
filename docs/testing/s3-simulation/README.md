# S3 simulation results

On 2026-12-26 we exercised the opt-in working store against Moto on loopback,
starting from Mako `a265ba514e`. The tests used stock RocksDB 11.8.1,
the [extracted file adapter](../../../third-party/rocksdb-cloud-adapter/README.md)
and the normal Mako runtime. LocalLog and Raft still own durability.
The result qualifies a **single-host simulation**. No AWS bucket, credentials,
IAM policy, regional failure or real cloud price was tested.

## Reproduce

Use Linux, Rust with the locked workspace, a C++20 compiler, libclang,
binutils and a virtual environment with `moto[server]==5.2.7`. The test used
GCC 14.2, Rust 1.97.1 and AWS SDK for C++ 1.11.931 with shared Core, S3,
Transfer and CRT libraries. Set `AWS_SDK_ROOT` to the SDK installation with
`include/` and `lib/`. The SDK is optional for local builds. Cargo supplies
the engine. If reusing an archive, set `ROCKSDB_LIB_DIR` and `ROCKSDB_STATIC=1`
only for the matching pinned archive. The C++ tests additionally need
`ROCKSDB_SRC_DIR` pointing at the bundled `librocksdb-sys-0.19.0+11.8.1/rocksdb`
tree and `ROCKSDB_LIB_DIR` pointing at the directory containing `librocksdb.a`.

```sh
export AWS_EC2_METADATA_DISABLED=true
export LD_LIBRARY_PATH="$AWS_SDK_ROOT/lib:${LD_LIBRARY_PATH:-}"
export CARGO_PROFILE_DEV_DEBUG=0
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime \
    --features s3-sim --bin mako_node --bin mako_admin --bin mako_s3_recovery
python3 scripts/run_s3_sim.py --direct
python3 -B scripts/test_s3_sim_cleanup.py -v
JOBS=8 bash third-party/rocksdb-cloud-adapter/tests/run.sh
bash crates/mako-rocksdb-cloud/native/tests/checkpoint_test.sh
```

The Python runner creates an isolated Moto server and bucket, exports the
port and fault controls to its children, and tears the server down on exit.
The direct build covers both LocalLog and Raft. For both transaction engines,
configure the normal Masstree native dependencies. The reference run built
the `MASSTREE_TX` CMake profile with Clang 22 and libc++ and used the following
environment. Set `LIBCXX_DIR` to the directory with libc++ and libc++abi.

```sh
export MAKO_BUILD_DIR="$PWD/build/s3-masstree"
cmake -S . -B "$MAKO_BUILD_DIR" -G Ninja -DMAKO_BUILD_PROFILE=MASSTREE_TX -DCMAKE_BUILD_TYPE=Release
cmake --build "$MAKO_BUILD_DIR" --target mako_native_storage
export MAKO_MTREE_NATIVE_INTEGRATION=1
export MAKO_MTREE_NATIVE_LIB_DIRS="$MAKO_BUILD_DIR:$LIBCXX_DIR"
export MAKO_MTREE_NATIVE_LIBS="static:-bundle=mako_native_storage,dylib=c++,dylib=c++abi,dylib=numa,dylib=pthread"
export LD_LIBRARY_PATH="$LIBCXX_DIR:$LD_LIBRARY_PATH"
python3 scripts/run_s3_sim.py
```

For the bridge sanitizer test, start the [runbook fixture](../../operations/s3-simulation.md#prepare-the-simulator),
set `MAKO_S3_SIM_PORT` to its port and run
`bash crates/mako-rocksdb-cloud/native/tests/bridge_asan.sh` with nightly
Rust and Clang. AddressSanitizer and leak detection covered the bridge,
adapter and Rust boundary. The prebuilt engine and SDK were uninstrumented.

## Coverage by milestone

The final isolated runner passed 16 cases with `--direct` and 20 with
Masstree enabled, including shared cases in both runs. The full run observed
542 HTTP 206 responses, three denied GETs, one throttled GET and one lost
PUT response. The runner also injected an older MANIFEST write into the
abandoned prefix and checked that the live adapter attempted no deletes.

| Gate | What passed |
| --- | --- |
| M1 | Linked engine audit, conditional SST writes, Fsync and Sync, byte ranges, open and close errors, upload and rename failures, strict identity checks, 18 malformed cloud manifests and an abrupt stop. A remote-only reader saw flushed 100 and could not see WAL-only 101. |
| M2 | [Binding tests](../../../crates/mako-rocksdb-cloud/tests/portable.rs) covered family discovery, scans, snapshots, iterator lifetime and reopen without local SSTs. The simulator node linked one static engine. The default local node had no AWS SDK dependency. |
| M3 | [Offline recovery](../../../crates/mako-runtime/tests/rebuild.rs) exercised seed data, history, tombstones, unresolved prepares, saved decisions, a stopped Raft member, invalid authorities and process kills during staging, replay and both publication steps. |
| M4 | [Native checkpoint tests](../../../crates/mako-rocksdb-cloud/native/tests/checkpoint_test.cc) and the binding tests covered compaction, damaged and short files, failed output, and a stock reopen without the simulator. The runtime also compares the recovered protocol metadata and applied position before host publication. |
| M5 | [Fault tests](../../../crates/mako-runtime/tests/s3_faults.rs) checked the old checkpoint **on disk** and reconstructed the acknowledged suffix after a successful MANIFEST PUT lost its reply. Denied table and MANIFEST reads failed closed. A throttled range recovered. Replaying a stale publication into the old namespace did not affect its replacement. |
| M6 | [Cutover tests](../../../crates/mako-runtime/tests/s3_sim.rs) covered local and Raft journals with direct RocksDB and Masstree, restart, crash, missing working files and rollback. The migration-enabled case retried an old gateway request twice without overwriting newer data. [Three-member tests](../../../crates/mako-runtime/tests/s3_raft_transfer.rs) installed a trimmed snapshot, lost the leader and committed with the recovered voter in both modes. |
| M7 | [Eight cleanup cases](../../../scripts/test_s3_sim_cleanup.py) and the native rehearsal covered pins, writer exclusion, mismatched scopes, late changes, interruption, conditional deletion and reopening the replacement. All five simulator performance checks below passed. |

Other checks passed in the local profile. The native RocksDB API passed 37
cases in **fresh processes** via `scripts/run_native_rust_tests.py`.
Running them all in one process reproduced four failures involving shared
sharding state. The Raft protocol suite passed 27 tests with one ignored.
The engine-free upper gate and dynamic Raft membership gate passed in an
isolated build container using a copy of tracked sources plus this work.
The membership proof verified 617 specification, 543 core and 18 host checks,
and rejected 33 negative controls. Neither proof verifies the native adapter
or S3 behavior. Full release CI and live-provider qualification remain separate.

## Cost and latency experiment

[Raw measurements](measure.json) cover a single development build run, one
replica, 1,024 records, 512-byte values and 4,608 foreground operations.
The benchmark drives RocksDB directly. It includes sync writes, overwrites,
flushes, compaction, a portable checkpoint, reopen and two read passes.
These numbers exclude transaction coordination and consensus. The checkpoint
time excludes Mako's additional application validation. Cold open measures
a new database handle and cold block cache. The OS page cache was not cleared.

```sh
python3 scripts/measure_s3_sim.py --records 1024 --value-bytes 512 \
    --max-checkpoint-ms 500 --max-read-p99-us 20000 \
    --max-peak-bytes 268435456 --max-rss-bytes 268435456 \
    --max-requests-per-op 0.1 --compare-cache-bytes 65536 \
    --compare-readahead-bytes 65536 --output docs/testing/s3-simulation/measure.json
```

| Measurement | Local | Simulated S3 |
| --- | ---: | ---: |
| Foreground ops/s | 22,540 | 7,830 |
| Sync insert p50 / p99, µs | 38.1 / 53.8 | 41.1 / 58.1 |
| First read pass p50 / p99, µs | 20.8 / 57.0 | 21.4 / 2,837.9 |
| Warm read pass p50 / p99, µs | 20.0 / 31.6 | 20.6 / 29.7 |
| Checkpoint, ms | 0.59 | 27.79 |
| Cold open, ms | 28.72 | 101.74 |
| Compaction bytes read / written | 813,649 / 543,363 | 822,511 / 543,363 |
| Peak sampled local allocation, bytes | 78,643,200 | 78,102,528 |
| Peak process RSS, bytes | 39,931,904 | 53,452,800 |
| Process CPU, seconds | 0.45 | 0.69 |

There were 210 requests, including 155 range GETs, and 1,359,937 bytes
remained in the simulated bucket. Total traffic was 0.0456 requests and
721.4 HTTP body bytes per foreground operation, including maintenance.
Disk sampling at roughly 5 ms can miss short peaks. CPU and RSS exclude Moto.
The tiny fixture shows little peak disk reduction. Cold misses and checkpoint
copies dominate the additional latency. Warm cache results alone would
overstate the benefit.

For an illustrative cost, 177 reads and metadata checks at 1 unit per 1,000,
33 lists and writes at 2 units per 1,000 and storage at 1 unit per GiB-month
give **0.2443 synthetic units** for the run plus one month of retention.
Override `--read-rate`, `--other-rate` and `--storage-rate` for a different
model. It excludes transfer, compute and other charges. The five limits in
the command are local regression alarms chosen for this exercise. They do
not establish a production budget. Zero-request and tiny-RSS limits were
also exercised as negative controls.

Separate single-flush probes compared the default 32 MiB block cache with
a 64 KiB LRU. Range reads rose from 156 to 303 and warm p99 from 31 µs
to 3.08 ms. Explicit 64 KiB scan readahead left range reads at 156 and took
30.39 ms versus 29.64 ms. Keep stock settings for this workload. A bounded
SSD cache and two-stage prefetch are still independent experiments.
