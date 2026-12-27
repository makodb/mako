# Component accounting

Treat the transaction manager as one logical component across single-participant
and multi-participant execution. RocksDB transaction support and Masstree
transaction support each form a separate component. Keep the Masstree index
and its ABI/native support separate from its transaction adapter. Cargo packages and support directories are
accounting units within these components.

List a component separately only when it can be developed, compiled and tested
on its own, with other components accessed through defined interfaces. Record
its owned code, provided/required contracts and local build/test entry points.
Dependencies through those contracts are allowed. A directory, Cargo package
or LOC subtotal alone does not establish a component boundary. Cross-component
integration tests are additional coverage, not the component's only test suite.
The tests/models/tooling row is a shared accounting group, not a component.

The table now has thirteen implementation components and one shared support
group. Distributed STO owns reusable transaction behavior, and the node runtime
owns concrete effects. Both deployment sizes use the same OCC+2PC driver.

| Component | What it contains | Source LOC | Total LOC |
|---|---|---:|---:|
| Distributed STO | OCC, object contracts, clocks, generic OCC+2PC, range guards and verified decisions | 28,121 | 48,848 |
| Mako node runtime | Shared KV sessions, node and manager services, administration CLI, RPC/storage/log effects, migration and recovery I/O | 31,528 | 65,432 |
| RocksDB transaction support | Transactional rows, conflict handling, prepare/install and recovery in sto-rocksdb | 5,947 | 10,823 |
| Masstree transaction adapter | Native C++ rows/buffers, thin STO callbacks and safe Rust participant API | 7,199 | 14,262 |
| RocksDB-compatible Rust API | Database, transactions, batches, column families, HLC snapshots and embedded replica controls | 1,597 | 4,294 |
| Turso SQL frontend and storage | Turso adapter, C API, embedded SQL CLI, catalog and logical trees over shared KV sessions | 9,892 | 52,224 |
| MongoDB compatibility | Wire protocol, document operations, sessions, transactions and native helpers | 180,234 | 197,159 |
| Sharding and migration | Routing, ownership and range transfer through storage and range-guard contracts | 16,903 | 32,658 |
| Raft and durable log | Consensus, replication host and shared local/replicated journal storage | 18,814 | 29,025 |
| SRPC | RPC transport, serialization, reactor/fibers and platform bindings | 20,994 | 38,696 |
| Masstree engine | Ordered index, Rust bindings, native ABI, allocator, RCU and thread registration | 37,948 | 48,067 |
| RocksDB storage contracts | Atomic byte-store contracts over the maintained rocksdb crate | 802 | 1,781 |
| Rust workloads | TPC-C, micro workload, benchmark configuration/CLI and mako_bench | 2,925 | 4,248 |
| Tests, models and tooling | Cross-component tests, models, benchmarks, automation and historical material | 7,713 | 393,219 |
| **Total** | | 370,617 | 940,736 |

