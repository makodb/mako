# Mako's RocksDB-Cloud file adapter

This directory vendors selected C++ sources from
[Tyler Denton's 11.8.1 port, commit 1ef4a5a](https://github.com/tdenton8772/rocksdb-cloud/tree/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b),
derived from [Rockset's cloud layer](https://github.com/rockset/rocksdb-cloud/tree/20a0918820ef89d71f4a059da4864db66678c38b).
The [upstream license statement](https://github.com/tdenton8772/rocksdb-cloud/blob/1ef4a5a1664a08a8d81ecc1a37eb551bfdcf307b/README.md#license)
offers Apache 2.0 or GPLv2. Retained notices are in [LICENSE.Apache](LICENSE.Apache),
[COPYING](COPYING) and [LICENSE.leveldb](LICENSE.leveldb) and the original source
headers. The port archive from GitHub codeload had SHA-256
`8c794f770272baa05c33f1af6d3ebb956824e0388807f2ef350997ea050b35bb`.

Only [sources.txt](sources.txt) and their headers are imported. The stock
RocksDB engine is supplied by the existing Rust dependency. Mako's native
bridge and safe API live in [mako-rocksdb-cloud](../../crates/mako-rocksdb-cloud).
The wrapper is restricted to a loopback S3 emulator. The working database
uses the cloud filesystem. Mako's [journal filesystem](../../crates/mako-rocksdb-cloud/native/journal.cc)
reuses its object provider for immutable SSTs and keeps the journal WAL
and MANIFEST local. Follow the [roadmap](../../docs/plans/log-centric-storage.md)
for release requirements.

## Integration changes

- `cloud/db_cloud_impl.cc` rejects the optional constant-size file manager
  that needs a virtual method in upstream RocksDB, releases handles on
  failed manifest publication and avoids mutating a live option after open.
  `cloud/cloud_log_controller.cc` supplies unsupported Kafka and Kinesis
  factories. Only the S3 implementation is linked.
- `cloud/cloud_storage_provider.cc` and its implementation header route both
  Sync and Fsync through local synchronization, rename and MANIFEST upload.
  Retain failed uploads locally. Never retry a failed close in the destructor.
- `cloud/cloud_file_system{,_impl}.cc` and corresponding headers keep local
  locks, take explicit bucket names, scope DBID mappings under the supplied
  prefix and suppress remote reclamation. A fresh create requires both an
  empty generation prefix and an empty local directory. Reopen verifies
  identity and refuses the inherited destructive clone fallback. All replicas and generations need
  independent prefixes. External code holds the generation lease.
- `cloud/aws/aws_s3.cc` checks scope, rejects bucket creation, deletion,
  cloning and transfer manager mode, uses conditional immutable SST uploads
  and validates ETag, length and exact byte ranges on reads. Every cloud
  file is written in one PUT. Bound SST size appropriately. Require an
  injected client and disable instance metadata discovery. Only ETag-bound
  range reads retry 429 and 503 responses.
- `cloud/cloud_manifest.cc` validates the header, record counts and epoch
  suffixes before building any local or remote filename.
- The library includes private RocksDB headers. On every upgrade compare
  the selected files with their source tree, review each marked change,
  check ABI compatibility and run the native, Rust and recovery suites.

## Native integration test

Use Linux, a C++20 compiler, binutils, the AWS SDK for C++ with S3 and
transfer libraries, and the existing static RocksDB build. Tested with GCC
14.2, AWS SDK 1.11.931, stock RocksDB 11.8.1 and Moto 5.2.7. Install
`moto[server]==5.2.7` in a Python virtual environment. Set
`ROCKSDB_SRC_DIR` to the pinned librocksdb-sys package's rocksdb directory,
`ROCKSDB_LIB_DIR` to its native output containing librocksdb.a and
`AWS_SDK_ROOT` to the SDK prefix containing include/ and lib/. From this
directory run the following command.

```sh
JOBS=4 tests/run.sh
```

The runner builds out of tree, audits the linked binary for one engine,
starts a temporary server on loopback and uses synthetic credentials.
Fresh processes exercise both metadata sync paths. One child exits immediately
after a synchronous local WAL write at 101. The next process opens a new
directory with creation disabled, checks marker 100 and the original 128 KiB
row and verifies conditional range requests. Only committed journal replay
can recover that missing suffix after loss of the original working directory.
The runner also tests bad prefixes, local lock contention, close and rename
errors, upload and manifest failures, immutable SSTs, denied reads and short
responses. A final scenario uses the [offline cleanup CLI](../../scripts/s3_sim_cleanup.py)
on two generations, retires the older one and checks a cold reopen of the
replacement. These checks do not exercise actual AWS or Mako transactions.
