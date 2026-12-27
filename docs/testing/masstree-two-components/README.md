# Masstree engine and transaction adapter qualification

Qualified on November 28, 2026, against baseline `135da1291`. The engine and
transaction adapter now have separate compilation and local tests. The engine
includes index bindings, ABI, allocator, RCU and thread support; it compiles
without STO or transactional rows. C++ row operations call the C++ index directly.
No native row operation calls back into Rust.

The existing Rust row bindings and tests moved into `sto-masstree`. New fused
owned and copied point reads combine lookup with value access. A short copy
buffer still needs a growth/retry call. Native read errors remain deferred until
STO checks for a transaction-local write. The shared read/write set, lock barrier,
validation, durable decisions and recovery protocol are unchanged.

## Results

| Check | Result | Evidence |
|---|---|---|
| Isolated engine | 28 fresh-process tests, four doctests, strict Clippy; 15 native sources and only two Rust packages | [Log](engine.log.gz), [dependencies](engine-dependencies.json) |
| Isolated transaction adapter | 48 fresh-process tests, four doctests, strict Clippy; native source/header and Cargo audits | [Log](adapter.log.gz), [dependencies](adapter-dependencies.json) |
| Runtime, RocksDB API and Rust workloads | 153 fresh-process tests with replication and both engines | [Log](runtime.log.gz) |
| Upper protocol | 221 executable scenarios, proofs and negative controls; 159.903 seconds on 32 CPUs, within the unchanged 300-second limit | [Log](upper.log.gz), [report](upper-report.json) |
| ASan | 76 component cases passed | [Report](address/tests.json), [manifest](address/manifest.txt), [log](address/gate.log.gz), [case output](address/case-logs.tar.gz) |
| TSan | 76 component cases passed | [Report](thread/tests.json), [manifest](thread/manifest.txt), [log](thread/gate.log.gz), [case output](thread/case-logs.tar.gz) |
| UBSan | 76 component cases passed | [Report](undefined/tests.json), [manifest](undefined/manifest.txt), [log](undefined/gate.log.gz), [case output](undefined/case-logs.tar.gz) |
| Tooling | 20 accounting, dependency and CI-selection controls; shell syntax and census checks passed | Checked-in tests under `scripts/tests` and `scripts/ci` |

Fused-read coverage includes binary keys, missing rows without allocation,
tombstones, empty/large buffers, historical visibility with current OCC versions,
pinned values surviving table destruction, concurrent inline/heap updates and
read-your-writes after write locks are acquired. Existing leaf predicate and
serializability tests exercise the new path as well.

Each sanitizer used a fresh native build. ASan and TSan also instrumented Rust,
using the pinned nightly and a previously built instrumented standard library;
the manifest records its hash, and the command checks its sanitizer hooks.
UBSan instruments native C++, not Rust. Existing Masstree TSan race and UBSan
bounds suppressions qualify those passes. ASan preserves the existing tree-root
leak suppression and the exact adapter quarantine case. No suppression or
quarantine inventory changed. These are component sanitizer results; runtime
tests ran without sanitizers. Upper proofs assume the storage contracts and do
not prove native memory safety.

No performance benchmark ran. The change adds 228 Source LOC across the engine
and adapter (71 and 157 respectively); moving bindings or combining accounting
rows is not a code reduction. The adapter is 4,427 Source / 8,544 Total LOC; the
engine is 37,890 Source / 47,987 Total LOC. The book's remaining optimization
proposals distinguish this completed fusion from unmeasured performance work.

## Reproduction

Run inside the development container, with Clang/libc++ 22 and Rust 1.97.1:

```sh
CI_BUILD_JOBS=32 bash ci/masstree_engine.sh
CI_BUILD_JOBS=32 bash ci/masstree_tx.sh
python3 scripts/upper_check.py --cpus 32
```

With the native linkage environment from the
[development guide](../../developer/development.md), run:

```sh
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --package mako-rocksdb --package mako-workloads \
  --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-rocksdb/masstree-engine,mako-rocksdb/native-fixtures,mako-workloads/replication,mako-workloads/rocksdb-engine
python3 -m unittest discover -s scripts/tests -p test_component_inventory.py
python3 -m unittest discover -s scripts/tests -p test_masstree_tx_component.py
python3 -m unittest discover -s scripts/ci -p test_select_gates.py
python3 scripts/component_inventory.py --check
```

The [sanitizer command](sanitizer-command.txt) records exact flags, package scope,
fresh build paths and the local instrumented-standard-library paths. Run it with
`address`, `thread` or `undefined`. The container needs
`--security-opt seccomp=unconfined` for sanitizer ASLR setup. This focused recipe
does not claim to replace the full runtime sanitizer gate.

## Corrections during qualification

The move exposed stale `masstree::rows::Budget` references and strict lint
findings: a duplicate unsafe-module attribute, native extension functions after
a test module, and the existing concurrent test's modulo style. These were
corrected; the initial [engine](engine-initial.log.gz),
[adapter](adapter-initial.log.gz) and [test lint](adapter-test-lint.log.gz) logs
are retained. No behavioral component or application test failed.

The first sanitizer invocation additionally selected the historical shared-STO
quarantine inventory. It stopped before execution because that list names
`local_version_tests::indeterminate_local_release_ignores_mixed_ordered_id`,
which was already absent from `sto-masstree` at the baseline. The final invocation
uses the current native-adapter inventory, as in the existing focused recipe;
every discovered test in all four selected packages executes. No missing test
was silently skipped and no inventory was edited. Initial failures are retained
under each sanitizer's `initial-inventory-failure.log.gz`.