LOC means nonblank lines including comments and inline tests/proofs. Source
excludes separate test, proof and tooling files; Total includes all categories.
External RocksDB and the pinned upstream Raft specification source archive are excluded.
Separate proof files count as Proofs in the detailed census; executable Verus
modules with inline proofs remain Source. Workload implementations now count as Source in
their own leaf component; the executable entry point remains Aux. The
[book](docs/mako-book.md#component-size-and-interfaces) and
[inventory](docs/architecture/component-inventory.json) record the rules.

## MongoDB compatibility boundary

`mako-mongodb` serves the [MongoDB 8.0 core workflows](spec/mongodb/8.0/v1/README.md).
Its storage adapter calls `sto-rocksdb` for transactions and snapshots and
`raft-host` for replicated execution. The calendar, collation, compression
and decimal packages belong to this component. Keep the executable
specification, observers and distributed test harness in shared support.

Build with `bash scripts/mongodb_container.sh bash scripts/test_mongodb.sh native`
and run component tests with `bash scripts/mongodb_container.sh bash scripts/test_mongodb.sh units`.
The [driver and server suites](tests/mongodb/distributed/README.md) cover
integration against three-voter groups.

## RocksDB-compatible API boundary

The facade's owned production dependencies are `sto-core`, `mako-runtime`
and `mako-kv`. STO supplies wire/journal contracts. Shared KV sessions delegate
to the runtime's transaction services.
Routing goes through the transaction layer's routed point and scan methods.
Keep `mako-sharding` as a development dependency for the migration integration
test that sends control requests. Do not turn that test dependency into a
production edge. The book's component diagram distinguishes both paths.
The optional `native-fixtures` feature enables upstream RocksDB only for native
file-format integration tests. Keep it out of the engine-free upper gate and
enable it in native test, quality and sanitizer targets.

## SQL and shared KV boundary

`mako-kv` owns shared session, staged-write and retained-reader contracts plus
runtime connection ownership. It belongs to the node runtime and is consumed
by the SQL and RocksDB interfaces. Keep SQL independent of the RocksDB facade. Historical
HLC reads are relaxed raw-KV reads; SQL requires certified fixed views.

`mako-sql`, `mako-sql-cli`, `mako-sql-capi` and `mako-sql-storage` form the SQL component. Turso
parses and executes SQL through logical cursors. Mako owns transactional table,
index and catalog objects, commit decisions, replication and recovery. Do not
route persistent SQL through a SQLite VFS or a separate frontend commit log.
The pinned Turso checkout and patch series have their own source identity;
the logical LOC table counts the four Mako Rust packages.

`mako-sql-corpus` is test tooling. It adapts the pinned upstream SQL runner to
the public Mako SQL API. Keep corpus and fixture dependencies out of production
packages. It belongs to the shared tests/models/tooling group.

The SQL workspace is a leaf and normal Mako builds do not require Turso.
Inside the container, `bash ci/sql.sh storage` tests logical trees independently;
`model` tests the patched frontend with a model backend. `adapter` and `cli`
exercise composition with real Mako storage. Use `SQL_STORAGE_ENGINE=masstree`
and the native link environment for the optional engine. Follow the remaining
compatibility and recovery gates in [the SQL plan](docs/plans/turso-sql.md).

Use `adapter-model`, `adapter-model-capi` and `adapter-model-c-fixtures` for the
production adapter over the shared KV model. The C fixture runner reports
unavailable model contracts as harness failures, even if SQL accepts the error.

## RocksDB transaction component

`sto-rocksdb` owns transactional RocksDB rows, conflict handling, prepared state,
installation and recovery. It depends on `sto-core` and `mako-rocksdb-store`,
with no Masstree, runtime, RPC or Raft dependency. Its owned API includes
`Database`, `Table`, `Worker`, `Transaction`, `Prepared` and `Checkpoint`.
The node runtime owns `mako-storage-rocksdb`. This adapter connects the
storage API to `mako-storage-api`, just as
`mako-storage-masstree` connects the Masstree transaction component.

Inside the container, build with `cargo build --locked --manifest-path
crates/Cargo.toml -p sto-rocksdb`. Run its component tests with `cargo test
--locked --manifest-path crates/Cargo.toml -p sto-rocksdb --all-targets
--features test-hooks -- --test-threads=1`. These commands compile RocksDB
and STO dependencies without the node runtime or Masstree.

## Masstree engine

The engine owns `src/masstree`, `masstree`, `mtree-sys` and generic native
support. ABI, allocator, RCU and thread registration are internal support for
this component, not a separate component. The `MASSTREE_ENGINE` profile excludes
`mtree_rows.cc` and all STO packages. Run `./docker_build.sh ci masstreeEngine 32`
for isolated compilation, dependency/symbol audits, engine tests and strict
Clippy. Use `masstree_engine_build` for compilation without tests. Preserve
engine tests separately from transaction adapter tests.

The adapter borrows checked native tree/worker handles through `masstree::ffi`.
It retains the tree and uses workers only on their attaching thread. C++ row
operations call the C++ index directly through `mtree_index.h`; they never call
back into Rust. Do not introduce a second value index or nested language bridge.

## Masstree transaction component

`sto-masstree` and `sto-masstree-api` compile and test independently through
`./docker_build.sh ci masstreeTx 32`. The `MASSTREE_TX` CMake profile builds only
these libraries and their core/index dependencies. Its default build runs no
tests; `masstree_tx_tests` runs native row, adapter and ownership tests plus doctests.
Use the fresh-process runner for native cases. The component gate also runs the
wrapper's strict Clippy check and audits declared and compiled dependencies.
RocksDB, SRPC, Raft and the application runtime must remain outside this build.

The adapter implements `sto-core::TObject` locking, validation, installation and
cleanup against native C++ row operations. C++ owns committed buffers, row locks,
versions, histories and allocation/reclamation. Rust holds safe native handles
and forwards the STO contract; STO owns the sole live read/write set. The wrapper exports owned `Database`,
`Worker`, `Table`, `Transaction` and `Participant` APIs, replay and checkpoints.
`mako-storage-masstree` belongs to the runtime and consumes this interface.
The wrapper depends only on `sto-core`, `sto-masstree` and the
Masstree index API. It must not depend on `shard-host-core`,
sharding, runtime, RPC, Raft or workloads. Core OCC tests and
Masstree index tests remain separate suites. See the
[book](docs/mako-book.md#masstree-transaction-component) for commands and boundaries.

The native row accounting unit includes `src/mako/storage/mtree_rows.{cc,h}`.
The safe bindings live in `crates/sto-masstree/src/rows.rs`, and their tests in
`crates/sto-masstree/tests/native_rows.rs`. They compile with the transaction
adapter. The generic index and RCU/thread ABI belong to the Masstree engine.
The old Rust row registry, alternative layouts, fixed-u64 store, resolved caches
and Rust C storage ABI are retired. Frozen redo comes from STO items and retains
native buffers until serialization. Keep this boundary free of a second
transaction manager or mutation ledger. See the
[native row plan](docs/plans/native-masstree-rows.md).

## Sharding and migration boundary

`mako-sharding` and `shard-host-core` own routing, ownership, admission, migration
actors and storage-host decisions. They have no Cargo dependency on `mako-runtime`,
`sto-core` or the transaction coordinator. They still require the runtime's
transaction concurrency guarantees: publish frozen admission, reject new access
to that range, and drain earlier admitted work before final transfer. Prepared
or unresolved work must retain protection until safely resolved. Migration row
effects use the runtime's transaction locking/validation/commit path. The
application runtime calls their
public routing/admission/control APIs and supplies storage/RPC callbacks through
`HostAbi`, plus the typed `range_lock::{RangeLocks, RangeGuard}` contract.
`Source`, `Store`, `RawStore` and `DurableKv` define
the protocol's storage and persistence contracts.

The shared transaction layer implements range exclusion in
`sto_core::protocol::range_lock`, reexported by `mako-storage-api`. Each runtime Store
owns one range-lock domain for either data engine. Reservations block newly
admitted overlapping access; earlier admission pins may finish. Migration I/O
requires a drained, range- and shard-bound scope. Guard drop never unlocks;
explicit completion follows terminal ownership publication and cleanup.
Recovery invalidates old guard incarnations and reconstructs reservations.
Drain is currently conservative across all earlier shard work.
Run `cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_range_lock`
in the container for the engine-free contract suite. Sharding owns migration
policy; the shared transaction layer owns exclusion and its local tests.

The following local checks run inside the development container:

```sh
cargo build --locked --manifest-path src/cluster/Cargo.toml --no-default-features --features protocol
cargo test --locked --manifest-path src/cluster/Cargo.toml --no-default-features --features protocol
cargo build --locked --manifest-path crates/Cargo.toml -p shard-host-core
```

The protocol profile excludes RocksDB, Masstree, SRPC, Raft and the transaction
manager/runtime. The full `mako-sharding` package also has local host/metadata
tests, run with `cargo test --locked --manifest-path src/cluster/Cargo.toml`.
That default profile includes its RocksDB metadata adapter and builds RocksDB;
it still does not require the transaction manager or application runtime.
`shard-host-core` is checked by Verus, not executable unit cases. Its proofs and
the sharding proofs run in `ci/upper.sh` and the extended sharding proof gate.

Application-specific migration workers, transactional row effects, logging and
SRPC wiring remain in `crates/mako-runtime/src/migration*.rs`, counted under
node runtime. Those adapters require separate integration tests.
They do not move into the sharding component just because they handle migration.

## Rust workload boundary

`mako-workloads` owns TPC-C, the micro workload and `mako_bench`. No component
may depend on it, including through development/build dependencies or source
includes. `scripts/check_workload_boundary.py` enforces that rule with negative
controls in both application build profiles. `rust_workload_tests` runs its
local/integration suite; performance measurement stays weekly/manual.

## Component ownership

- Distributed STO: `sto-core`.
- Mako node runtime: `mako-kv`, `mako-runtime`, `mako-storage-api`, `mako-storage-masstree`, `mako-storage-rocksdb`.
- RocksDB transaction support: `sto-rocksdb`.
- Masstree transaction adapter: `sto-masstree`, `sto-masstree-api`, `native-masstree-rows`.
- RocksDB-compatible Rust API: `mako-rocksdb`.
- Turso SQL frontend and storage: `mako-sql`, `mako-sql-cli`, `mako-sql-capi`, `mako-sql-storage`.
- MongoDB compatibility: `mako-mongodb`, `mako-mongodb-calendar`, `mako-mongodb-collation`, `mako-mongodb-compression`, `mako-mongodb-decimal`.
- Sharding and migration: `mako-sharding`, `shard-host-core`.
- Raft and durable log: `raft-core`, `raft-host`, `raft-store`.
- SRPC: `srpc`, `srpc-native`.
- Masstree engine: `native-masstree`, `masstree`, `mtree-sys`, `native-storage-support`.
- RocksDB storage contracts: `mako-rocksdb-store`.
- Rust workloads: `mako-workloads`.
- Tests, models and tooling: `mako-sql-corpus`, `mako-history`, `sto-test-datatypes`, `raft-replay`, `srpc-bench`, `srpc-rust-source-audit`, `srpc-verify`, `historical-models`, `protocol-models`, `mongodb-spec`, `mongodb-tests`, `mako-spec-observer`, `system-tests`, `repository-tooling`.

## Supported storage paths

Keep the distributed RocksDB transaction path, with optional Masstree acceleration.
Both modes use the common OCC + 2PC protocol and local/Raft journal. With
Masstree, transactions run on a full in-memory committed image. Committed
effects reach RocksDB in bounded batches, not only at checkpoints. Recovery
replays the committed gap from the log.

The standalone `mako-cache` and `mrx` engines, cache-only `mako-engine*` facades,
`mrxdb` C API, `mtx` ABI, cache-only clock sequence, tools and CI entry points
are retired. Shared byte-store contracts moved into
[`mako-rocksdb-store`](crates/mako-rocksdb-store/src/bytes.rs), and the timestamp type
moved into [`sto_core::clock`](crates/sto-core/src/clock/timestamp.rs). No cache feature or
cache engine remains in the active Cargo graph. Historical cache reports record
earlier revisions. See the [retirement plan](docs/plans/retire-standalone-caches.md).

A one-shard deployment uses the same distributed runtime and transaction
protocol as a multi-shard deployment. The separate RocksDB/Raft service,
RPC/C client API and native optimistic benchmark wrapper are retired. See the
[service retirement plan](docs/plans/retire-rocksdb-raft-service.md).

The row, log and migration-metadata adapters share `rocksdb = 0.25.0` and its
pinned native RocksDB 11.8.1. Keep native ownership and FFI in upstream. Preserve
Mako durability, recovery and snapshot contracts in the small safe adapters.

## Core and runtime test boundaries

Test shared OCC through `cargo test --locked --manifest-path crates/Cargo.toml
-p sto-core -p sto-test-datatypes`. Verify shared protocol decisions through
`ci/upper.sh`, using model storage and transport contracts. The runtime composes
those contracts with real components; its integration tests run separately.
These commands run inside the development container.

Refresh the ledger with `python3 scripts/component_inventory.py --write`, then
recompute the logical table from the ownership list. `--check` validates the
JSON ledger and generated book inventory, not the logical snapshot tables.

## Distributed STO boundary

`sto-core` owns OCC, retained participants, clocks, generic OCC+2PC coordination,
journal/wire contracts and verified transaction decisions. `protocol` enables
network protocol types and the driver; storage components need only
`distributed`. Neither feature imports runtime, sharding, RPC, Raft or an engine.
`mako-runtime` provides node services and concrete effects, including gateway
routing policy. Raft owns log retention and has no STO dependency.

The former `mako-clock`, `mako-protocol-core` and `mako-protocol` packages are
retired. Do not recreate wrapper packages under those names. Keep canonical
verified files under `sto-core/src/protocol/verified`; preserve the source audit
and semantic controls. Historical scalar coordinator coverage lives under
`sto-core/verification` and must stay outside production exports. Run
`python3 scripts/upper_check.py --cpus 32` for the engine-free gate and
`python3 scripts/check_sto_boundary.py` for dependency controls, inside the
container. Full STO tests use `-p sto-core --all-features`; native storage tests
remain separate and use the fresh-process runner.

## Storage format compatibility

Support the current native RocksDB user-family layout and local/Raft journal.
Do not retain old Mako format readers or upgrade tools during this development
phase. Ordinary RocksDB adoption and restarting with Masstree enabled or disabled
remain supported. Keep rejection checks for unsupported or damaged directories;
never silently recreate their data or log.

## Manager process boundary

Run cluster authority in `mako_manager`, with no user-row engine or Masstree.
`src/cluster/manager.rs` owns the coordinator and control driver; it calls a
metadata/authority/peer contract. `mako-runtime::manager` supplies discovery,
SRPC and the common RocksDB local/Raft journal. These remain within the sharding
and node-runtime components, respectively. Do not create a second transaction
manager or give data shard zero implicit control authority.

Data shards own migration participants, range guards and OCC+2PC. Manager
failure must not discard prepared protection or turn a saved Commit into Abort.
Keep the native manager build independent of the Masstree archive and retain
separate process tests for manager outage, failover and recovery.


## Logical shard registry

Keep immutable catalog geometry separate from live logical membership. The
manager persists registry changes and idempotent receipts in its existing
local/Raft log. `mako-sharding::registry` owns lifecycle decisions; the runtime
supplies admission, epochs, readiness and transaction completion evidence.
IDs and endpoints are permanent identities. New data leaders must refresh
membership before admission. A delayed notification cannot certify a new term.

Drain closes new coordination but retains participants for owned ranges. Remove
closes all new admission only after ranges leave, then waits for retained work.
Never release prepared protection or discard coordinator history to retire a
shard. Keep Raft replica membership separate from logical shard membership. Include
registry scenarios and negative proof controls in the engine-free upper gate;
real process/storage qualification remains a separate suite.

## Live replica membership

Manager registry intents serialize replica changes per logical shard. Keep the
permanent group and endpoint directory distinct from the current Raft voter set.
Add learners before promotion; require old-quorum commitment and current-term
catch-up. Never infer completion from admission or a timeout. Saved transaction
descriptors stay immutable; recovery may discover replacement replicas of the
same owner. Bootstrap membership belongs in atomic RocksDB log authority, and
checkpoints/offline conversion must retain the committed configuration.

Newer-configuration peer admission is an explicit Raft core interface. Keep the
original fixed-membership checked API and proof contracts. Do not claim that
fixed-membership refinement proves dynamic consensus. Qualify late joins after
all bootstrap voters leave, both through replay and through a snapshot.

## Manager administration CLI

`mako_admin` belongs to the node-runtime component. It contacts manager and shard
listeners over SRPC; it never opens their live database directories. Preserve
nonce/CAS identity on retries, distinguish uncertain results from rejection, and
keep migration inspection read-only. `--wait` must not report completion before
participant cleanup. Checkpoints are recovery compaction, not portable backups.
CLI unit tests use transport fakes; process tests use separate managers and
RocksDB-only shards. Run `cargo test --locked --manifest-path crates/Cargo.toml
-p mako-runtime --features logging,rocksdb-engine --lib admin::tests` and the
fresh-process runner with `--package mako-runtime --features logging,rocksdb-engine
--test admin`, inside the build container. The command reference is in the
[book](docs/mako-book.md#manager-and-cluster-administration-cli).

Keep the private-network release qualification separate from the engine-free
development gate. `scripts/qualify_manager.py` compiles and tests optimized
manager/CLI processes without Masstree or test hooks, preserves source/binary
hashes, and requires every named suite to run. Use `--bootstrap` only to compile
dependencies, then run qualification normally. The
[operations runbook](docs/operations/manager.md) states deployment, admission,
capacity and recovery limits. Never weaken receipt identity checks, file
protection, or durable intent retention to make an administrative operation pass.


## Protocol and Raft proof gates

The upper protocol gate is `python3 scripts/upper_check.py --cpus 32` inside the
build container, with its unchanged 300-second limit. It verifies the canonical
transaction/range/history/admission policies and composition under contracts
without compiling the native engines. Keep lower-component checks separate.

Dynamic Raft safety has its own `scripts/raft_membership_proof.py` gate. Run
`--bootstrap` once for the pinned verifier, then `--cpus 32 --timeout 600`.
It checks the licensed source baseline and five patches, verifies imports before
use, checks concrete effects and arbitrary histories, and requires semantic
negative-control failures. The original fixed-membership proof and the existing
`log.rs::blocks_for` trusted boundary remain. CI runs this gate on four CPUs for
Raft changes. Do not replace it with an unchecked imported verifier cache.

See the [contracts and production mapping](docs/developer/upper-layer-contracts.md#dynamic-raft-histories-and-production-correspondence)
and [qualification evidence](docs/testing/protocol-composition-2026-11-30/README.md).
Do not claim native persistence, codecs, host scheduling or dynamic read-index
linearizability are verified by the consensus-history theorem.
