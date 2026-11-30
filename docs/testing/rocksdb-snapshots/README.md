# Read-only snapshot qualification

The Rust facade now provides RocksDB-shaped snapshot handles, snapshot
gets/multi-gets/iterators, raw iterator traversal and ReadOptions::set_snapshot.
Both engine modes use durable HLC history in RocksDB metadata. The API selects
the newest available committed version at or below its boundary. It does not
promise timestamp closure, repeatable reads or an atomic cross-shard view.
Transaction snapshots remain unsupported. Routing changes invalidate handles,
and historical versions are retained indefinitely.

All builds, tests and proofs ran in the configured container on the working
branch based on `f5726dcfb5720d55e41345dfd86d84a00fbc9709`, including the preceding
uncommitted HLC work. Sources remained unchanged during each running check.
`results.json` records final changed-source hashes and uncompressed log hashes.
The unrelated Lion submodule was left untouched.

| Check | Result |
|---|---|
| Engine-free facade model suite | 17 passed |
| Facade compile-fail doctest | 1 passed |
| Isolated RocksDB transaction component | 29 passed |
| Native Rust API suite | 35 passed in fresh processes |
| Native participant and materialization suites | 20 passed in fresh processes |
| Final snapshot and participant boundary rechecks | 3 passed in fresh processes |
| RocksDB-only feature build, all targets | Passed |
| Strict Clippy, all targets of six affected packages | Passed |
| Upper gate, 32 CPUs | 226 scenarios, 1,609 verification checks, 35 semantic negative controls; 165.784 seconds |

The checks cover updates, inserts, deletes, binary keys, column families, raw
seek and reverse traversal, iterator bounds/errors, ownership of snapshot
options, foreign/reopened DB refusal, deferred admission errors and uncertain
cleanup. Storage tests cover late older commits, immutable duplicate replay,
conflicting-version refusal, restart and checkpoint installation. Native cases
cover direct RocksDB, Masstree, adopted native databases, remote/Raft reads,
routing-change refusal, engine switches and process-kill recovery of a pending
materialization gap. Prepared and private rows remain invisible. Participant
checks reject writes and locking after historical reads, and historical reads
after writes or locking.

The final native test checks the existing frozen-lane refusal exactly: Busy is
returned before the request consumes its sequence, so cleanup uses that same
sequence. Its first draft incorrectly expected Invalid. A test borrow-checker
error was fixed by dropping a rolled-back transaction before dropping its DB.
Neither correction changed the production refusal or relaxed the test oracle.

The copied upper report retains its own input hashes. After that run, the only
code changes clarified the unsupported transaction-snapshot error text and
corrected the new native test's expected refusal and cleanup sequence. The
final 17-case model suite, native participant recheck and strict Clippy passed
afterward. No verified module changed. Historical selection and native
persistence are tested implementations, not new Verus proofs. Performance and
sanitizer campaigns were not run for this Rust snapshot change.

Representative container commands:

```sh
cargo test --locked --manifest-path crates/Cargo.toml -p mako-rocksdb --lib
cargo test --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --features test-hooks -- --test-threads=1
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures,masstree-engine --test native
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features replication,rocksdb-engine,test-hooks \
  --test participant --test materialization
bash ci/upper.sh --cpus 32
```

Native runs used the configured `build_sto_perf` archive and its native library
environment. Snapshot-specific tests add no dependency to the engine-free gate.
See the [book](../../mako-book.md#read-only-snapshots) for usage and limitations.
