# The Mako book

Mako's application runtime is Rust. The outer protocol combines distributed
transactions, sharding and range migration. The distributed transaction protocol
uses optimistic concurrency control. It acquires every participant's write
locks before final read validation. Transactions that write or promise a
recoverable result use two-phase commit to save and complete one decision.

C++ remains in Masstree, RocksDB and their storage ABI/runtime dependencies.
SRPC builds as Rust with its platform C and assembly bindings. Paxos and the C++
application backend are retired. Historical performance reports describe their
recorded revisions and do not measure this protocol.

The [OCC + 2PC plan](plans/occ-2pc.md) records implementation and qualification
status. The [upper-layer contracts](developer/upper-layer-contracts.md) distinguish
verified decisions from assumptions about storage, RPC and replication.

## Code map

The transaction manager uses the same OCC + 2PC driver for application
transactions with one participant and transactions with several participants.
Distributed STO owns OCC, clocks, verified decisions and the generic coordinator.
The node runtime supplies concrete effects and services.
The Masstree transaction adapter forms a separate component above
the index. The rows below locate implementation responsibilities; not every
crate is a separate logical component.

| Responsibility area | Code | Responsibility |
| --- | --- | --- |
| Distributed protocol decisions | `crates/sto-core/src/protocol/verified` | Verus-checked admission, write-lock barrier, prepare votes and immutable decisions |
| Protocol composition | `crates/sto-core/src/protocol` | Coordinator driver, journal transitions, identities, wire encoding and transport contracts |
| Rust RocksDB API | `crates/mako-rocksdb` | Compatible transaction API subset, column families, atomic batches, bounded iterators and saved-result resolution |
| Runtime | `crates/mako-runtime` | Native adapters, service-owned participant workers, client, gateway, process ownership and recovery |
| Sharding and migration | `src/cluster` | Immutable routing snapshots, admission, range transfer, receipts and publication |
| Storage-host decisions | `crates/shard-host-core` | Checked translation between migration effects and physical storage |
| Transaction manager: shared OCC machinery | `crates/sto-core` | Read/write sets, locking, validation and terminal cleanup shared by participant execution |
| Masstree transaction adapter | `crates/sto-masstree`, `crates/sto-masstree-api` | Masstree adapter, versioned rows, scans, retained affine workers and owned redo |
| Log persistence | `src/deptran/raft/store/src/journal.rs` | Shared RocksDB entries, commit prefix, identity and snapshot format for local and Raft ordering |
| Applied storage | `crates/mako-storage-rocksdb`, `crates/sto-rocksdb`, runtime `log/materialization.rs` | Common RocksDB rows and protocol state, direct or batched from the optional Masstree layer |
| Replication | `crates/raft-host`, `src/deptran/raft` | Raft authority, committed prefixes, read barriers, snapshots and recovery |
| RPC | `src/srpc`, runtime `rpc.rs` | Rust transport, reactor, bounded owned requests and pending-reply cancellation |
| Rust workloads | `crates/mako-workloads` | TPC-C, micro workload, benchmark CLI/configuration and executable; no incoming production dependency |

The outer protocol's development gate does not build Masstree, RocksDB, SRPC or
Raft. Their contracts have small test implementations. Component and native
integration tests run separately.

## Component size and interfaces

This census is the baseline for deciding where to split components and where to
reduce their dependencies. A Cargo package is an enforced Rust boundary. Native
storage, platform bindings, models and repository tooling have separate accounting
buckets. These are accounting units within the logical components. In
particular, distributed STO and node orchestration have distinct
build/test boundaries. Single- and multi-participant execution use the same
protocol. A
directory inside a crate is only a possible extraction boundary.

For the logical component list, independent development and testing are the
criterion: a component must compile and run its own tests through defined
interfaces to its dependencies. Record its owned code, provided and required
contracts, and local build/test entry points. Package counts and LOC groupings
alone do not establish this property. Integration tests check composition in
addition to component tests. The shared tests/models/tooling group is an
accounting category rather than an implementation component.

### Sharding and migration boundary

The sharding component owns `mako-sharding` and `shard-host-core`. Neither has a
Cargo dependency on the transaction manager or application runtime. The runtime consumes public
routing, admission and migration-control APIs. Storage and transport effects
cross explicit contracts:

| Contract | Required behavior |
|---|---|
| `storage::Source` and `storage::Store`, `transfer::RawStore` | Ordered range scans, exact EOF and scoped row effects under migration authorization |
| `durable_kv::DurableKv` | Atomic metadata batches, explicit uncertain outcomes and settlement before recovery admission |
| `host::HostAbi` | Thread lifetime, table access, row scans/mutations and peer calls |
| `range_lock::RangeLocks` and `RangeGuard` | Reserve a migration range, drain prior transactions, authorize bounded migration I/O and explicitly finish after terminal publication/cleanup |

`HostAbi` currently uses a C-compatible callback layout supplied by Rust runtime
adapters. This is a defined interface, though its unsafe lifetime requirements
and broad operation set remain candidates for improvement. The sharding library
does not import the implementations behind those callbacks.

Sharding still depends on transaction concurrency guarantees through this
interfaces. Publishing frozen admission and reserving the range prevent new
access to the migrating range. A range guard waits for earlier admitted work
before final transfer; prepared or unresolved work must retain protection until
safely resolved. Physical migration writes require a guard scope and use the
runtime's ordinary participant locking, validation and commit path. Isolated
sharding proofs assume these contracts. The shared range-lock tests check the
implementation without native engines; adapter/integration tests check wiring.

Compile and test its protocol profile independently inside the container:

```sh
cargo build --locked --manifest-path src/cluster/Cargo.toml --no-default-features --features protocol
cargo test --locked --manifest-path src/cluster/Cargo.toml --no-default-features --features protocol
cargo build --locked --manifest-path crates/Cargo.toml -p shard-host-core
```

This profile uses no RocksDB, Masstree, SRPC, Raft or transaction-manager/runtime
implementation. `ci/upper.sh` separately runs the same sharding scenarios and
production Verus proofs with dependency audits. `shard-host-core` uses Verus
proofs for correctness checks; plain Cargo test has no executable cases.
Testing the default
`mako-sharding` profile also exercises its host and RocksDB metadata code without
the transaction manager/runtime. An earlier 69-test qualification is recorded
in [the metadata log](testing/maintained-rocksdb/metadata.log); the suite has
62 tests since the crate's C export layer was removed.

Application integration remains in `mako-runtime/src/migration.rs`,
`migration_storage.rs` and `migration_metadata.rs`. Those modules bind the
contracts to transaction workers, durable decisions and SRPC. Their code stays
in the transaction manager/runtime count and needs integration coverage. The
16,897 Source LOC sharding subtotal includes the library's own host/metadata
code as well as the protocol and shared decision core.

### Measurement rules

The tables count tracked files in this checkout. **NLOC means nonblank physical
source lines, including comments.** Source includes inline tests and inline Verus
specifications and proofs. Tests counts separately identified test files; Proofs
counts separately identified proof and model files. Neither column is a measure
of coverage. Aux includes executable entry points, examples, benchmark harnesses, build
scripts and automation. The Rust workload library counts as Source in its own
component; moving it out of the runtime changes that classification. Gen counts files whose first line marks them as generated.
These categories partition the counted files, so their sum has no duplicates.

This conservative size measure includes the contracts and explanations a reader
must understand. It does not estimate compiled instructions or executable-only
LOC. In particular, moving an inline test into a test file changes the category
without reducing the total. Review both Source and the total before claiming a
size reduction. The classification rules are in
[`component_inventory.py`](../scripts/component_inventory.py); the
[JSON ledger](architecture/component-inventory.json) records every counted file,
its owner, category, physical lines and nonblank lines.

The census includes Rust, C/C++, headers, assembly, Python, JavaScript,
Java, shell, TLA and build source. It excludes build outputs, data, logs, lockfiles, configuration and prose.
Documentation source copies and `third-party` source are explicitly excluded in
the ledger. The vendored `scripts/pprof` utility is outside the owned-source
census. Submodule contents are not traversed. RocksDB, Lion, rusty-cpp storage
utilities, GoogleTest, Verus and registry dependencies have their own upstream
size budgets; their code is not counted as maintained in this checkout. Cargo manifests
supply dependency edges but are not included in source LOC.

Out / in counts distinct owned Cargo packages directly depended on / directly
depending on this package through normal dependencies. It takes the union of
optional features and target-specific dependencies, not one executable's link
closure. Development and build dependencies are separate entries in the ledger.
Native linkage, callbacks, wire messages and shared source imports need the
additional contract map below. A zero here does not mean an isolated component.

Pub hits is a source-level count of unrestricted Rust `pub` declaration lines in
Source files. It includes methods, types, constants, modules and reexports, and
excludes `pub(crate)`. It is a trend indicator, not an exact exported-symbol
count. Private enclosing modules, cfg gates, macros, trait methods, public fields
and proof code prevent that interpretation. Contract operation counts provide a
more useful measure for selected adapter interfaces.

### Component dependencies

`A --> B` means A uses B. Optional engines/logs are shown together. The
component ownership graph and the Cargo graph are acyclic. `sto-core` is the
distributed transaction engine. `mako-runtime` connects it to node services and
concrete effects. `sto_core::Runtime` is the OCC owner inside that engine.

![The node runtime uses Distributed STO, sharding, SRPC, Raft and the two storage transaction components](figures/mako-component-dependencies.svg)

The figure covers the eleven components in the node and workload graph.
The tree also shows the MongoDB server's direct dependencies on the
RocksDB transaction component and the Raft host. A dashed arrow in the figure
and an `[optional: ...]` tag in the tree both mark an edge that exists only when
the named Cargo feature of the consumer is enabled. `logging` brings in Raft
even for one unreplicated node, because the local log and the replicated log
both run on the Raft host.

```text
Rust workloads (TPC-C / micro / mako_bench) [leaf application]
 +--> Mako node runtime
 |     +--> Distributed STO [sto-core]
 |     +--> Sharding and migration
 |     |     `--> upstream rocksdb crate [metadata, engine-host profile]
 |     +--> SRPC
 |     +--> Raft and durable log [optional: logging]
 |     |     +--> SRPC
 |     |     `--> upstream rocksdb crate --> RocksDB
 |     +--> RocksDB transaction support [optional: rocksdb-engine or logging]
 |     |     +--> Distributed STO
 |     |     `--> RocksDB storage contracts
 |     |           +--> upstream rocksdb crate --> RocksDB
 |     |           `--> loopback cloud filesystem [optional s3-sim]
 |     `--> Masstree transaction adapter [optional: masstree-engine]
 |           +--> Distributed STO
 |           `--> Masstree engine [index + ABI/RCU/allocator]
 `--> SRPC [workload process helpers]

RocksDB-compatible Rust API --> Mako node runtime [optional: rocksdb-engine]
                           `--> Distributed STO [wire/journal contracts]

MongoDB compatibility --> RocksDB transaction support [sto-rocksdb]
                      `--> Raft and durable log [raft-host]
```

STO has no production dependency on the node runtime, sharding, Raft, SRPC,
Masstree or RocksDB. Its storage contracts and the protocol's `Effects`,
`Transport` and `Journal` interfaces let tests substitute small implementations.
The runtime implements these effects and supplies sharding range guards and
migration I/O. Raft owns checkpoint-based log retention and does not import STO.

The generic Masstree wrapper supplies owned handles, row operations and retained
participant phases. `mako-storage-masstree` binds that API to the node's storage
contracts. Its transaction protocol dependency is Distributed STO. The RocksDB wrapper follows the
same direction. Neither wrapper imports node services or workload code.

The RocksDB facade uses `mako-runtime`, `mako-storage-api` and STO's protocol
contracts. Routed reads/writes/scans use the transaction interface. Its migration
integration test alone imports sharding control request types. Tests, models and
tooling are outside this production graph.

### Distributed STO and node runtime

`sto-core` combines the former clock, verified decision and protocol packages
with the transaction engine. There are no compatibility crates under the old
names. The engine owns the reusable OCC+2PC driver, global lock barrier,
admission and completion decisions, range exclusion, clocks, journal state
transitions, transport records and object-level locking/validation/installation.
The same driver handles one participant and many participants.

`mako-runtime` owns workers and process lifetimes, RPC servers and clients,
gateway routing policy, migration integration, concrete storage adapters,
LocalLog/ReplicatedLog effects and checkpoint/recovery I/O. For example, STO
asks `Effects::prepare` for a vote; the runtime sends the RPC, invokes a storage
participant and persists its prepare record. The runtime does not define a
second generic transaction coordinator.

The `distributed` feature provides retained participant and timestamp support.
The `protocol` feature adds coordinator, journal and wire modules and enables
`distributed`. Storage component builds use the former without pulling in
serialization or node services. `clock-test-hooks` and `test-install-observer`
are test-only features. `scripts/check_sto_boundary.py` rejects forbidden
production dependencies and is part of the upper gate.

Verus checks canonical production files under
`sto-core/src/protocol/verified`; Cargo compiles those same files. This verifies
specified decision functions, not the entire Rust engine or runtime. The
obsolete scalar coordinator is retained under `sto-core/verification` as a
historical test/proof target, with its four semantic controls. It is absent from
production module exports. Raft's canonical retention rule has its own proof
target and publication-order mutation control. The gateway's engine-free test
harness includes the canonical runtime source and shares the runtime's test
cases, so moving ownership does not replace it with a model.

The [protocol composition proof plan](plans/protocol-composition-proofs.md)
extends that coverage. The production journal calls the verified transition
policy in `verified/journal.rs`. Its history proof prevents terminal decisions
from changing and prevents a repeated completion from emitting effects again.
`verified/commit_history.rs` composes named participants under the journal and
coordinator-effect contracts. It proves terminal agreement, exact-intent effects,
acknowledgement only after completion, and restoration from a complete checkpoint
plus the contiguous committed suffix. Crashes and lost replies preserve the
durable projection; they do not certify restored physical locks or serving
authority. Payload decoding, atomic persistence and the ordinary Rust effect
adapters remain explicit obligations. The complete coordinator loop now executes
from `verified/driver.rs`; it verifies the lock barrier, votes, decision handling
and completion delivery. `verified/occ.rs` constructs a serial ordering of all
committed transactions under the storage contract, including absent-key/range
predicates and partial physical installation. `transaction_range_bridge.rs`
connects transaction pins and range guards to sharding's selected-range drain
predicate and proves that certified migration preserves logical values and
writer identity. These are component composition results under documented
contracts; they do not verify RocksDB, Masstree or RPC implementations.
The RocksDB wrapper's separate history-policy proof covers the newest available
committed version at/below an HLC, including tombstones and late completion.
It proves monotone cutoff selection, protection for open reads and saved
votes, and preservation of each permitted lookup across compaction.
Conditional progress connects fair completion and old-pin release to manager
reconciliation. `verified/replica.rs` supplies the linked application's actual
recovery sequence and readiness gate. The RocksDB facade checks that gate using
the immutable log authority captured by each transaction, including historical
reads. A previous readiness observation cannot authorize an attempt in a new
term.

Dynamic Raft membership now has an arbitrary-history safety theorem connected to
physical core effects and message production. It proves at most one leader per
term and agreement on interpreted committed entries across serialized one-voter
changes, learner promotion, delayed/repeated messages, snapshots and restart.
The bridges use permanent server identities, preserve configuration payloads and
bind acknowledgements to earlier sends. Learner/outgoing-peer batches are captured
by executable verified code. A voter batch holds consecutive log entries after a
matching previous entry. An accepted one is covered by the record the follower
saves before it answers, and the answer earns credit only up to the batch's end.
Term-only replies confer no log-prefix credit. A learner that still needs a
snapshot is never ready, whatever its gap.
Promotion carries over the prefix the learner actually acknowledged. The
safety argument permits a shorter prefix and counts only confirmed voter
matches toward later commits. Separate admission checks bound the remaining
work and the age of the last acknowledgement.
Membership-history recovery preserves a durable vote after the candidate leaves
the voter set. The original fixed-membership theorem remains verified.

These guarantees depend on explicit serialized-host, atomic-persistence,
identity-preserving-transport and command/codec/snapshot contracts. They do not
prove the ordinary Rust host queue, RocksDB, SRPC, physical row application,
dynamic read-index linearizability or unconditional progress. The detailed
[production-to-proof mapping and assumptions](developer/upper-layer-contracts.md#dynamic-raft-histories-and-production-correspondence)
separate checked physical effects from the remaining adapter obligations.

The isolated gate is `python3 scripts/raft_membership_proof.py --cpus 32` after
`--bootstrap`, inside the container. It reconstructs a checksummed MIT-licensed
source baseline plus reviewed patches and verifies the pure specification before
importing it. No unverified export cache or access to a private repository is
required. CI selects this gate on Raft changes, independently of the five-minute
upper check. The original four-CPU qualification took 157.134 seconds with 617 specification,
543 concrete-core and 18 host obligations, plus 33 semantic negative controls.
The current gate requires at least 44 host obligations and checks 107 semantic
negative controls. These include fabricated delivery, wrong routing, false
no-op histories, incorrect learner copies and a reject-all capture. Promotion
controls reject stale terms, absent or expired replies, incomplete snapshots,
ignored gaps and off-by-one limits. The exact mode controls also check that
either zero limit requires the full prefix and a current-term reply.
Snapshot controls ignore a transfer in
progress, a rejected probe or a compacted prefix, and let a learner confirm
entries while it installs a snapshot. Voter batch controls reject a skipped
entry, a wrong end or previous term, ignored batch limits, an entry the follower
did not mark for saving, and credit that is early, partial or past the batch.
The sole-voter checks cover a move with an uncommitted tail and the first
learner after a move. They reject losing tail entries, ignoring a pending
membership change, accepting a stale membership index or rebinding an address
already saved by the founder.
No new trusted body was added.
The
[qualification record](testing/protocol-composition-2026-11-30/README.md) identifies
the source snapshot and checks for each completed proof batch.

Final upper qualification passed in 197.118 seconds on 32 CPUs and 291.855
seconds on four CPUs, under the unchanged 300-second limit. Both runs passed all
87 upper semantic controls and 231 isolated scenarios. The four-CPU run has about
eight seconds of margin on this machine. The separate final Raft run passed in
132.379 seconds on 32 CPUs. Full timings and source fingerprints are retained in
the qualification record.

Run the fast protocol checks in the container with
`python3 scripts/upper_check.py --cpus 32`. Run full STO component tests with
`cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --all-features`.
Backend tests remain separate. The clock mutation runner is now
`crates/sto-core/clock-mutations/run.py`; it records three retired cache-sequence
controls separately from active HLC controls.

<!-- component-inventory:start -->

Counted 43 accounting units across 4,850 owned source files:
**898,368 nonblank lines**
and 970,070 physical lines including blanks. Excluded
627 tracked source files under documentation or third-party paths.

| Component | Total | Source | Tests | Proofs | Aux | Gen | Out / in | Pub hits |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `historical-models` | 12,119 | 0 | 0 | 10,787 | 1,332 | 0 | 0 / 0 | 0 |
| `mako-history` | 4,856 | 3,549 | 1,307 | 0 | 0 | 0 | 0 / 0 | 80 |
| `mako-mongodb` | 199,304 | 180,098 | 18,966 | 0 | 240 | 0 | 6 / 0 | 1,131 |
| `mako-mongodb-calendar` | 1,417 | 1,369 | 0 | 0 | 48 | 0 | 0 / 1 | 29 |
| `mako-mongodb-collation` | 326 | 311 | 0 | 0 | 15 | 0 | 0 / 1 | 12 |
| `mako-mongodb-compression` | 321 | 309 | 0 | 0 | 12 | 0 | 0 / 1 | 8 |
| `mako-mongodb-decimal` | 262 | 206 | 0 | 0 | 56 | 0 | 0 / 1 | 9 |
| `mako-rocksdb` | 20,182 | 3,748 | 16,405 | 0 | 29 | 0 | 3 / 0 | 198 |
| `mako-rocksdb-cloud` | 1,944 | 988 | 649 | 0 | 307 | 0 | 0 / 2 | 14 |
| `mako-rocksdb-store` | 3,931 | 2,698 | 1,233 | 0 | 0 | 0 | 1 / 1 | 82 |
| `mako-runtime` | 52,204 | 28,650 | 22,962 | 0 | 592 | 0 | 9 / 2 | 414 |
| `mako-sharding` | 31,862 | 16,122 | 2,587 | 13,047 | 106 | 0 | 0 / 1 | 1,025 |
| `mako-spec-observer` | 253 | 0 | 253 | 0 | 0 | 0 | 0 / 0 | 0 |
| `mako-storage-api` | 1,667 | 583 | 1,084 | 0 | 0 | 0 | 1 / 5 | 62 |
| `mako-storage-masstree` | 376 | 376 | 0 | 0 | 0 | 0 | 3 / 1 | 2 |
| `mako-storage-rocksdb` | 1,450 | 1,450 | 0 | 0 | 0 | 0 | 3 / 1 | 9 |
| `mako-test-ports` | 361 | 186 | 112 | 0 | 63 | 0 | 0 / 0 | 4 |
| `mako-workloads` | 4,299 | 2,955 | 1,271 | 0 | 73 | 0 | 3 / 0 | 106 |
| `masstree` | 4,128 | 3,047 | 620 | 0 | 461 | 0 | 1 / 2 | 114 |
| `mongodb-spec` | 92,552 | 0 | 0 | 0 | 92,552 | 0 | 0 / 0 | 0 |
| `mongodb-tests` | 215,726 | 0 | 215,726 | 0 | 0 | 0 | 0 / 0 | 0 |
| `mtree-sys` | 495 | 495 | 0 | 0 | 0 | 0 | 0 / 1 | 133 |
| `native-masstree` | 33,968 | 24,931 | 8,014 | 0 | 1,023 | 0 | 0 / 0 | 0 |
| `native-masstree-rows` | 807 | 807 | 0 | 0 | 0 | 0 | 0 / 0 | 0 |
| `native-storage-support` | 9,429 | 9,417 | 0 | 0 | 12 | 0 | 0 / 0 | 0 |
| `protocol-models` | 18,926 | 0 | 0 | 18,245 | 681 | 0 | 0 / 0 | 0 |
| `raft-core` | 17,745 | 10,579 | 1,170 | 5,996 | 0 | 0 | 0 / 2 | 533 |
| `raft-host` | 20,691 | 14,245 | 5,482 | 964 | 0 | 0 | 3 / 2 | 300 |
| `raft-replay` | 1,307 | 1,167 | 140 | 0 | 0 | 0 | 1 / 0 | 17 |
| `raft-store` | 6,845 | 5,103 | 1,742 | 0 | 0 | 0 | 1 / 1 | 235 |
| `repository-tooling` | 25,532 | 0 | 2,676 | 0 | 22,856 | 0 | 0 / 0 | 0 |
| `shard-host-core` | 894 | 894 | 0 | 0 | 0 | 0 | 0 / 1 | 66 |
| `srpc` | 37,742 | 20,040 | 16,358 | 0 | 1,228 | 116 | 0 / 4 | 1,209 |
| `srpc-bench` | 304 | 0 | 0 | 0 | 304 | 0 | 1 / 0 | 0 |
| `srpc-native` | 954 | 954 | 0 | 0 | 0 | 0 | 0 / 0 | 0 |
| `srpc-rust-source-audit` | 279 | 0 | 0 | 0 | 279 | 0 | 0 / 0 | 0 |
| `srpc-verify` | 502 | 0 | 0 | 502 | 0 | 0 | 0 / 0 | 0 |
| `sto-core` | 40,791 | 25,669 | 12,834 | 1,383 | 905 | 0 | 0 / 9 | 933 |
| `sto-masstree` | 5,970 | 2,572 | 3,081 | 0 | 317 | 0 | 2 / 1 | 115 |
| `sto-masstree-api` | 2,054 | 1,130 | 913 | 0 | 11 | 0 | 3 / 1 | 57 |
| `sto-rocksdb` | 12,663 | 8,138 | 3,804 | 721 | 0 | 0 | 2 / 3 | 310 |
| `sto-test-datatypes` | 2,882 | 1,286 | 1,596 | 0 | 0 | 0 | 1 / 0 | 45 |
| `system-tests` | 8,048 | 0 | 8,048 | 0 | 0 | 0 | 0 / 0 | 0 |
| **Total** | **898,368** | **374,072** | **349,033** | **51,645** | **123,502** | **116** | | |

#### Declared local production dependencies

These are direct normal Cargo dependencies across all declared features and targets.
The JSON also lists external, build and development dependencies, with optional flags.

| Consumer | Owned dependencies |
| --- | --- |
| `mako-history` | None |
| `mako-mongodb` | `mako-mongodb-calendar`, `mako-mongodb-collation`, `mako-mongodb-compression`, `mako-mongodb-decimal`, `raft-host`, `sto-rocksdb` |
| `mako-mongodb-calendar` | None |
| `mako-mongodb-collation` | None |
| `mako-mongodb-compression` | None |
| `mako-mongodb-decimal` | None |
| `mako-rocksdb` | `mako-runtime`, `mako-storage-api`, `sto-core` |
| `mako-rocksdb-cloud` | None |
| `mako-rocksdb-store` | `mako-rocksdb-cloud` |
| `mako-runtime` | `mako-sharding`, `mako-storage-api`, `mako-storage-masstree`, `mako-storage-rocksdb`, `raft-host`, `shard-host-core`, `srpc`, `sto-core`, `sto-rocksdb` |
| `mako-sharding` | None |
| `mako-spec-observer` | None |
| `mako-storage-api` | `sto-core` |
| `mako-storage-masstree` | `mako-storage-api`, `sto-core`, `sto-masstree-api` |
| `mako-storage-rocksdb` | `mako-storage-api`, `sto-core`, `sto-rocksdb` |
| `mako-test-ports` | None |
| `mako-workloads` | `mako-runtime`, `mako-storage-api`, `srpc` |
| `masstree` | `mtree-sys` |
| `mtree-sys` | None |
| `raft-core` | None |
| `raft-host` | `raft-core`, `raft-store`, `srpc` |
| `raft-replay` | `raft-core` |
| `raft-store` | `mako-rocksdb-cloud` |
| `shard-host-core` | None |
| `srpc` | None |
| `srpc-bench` | `srpc` |
| `srpc-rust-source-audit` | None |
| `srpc-verify` | None |
| `sto-core` | None |
| `sto-masstree` | `masstree`, `sto-core` |
| `sto-masstree-api` | `masstree`, `sto-core`, `sto-masstree` |
| `sto-rocksdb` | `mako-rocksdb-store`, `sto-core` |
| `sto-test-datatypes` | `sto-core` |

#### Contract operation counts

Counts include provided executable methods and exclude inherited and erased spec/proof methods. Names are recorded
in the JSON. These are selected cross-component traits, not every public trait.

| Contract source | Trait | Methods |
| --- | --- | ---: |
| [`src/cluster/manager.rs`](../src/cluster/manager.rs) | `Host` | 6 |
| [`src/cluster/host.rs`](../src/cluster/host.rs) | `ManagerClient` | 2 |
| [`src/cluster/range_lock.rs`](../src/cluster/range_lock.rs) | `RangeLocks` | 2 |
| [`src/cluster/range_lock.rs`](../src/cluster/range_lock.rs) | `RangeGuard` | 3 |
| [`crates/mako-rocksdb/src/backend.rs`](../crates/mako-rocksdb/src/backend.rs) | `Backend` | 19 |
| [`crates/mako-rocksdb/src/backend.rs`](../crates/mako-rocksdb/src/backend.rs) | `Session` | 12 |
| [`crates/sto-core/src/protocol/commit.rs`](../crates/sto-core/src/protocol/commit.rs) | `Effects` | 7 |
| [`crates/sto-core/src/protocol/verified/driver.rs`](../crates/sto-core/src/protocol/verified/driver.rs) | `Effects` | 7 |
| [`crates/sto-core/src/protocol/contracts.rs`](../crates/sto-core/src/protocol/contracts.rs) | `Transport` | 2 |
| [`crates/sto-core/src/protocol/contracts.rs`](../crates/sto-core/src/protocol/contracts.rs) | `ParticipantEngine` | 5 |
| [`crates/sto-core/src/protocol/contracts.rs`](../crates/sto-core/src/protocol/contracts.rs) | `CommitLog` | 22 |
| [`crates/sto-core/src/protocol/contracts.rs`](../crates/sto-core/src/protocol/contracts.rs) | `CommitPermit` | 7 |
| [`crates/sto-core/src/protocol/journal.rs`](../crates/sto-core/src/protocol/journal.rs) | `Journal` | 4 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `Backend` | 6 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `PersistentApplication` | 39 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `TableBackend` | 4 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `WorkerBackend` | 7 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `LocalTransaction` | 7 |
| [`crates/mako-storage-api/src/lib.rs`](../crates/mako-storage-api/src/lib.rs) | `ParticipantBackend` | 11 |
| [`crates/sto-core/src/object.rs`](../crates/sto-core/src/object.rs) | `TObject` | 12 |
| [`crates/mako-rocksdb-store/src/bytes.rs`](../crates/mako-rocksdb-store/src/bytes.rs) | `Blobs` | 6 |
| [`src/srpc/rpc/server.rs`](../src/srpc/rpc/server.rs) | `Service` | 2 |
| [`src/srpc/rpc/channel.rs`](../src/srpc/rpc/channel.rs) | `ChannelConnectionBase` | 9 |
| [`src/srpc/rpc/channel.rs`](../src/srpc/rpc/channel.rs) | `ChannelListenerBase` | 6 |
| [`src/srpc/rpc/channel.rs`](../src/srpc/rpc/channel.rs) | `ChannelFactoryBase` | 3 |
| [`crates/raft-host/src/lib.rs`](../crates/raft-host/src/lib.rs) | `StateMachine` | 21 |
| [`src/cluster/storage.rs`](../src/cluster/storage.rs) | `Source` | 1 |
| [`src/cluster/storage.rs`](../src/cluster/storage.rs) | `Store` | 4 |
| [`src/cluster/transfer.rs`](../src/cluster/transfer.rs) | `RawStore` | 3 |
| [`src/cluster/durable_kv.rs`](../src/cluster/durable_kv.rs) | `DurableKv` | 3 |

#### Largest source files

This table uses the Source category, so inline tests and proofs remain included.

| File | Nonblank lines |
| --- | ---: |
| [`crates/mako-mongodb/src/storage.rs`](../crates/mako-mongodb/src/storage.rs) | 5,718 |
| [`src/srpc/reactor/reactor.rs`](../src/srpc/reactor/reactor.rs) | 5,247 |
| [`crates/mako-mongodb/src/document.rs`](../crates/mako-mongodb/src/document.rs) | 4,891 |
| [`crates/sto-core/src/transaction.rs`](../crates/sto-core/src/transaction.rs) | 4,358 |
| [`crates/raft-host/src/runtime.rs`](../crates/raft-host/src/runtime.rs) | 3,594 |
| [`src/srpc/rpc/client.rs`](../src/srpc/rpc/client.rs) | 3,273 |
| [`src/deptran/raft/core/src/node.rs`](../src/deptran/raft/core/src/node.rs) | 3,006 |
| [`src/masstree/json.hh`](../src/masstree/json.hh) | 2,900 |
| [`crates/mako-runtime/src/log.rs`](../crates/mako-runtime/src/log.rs) | 2,771 |
| [`src/mako/storage/mtree_abi.cc`](../src/mako/storage/mtree_abi.cc) | 2,566 |
| [`crates/sto-core/src/lock.rs`](../crates/sto-core/src/lock.rs) | 2,496 |
| [`crates/mako-mongodb/src/aggregate.rs`](../crates/mako-mongodb/src/aggregate.rs) | 2,431 |
| [`crates/sto-core/src/direct_commit.rs`](../crates/sto-core/src/direct_commit.rs) | 2,357 |
| [`crates/sto-core/src/trans_item.rs`](../crates/sto-core/src/trans_item.rs) | 2,257 |
| [`src/masstree/clp.c`](../src/masstree/clp.c) | 2,245 |
| [`src/srpc/rpc/tcp_channel.rs`](../src/srpc/rpc/tcp_channel.rs) | 2,148 |
| [`src/deptran/raft/core/src/heartbeat.rs`](../src/deptran/raft/core/src/heartbeat.rs) | 1,979 |
| [`crates/mako-history/src/application.rs`](../crates/mako-history/src/application.rs) | 1,915 |
| [`crates/mako-mongodb/src/storage/index_build.rs`](../crates/mako-mongodb/src/storage/index_build.rs) | 1,851 |
| [`crates/mako-rocksdb/src/runtime.rs`](../crates/mako-rocksdb/src/runtime.rs) | 1,607 |

<!-- component-inventory:end -->

### Why the transaction group is large

The logical table separates reusable cores, node orchestration, storage-specific
transaction support and application workloads. These have independent compile/test
entry points; they are not separate local and distributed transaction engines.
The same protocol handles one participant and many participants.

| Component | What it contains | Source LOC | Total LOC |
|---|---|---:|---:|
| Distributed STO | OCC, object contracts, clocks, generic OCC+2PC, range guards and verified decisions | 22,812 | 37,075 |
| Mako node runtime | Node and manager services, administration CLI, RPC/storage/log effects, migration integration and recovery I/O | 18,827 | 31,612 |
| RocksDB transaction support | Transactional rows, conflict handling, prepare/install and recovery in sto-rocksdb | 4,783 | 6,965 |
| Masstree transaction adapter | Native C++ rows/buffers, thin STO callbacks and safe Rust participant API | 4,440 | 8,661 |
| RocksDB-compatible Rust API | Database, transactions, batches, column families, HLC snapshots and embedded replica controls | 2,582 | 5,506 |
| MongoDB compatibility | Wire protocol, document operations, sessions, transactions and native helpers | 180,234 | 197,159 |
| Sharding and migration | Routing, ownership and range transfer through storage and range-guard contracts | 16,897 | 32,631 |
| Raft and durable log | Consensus, replication host and shared local/replicated journal storage | 19,190 | 29,600 |
| SRPC | RPC transport, serialization, reactor/fibers and platform bindings | 20,994 | 38,696 |
| Masstree engine | Ordered index, Rust bindings, native ABI, allocator, RCU and thread registration | 37,890 | 47,995 |
| RocksDB storage contracts | Atomic byte-store contracts, native checkpoints and optional loopback S3 adapter | 1,947 | 3,878 |
| Rust workloads | TPC-C, micro workload, benchmark configuration/CLI and mako_bench | 2,924 | 4,247 |
| Tests, models and tooling | Cross-component tests, models, benchmarks, automation and historical material | 6,002 | 379,817 |
| **Total** | | 339,522 | 823,842 |

Distributed STO owns the generic coordinator and transaction rules as well as
frames, object contracts, terminal cleanup and clocks. The node runtime owns
concrete storage/RPC/log effects, services and recovery I/O. `sto-rocksdb` owns
the separate RocksDB transaction component. Both integration adapters,
`mako-storage-rocksdb` and `mako-storage-masstree`, remain with the runtime.
The separation follows backend-independent engine behavior versus node wiring.

The inventory excludes the imported Raft specification archive, as it excludes
external RocksDB. Its baseline, license and file checksums are recorded separately
in `src/deptran/raft/verus/spec`. Separate proof files count as Proofs; executable
Verus files containing inline proofs remain Source.

The inventory counts inline tests as Source. Distributed STO still contains
large inline test modules. Moving tests would change classification without
reducing Total LOC. The Masstree reduction removes the Rust committed-row
registry, alternate layouts and redundant C-style facade. Its native row code
and safe FFI handles count with the transaction component, so moving work into
C++ does not hide those lines. See the [native row plan](plans/native-masstree-rows.md)
and [test-port record](testing/native-masstree-rows/README.md).

### MongoDB compatibility component

The [MongoDB server](../crates/mako-mongodb/README.md) accepts BSON wire
messages and implements document operations, sessions and transactions.
It uses `sto-rocksdb` for transactional rows and snapshots. Its replicated
deployment implements the `raft-host` state machine interface. The four
native helper packages handle calendar operations, Unicode collation,
wire compression and decimal arithmetic.

The [executable specification](../spec/mongodb/8.0/README.md) counts as
`mongodb-spec` under Aux. The `mongodb-tests` and `mako-spec-observer`
units count as shared tests. JSON inputs and validation reports are data.
The embedded JavaScript runtime counts as component source.

Build the server and run the reviewed component tests from the repository root.

```sh
bash scripts/mongodb_container.sh bash scripts/test_mongodb.sh native
bash scripts/mongodb_container.sh bash scripts/test_mongodb.sh units
bash scripts/mongodb_container.sh bash scripts/test_mongodb.sh regressions
```

The [distributed integration gate](../tests/mongodb/distributed/README.md)
runs upstream driver and server tests on private three-voter groups.

#### Deliberate differences from MongoDB 8.0.38

The [MongoDB interface guide](../crates/mako-mongodb/README.md#deliberate-differences-from-mongodb-8038)
gives examples of six differences you may see when moving a workload to Mako.

- With `bounds: "full"`, MongoDB's `$densify` can duplicate a partition's
  first value when it is one step above the global minimum. Mako fills the
  missing minimum and keeps the existing row once, because only gaps need filling.
- MongoDB's `explain` can count that duplicate. Mako reports the rows each
  stage actually returns. In one example `nReturned` is 52 on MongoDB
  and 51 on Mako.
- MongoDB can turn a fractional `$sample` size such as `1.9` into one draw.
  Mako requires a whole document count. It rejects fractions, NaN, infinities
  and sizes outside the signed 64-bit range with code 28746.
- When converting an ObjectId to a date, MongoDB can read the top bit of the
  timestamp as a sign and return 1969 for a date in 2105. Mako follows BSON's
  unsigned seconds, which cover dates through February 2106.
- For a nonpositive window maximum, MongoDB's `$percentile` can return a tiny
  positive number at `p: [1]`. Mako returns the largest observation because
  the 100th percentile is the upper endpoint.
- A standalone MongoDB server rejects `validate` with `background: true` (115).
  Mako can scan a consistent snapshot of the collection and its indexes.
  It runs the scan or returns `NamespaceNotFound` (26) for a missing collection.

As in MongoDB 8.0, `$rankFusion` is off by default. To enable it, start
`mako-mongodb` with both `--setParameter featureFlagRankFusionBasic=true`
and `--setParameter featureFlagRankFusionFull=true`.

### Masstree transaction component

The Masstree leaf holds the address of a native C++ row. The row owns committed
binary buffers, version history and lock state. A native ownership list supports
reclamation; reads never traverse that list. There is no Rust committed-row
registry, user-value mirror or ID-to-value index.

```text
Rust application API
        |
Distributed STO: one live read/write set, OCC and participant phases
        |
Rust TObject adapter and safe native handles
        |
C++ row operations: lookup, locks, snapshots, history, install, reclamation
        |  C++ calls C++ directly (no callback into Rust)
Masstree engine: ordered index, native ABI, allocator, RCU and threads
```

| Owned unit | Responsibility | Source LOC | Total LOC |
|---|---|---:|---:|
| `sto-masstree` | STO callbacks, safe native row bindings and row contract tests | 2,529 | 5,854 |
| `sto-masstree-api` | Safe database/table/worker API and retained participant ownership | 1,128 | 2,024 |
| `native-masstree-rows` | C++ row storage, buffers, locks and history | 783 | 783 |

`native-masstree-rows` is an accounting unit in this same logical component.
Its files are `src/mako/storage/mtree_rows.{cc,h}`. The safe row bindings and
native contract tests compile in `sto-masstree`, at `src/rows.rs` and
`tests/native_rows.rs`. `mako-storage-masstree` remains a runtime adapter.

The **Masstree engine** includes the ordered index and its Rust bindings, generic
ABI, allocator, RCU and thread registration. These support functions are one
component with the index. `MASSTREE_ENGINE` builds without transactional rows or
STO; its source, symbol and Cargo audits enforce that separation. Run
`./docker_build.sh ci masstreeEngine 32` for engine tests and
`./docker_build.sh ci masstreeTx 32` for transaction adapter tests.

There is one Rust-to-C++ boundary on a row operation. `masstree::ffi` supplies
checked native handles to the Rust adapter, which retains their owners.
`mtree_rows.cc` calls the C++ index directly through `mtree_index.h`. The engine
has no dependency on the transaction adapter and makes no callback into Rust.
The earlier three-row accounting did not represent nested language crossings.

Point reads now fuse lookup and value access in one native call. Copied reads
use caller-owned capacity; a buffer-growth retry still makes another call.
Native row-read errors are deferred until STO checks for a transaction-local
write. Missing-key predicates, history visibility and current OCC versions keep
their existing contracts. This reduces boundary calls, but no throughput gain
has been measured. See the [plan](plans/masstree-two-components.md) and
[qualification](testing/masstree-two-components/README.md).

| Boundary | Contract |
|---|---|
| STO ↔ transaction adapter | `TObject` registers observations and deferred intents, acquires write locks, validates reads, installs and releases. STO is the only transaction manager. |
| Adapter → native rows | Safe handles retain C++ allocations. Native snapshots pin immutable buffers, validation covers the current OCC generation, and native guards retain locks across 2PC waits. No short RCU guard crosses a wait. |
| Native rows → index | `mtree_index.h` defines a private append-only directory stores native row addresses. Native thread checks and operation-scoped RCU protect index calls. Missing keys and scans record native leaf versions; unrelated leaves do not invalidate them. Own insertions update exactly matching observations and register split leaves. |
| Runtime → wrapper | `sto_masstree_api::native::{Database, Worker, Table, Transaction, Participant}` provides thread-affine execution, frozen prepare rows, replay and checkpoints. |
| Runtime → durability | The LocalLog or ReplicatedLog records the distributed decision. RocksDB persists rows/checkpoints. Masstree recovery replays the committed gap, as before. |

Missing reads do not allocate rows. The native row embeds up to 16 bytes beside
its 48-bit version and 16-bit lock owner. An unshared embedded value can change
in place. Owned snapshots pin immutable bytes; an outstanding pin forces a
replacement buffer. Larger values and retained histories use packed native
allocations. An embedded snapshot can retain its row allocation after table
destruction. Copied reads use atomic bytes and a post-copy version check; heap
copies, snapshot pins and history changes use a short native latch.

Small staged-value and publication-node allocations use bounded native scratch
pools of 64 blocks per kind per thread. Pools contain only unreferenced raw
allocations and drain at thread exit. Row lookup prefetches the native row,
adapting original STO's value-prefetch pattern. Ordinary small-value updates
modify one row cache line; history links, HLC metadata and allocation ownership
occupy the cold portion. The native row header is 136 bytes after widening
commit metadata and the history floor, formerly 96 bytes. The safe Rust handle supplies the checked table owner through the
private ABI, so each row needs no table backpointer. Generic integer
index values keep their separate no-prefetch contract.

C++ allocates replacement publication state before final certification. Install
transfers preallocated state and performs no allocation. Dropping a native lock with
an unresolved outcome fences its table; failures after STO installation retain
an indeterminate frame. Abandoned installed participants fence their worker.

Visibility selection runs in C++. Historical values and tombstones retain their
own distributed metadata, while OCC validation checks the current row generation.
STO retains the registered table and checks its incarnation before borrowing a
row token. Its existing direct local plan retains that table through explicit
lock-ticket release or quarantine. Retained participants use owning guards,
which share a weak lifetime lease. Neither path introduces a second write set.
Every writing observation is checked after all write locks are acquired. The
authoritative history floor permits pruning; owned buffer snapshots remain
valid after pruning or table destruction. Native budgets bound accounted row
headers and keys across tables. Payload/history allocations and allocator
metadata are separate, so the budget is not an RSS limit.

Frozen redo is collected from STO's authoritative items at validation. It retains
native buffers until serialization. The runtime consumes logical rows directly,
without a second mutable write ledger or a legacy encode/decode round trip.
Ordinary reads copy bytes once into the application's requested `Vec`; borrowing
a native value neither allocates nor copies its payload.

The November 27 performance qualification reached the revised 80% target.
Single-thread qualification passed first. The final five-pair matrix at 1, 2,
4, 8, 16 and 32 threads reached 91.5% to 95.8% of original C++ STO throughput
for reads and 84.7% to 89.9% for mixed updates. It measures local eight-byte
point workloads with synchronous access-scoped RCU and optimized release builds.
The [performance record](testing/sto-80/README.md) contains exact build settings,
raw trials, the earlier failing 32-thread checkpoint, and final correctness
results. These include 70 native cases under each of ASan, TSan and UBSan,
135 runtime cases and the upper gate in 164.893 seconds. Larger-value, scan and
distributed performance remain separate measurements.

The old Rust C storage ABI, registry arenas, alternative Rust value layouts,
fixed-u64 store and resolved caches are retired. Native embedded bytes are part
of the one generic byte-row implementation. The safe Rust API provides
`Transaction::get_into` for reusable output buffers and `with_access` for several
synchronous operations in one native RCU region:

```rust,ignore
let mut tx = worker.begin()?;
tx.with_access(|tx| {
    tx.get_into(&table, b"key", &mut buffer)?;
    tx.put(&table, b"other", &buffer)
})?;
tx.commit()?;
```

The region closes on success, error or unwind, before commit or any 2PC wait.
The callback must not perform I/O, block or await. Per-operation regions remain
available. A stale absence/range leaf observation stays stale through later
staging; only an exactly matching own-insertion observation advances. Final
certification rejects a foreign phantom, including after later own insertions.

The [80% performance record](testing/sto-80/README.md) compares the local wrapper
with the pinned original C++ string STO implementation. It records compiler
settings, synchronous access scope, commands, executable hashes and paired
trials. This local point-workload result does not establish distributed or
large-value throughput. `mako_bench` remains the node workload entry point.
Performance suites run manually or weekly, independently of compilation.

`MAKO_BUILD_PROFILE=MASSTREE_TX` independently compiles the component and its
core/index dependencies. RocksDB, Raft, SRPC and the application runtime stay
outside this build. Run `./docker_build.sh ci masstreeTx 32` for local tests,
doctests, strict wrapper Clippy and the compiled-dependency audit. Native cases
run in fresh processes. Compilation alone runs no tests or benchmarks.

Upper-layer Verus proofs still assume the storage contract. They do not prove
the C++ implementation. Native contract tests, the concurrent serializability
oracle, storage conformance and sanitizer checks exercise that implementation.
The [test-port record](testing/native-masstree-rows/README.md) records which
old optimizations were retired and where their supported behavior is tested.

#### Possible future Masstree optimizations

The November 27 comparison with original C++ MassTrans at `0d26e2e0b`
identified the candidates below. Their gains have not been measured. The completed
[80% qualification](testing/sto-80/README.md) covers the November 27 implementation
and its eight-byte point workloads. Subsequent boundary changes have correctness
qualification only.

| Candidate | Original behavior and current difference | Possible change | Workloads to measure |
|---|---|---|---|
| Transaction scratch allocation | Original STO packs staged objects into a reusable transaction arena. The current wrapper uses separate pooled, reference-counted value and publication objects. | Evaluate native transaction arenas or combined preparation objects to reduce bookkeeping and improve locality. Preserve ownership when prepared state or snapshots outlive execution. | Mixed writes, including the current point benchmark |
| First write without a preceding read | Original MassTrans can observe the version of an existing row without retaining its value. The first current `set` still pins and drops an old-value snapshot to establish its observation. | Add a metadata-only observation for this path, retaining any earlier read observation and the same conflict rules. | Blind puts; little expected benefit for read-modify-write transactions |
| In-place updates beyond 16 bytes | Original `stuffed_str` retains capacity and overwrites values that fit. Current in-place updates cover at most 16 bytes; larger values use replacement buffers. | Evaluate capacity reuse for larger unshared values, with copy-on-write for pinned snapshots and safe concurrent copied reads. | Larger values and repeated updates within retained capacity |
| Instruction-cache placement | Original `MassTrans::install` explicitly aligns its entry to keep the generated byte-copy loop within an instruction-cache line. Current native installation has no equivalent explicit layout treatment. | Inspect generated code and measure function or loop placement. The useful alignment depends on the current compiler and instruction layout. | The current small-value benchmark, with repeated paired trials |

For the current point benchmark, first inspect instruction placement, then
evaluate preparation-object overhead. Fused owned and copied point reads are
implemented; measure their effect before considering further fusion. The common
copy path needs one call when the buffer fits; growth retries need additional
calls, and read-your-writes may discard an eagerly read native value. Blind
writes and larger values need separate workload cases to establish their benefits. Measure one
change at a time against the pinned reference and retain failed results.
Performance checks remain manual or weekly, separate from ordinary compilation.

The original source references are `src/mako/sto/Packer.hh` for
`TransactionBuffer`, `src/mako/sto/stuffed_str.hh` for capacity reuse, and
`src/mako/sto/MassTrans.hh` for `handlePutFound` and `install`, all at
`0d26e2e0b`. The [reference build recipe](testing/sto-80/README.md#build-and-reproduce)
explains how to extract that source. Current implementation points are
[native row storage](../src/mako/storage/mtree_rows.cc),
[safe native handles](../crates/sto-masstree/src/rows.rs) and the
[STO adapter](../crates/sto-masstree/src/lib.rs).

Keep storage-specific work in C++ behind safe Rust handles, with one
authoritative STO read/write set. Any optimization must preserve immutable
owned snapshots, retained prepared state and locks across 2PC waits, allocation
before irreversible publication, and final validation after all write locks
are acquired. Short RCU regions must still close before waits. Recheck the
affected ownership and conflict contracts with component tests and sanitizers;
keep the existing serializability oracles, suppression inventory and upper-layer
contracts intact. Some current bookkeeping provides these guarantees and needs
an equivalent mechanism before it can be removed.

### RocksDB transaction component

`sto-rocksdb` provides transactional rows, conflict handling, prepare/install
state and recovery directly over RocksDB. Its 4,514 Source LOC and 6,696 Total
LOC are separate from runtime orchestration. It uses `sto-core` and
`mako-rocksdb-store`; it has no dependency on Masstree, the node runtime, RPC
or Raft. `Database`, `Table`, `Worker`, `Transaction`, `Prepared`, `Checkpoint`
and the distributed participant API define its storage boundary.

`mako-storage-rocksdb` contributes 1,017 Source/Total LOC to the runtime component.
It connects that API to `mako-storage-api`, matching the ownership of
`mako-storage-masstree`. The application-facing `mako-rocksdb` compatibility API
remains above the node runtime.

Build and test the component inside the container:

```sh
cargo build --locked --manifest-path crates/Cargo.toml -p sto-rocksdb
cargo test --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --features test-hooks -- --test-threads=1
```

These commands use RocksDB and STO dependencies without Masstree or node
services. Runtime integration is covered separately by `ci/replication.sh`.

### Rust workload leaf

TPC-C is implemented in `mako-workloads/src/tpcc`. It uses the transaction
client for all five transactions. The same package owns loading/resume markers,
the micro workload, benchmark statistics, topology/CLI conversion and
`mako_bench`. Runtime `configuration::read` and node configuration remain generic.
There is no active C++ TPC-C implementation to port.

No production component, test dependency or build dependency may import this
package. `scripts/check_workload_boundary.py` checks every owned Cargo manifest,
including aliases, optional and target-specific dependencies, and rejects direct
Rust source imports/includes. Both executable build profiles run the audit; their test gates run the
negative controls. The Masstree component audit separately rejects runtime,
workloads, sharding, RPC, Raft and durable engines.

Inside the container, the existing native profile provides:

```sh
cmake --build build --target mako_bench workload_boundary_audit
cmake --build build --target rust_workload_tests
```

For Cargo-only compilation, use `-p mako-workloads --features replication,rocksdb-engine
--bin mako_bench` with native linkage configured, or `--features logging,rocksdb-engine`
for RocksDB-only. The executable name and launch/configuration syntax are unchanged.
Moved tests retain all five transaction operations, conflict rollback, cross-shard
atomicity, loader resume, durable reopen, replicated order counts and process shutdown.
For a RocksDB-only build, select `--engine rocksdb` when using
`examples/run_native.py`. The launcher emits an explicit RocksDB data directory
alongside the local/Raft log. Performance campaigns remain weekly/manual.

### RocksDB dependency ownership

All three persistent adapters use the maintained community
[`rocksdb` crate, version 0.25.0](https://docs.rs/rocksdb/0.25.0/rocksdb/).
`mako-rocksdb-store` handles rows and checkpoints, `raft-store` handles the shared
local/Raft journal, and `mako-sharding::rocks_metadata` handles migration metadata.
Mako keeps the contracts and persistence policies; upstream owns the C binding,
native handles, error allocations, iterators and snapshot destruction. These
three adapters forbid handwritten unsafe Rust.

Cargo builds the crate's pinned RocksDB 11.8.1 through `librocksdb-sys`. Each
executable uses one native implementation. The default build no longer links the
container's separate RocksDB 8.9.1. Compression codecs remain enabled so existing
compressed SST files can be read. Native builds require a C++ compiler and
libclang; the existing development container provides both. Upper protocol tests
still disable native storage features and do not compile RocksDB.

`mako-rocksdb-store` retains the `Blobs` interface, atomic ordered batches, explicit
WAL/sync policies and bounded scans. An owned snapshot uses `self_cell` to retain
an `Arc` database owner alongside upstream's borrowed snapshot. This preserves
transaction snapshot lifetimes without raw pointers or lifetime casts.
Metadata retains its independent writer lock, checksum and strict WAL recovery,
and fencing after uncertain writes. Local/Raft record encodings are unchanged.
The application-facing `mako-rocksdb` API continues to run Mako's distributed
transactions above these storage adapters.

The native engine upgrade requires forward recovery qualification. Reopening
files written by 11.8.1 with an older engine is not a supported downgrade promise.
An explicit external library override, used by TSan, must supply both
`ROCKSDB_LIB_DIR` and `ROCKSDB_INCLUDE_DIR` for the same pinned engine version.
See the [implementation plan](plans/maintained-rocksdb.md) and
[qualification record](testing/maintained-rocksdb/README.md).

### What the boundaries carry

The dependency table gives the complete declared local Cargo edges. The following
map names the contracts that cross the main architectural boundaries. Follow the
source links for signatures, error variants and proof preconditions.

| Consumer and provider | Interface and responsibility |
| --- | --- |
| Application → `mako-rocksdb` → runtime | `DB`, `Transaction`, CF handles and batches use [`backend::Backend` and `Session`](../crates/mako-rocksdb/src/backend.rs). Sessions record point and range observations. DB point reads certify them without a saved result. Writes and explicit commits retain an identity for resolution through the coordinator. See [Rust RocksDB compatibility](#rust-rocksdb-compatibility). |
| Runtime → distributed STO | [`commit::Effects`](../crates/sto-core/src/protocol/commit.rs) separates locking, registration, prepare, decision and completion. STO's verified module decides legal transitions. The runtime performs effects and owns native lifetimes. |
| Protocol/runtime → storage plugins | [`mako-storage-api`](../crates/mako-storage-api/src/lib.rs) defines database, worker, table, local transaction and retained participant contracts. Masstree and RocksDB adapters must track absence/range reads, lock before validation, retain uncertain prepares and install only the saved decision. |
| Transaction manager OCC machinery → transactional objects | [`sto-core::TObject`](../crates/sto-core/src/object.rs) defines object-local state, locking, point/predicate validation, installation and cleanup. `sto-masstree` and test datatypes implement these obligations. `sto-core` must remain independent of Masstree. |
| Runtime → Masstree transaction component | `mako-storage-masstree` consumes [`sto-masstree-api::native`](../crates/sto-masstree-api/src/native.rs); `sto-masstree` owns engine-specific transaction state. Their independent build/test boundary is described [above](#masstree-transaction-component). |
| Runtime → local/replicated journal | [`Journal`](../crates/sto-core/src/protocol/journal.rs), [`CommitLog` and `CommitPermit`](../crates/sto-core/src/protocol/contracts.rs) distinguish persistence, authority, saved decisions and applied progress. MemoryLog is the test implementation. LocalLog and ReplicatedLog share the RocksDB journal format. |
| Materialization/checkpoint → persistent rows | [`PersistentApplication`](../crates/mako-storage-api/src/lib.rs) atomically installs rows, protocol metadata and applied position. Direct RocksDB and optional Masstree use the same persistent format. Log replay fills the gap above the materialized RocksDB position. |
| Manager coordinator → runtime host | [`manager::Host`](../src/cluster/manager.rs) supplies fresh authority, atomic metadata and peer RPC. Data shards consume routing through [`ManagerClient`](../src/cluster/host.rs). |
| Runtime → Raft host → Raft core/store | [`raft-host::Host` and `StateMachine`](../crates/raft-host/src/lib.rs) carry proposals, authority, read barriers, committed application and checkpoint publication. The host drives `raft-core`; `raft-store::journal` owns persistent entries and metadata. `raft-replay` is a separate replay/checking tool. |
| Node runtime and Raft host → SRPC | [`Transport`](../crates/sto-core/src/protocol/contracts.rs) exchanges bounded owned requests and replies; [`runtime::rpc`](../crates/mako-runtime/src/rpc.rs) binds them to Rust SRPC services. [`protocol::wire`](../crates/sto-core/src/protocol/wire.rs), runtime wire modules and Raft codecs are compatibility boundaries, even though Cargo sees only a package dependency. |
| Sharding → runtime storage host | [`Source` and `Store`](../src/cluster/storage.rs), [`RawStore`](../src/cluster/transfer.rs), and [`DurableKv`](../src/cluster/durable_kv.rs) cover ordered range scans, exact EOF, scoped mutations and atomic metadata writes with Unknown outcomes. Admission and drain protect migration ranges. |
| Sharding host → native adapters | [`HostAbi`](../src/cluster/host.rs) holds the host context and its thread-entry, storage (open, scan, put, remove) and peer-RPC callbacks, plus two retained epoch slots. Rows and replies return through the `RowSink` and `ReplySink` callback types. The runtime migration adapter applies `shard-host-core` scan bounds and supplies physical effects through the transaction/storage contracts. These callback edges are absent from Cargo's dependency counts. |
| Sharding → transactional range exclusion | [`RangeLocks` and `RangeGuard`](../src/cluster/range_lock.rs) bind acquisition, drainage and I/O authorization to a migration plan. The shared implementation is [`sto_core::protocol::range_lock`](../crates/sto-core/src/protocol/range_lock.rs); the runtime supplies the same provider for both storage modes. |
| Rust ordered index → native storage | `masstree` → `mtree-sys` → [`mtree_abi.h`](../src/mako/storage/mtree_abi.h). The ABIs carry byte slices, scans, opaque ownership and thread/RCU lifetime requirements. The support closure includes allocator, RCU and registration code. |
| RocksDB adapters → external RocksDB | `mako-rocksdb-store` implements byte-store contracts over the maintained `rocksdb` crate; `sto-rocksdb` adds transactional row/version state. `raft-store` and sharding metadata use the same upstream crate. RocksDB atomicity/durability remain lower-layer obligations. |
| Verification and comparison tools → components | `mako-history` checks histories; `sto-test-datatypes` supplies object implementations. `srpc-verify`, `tla/mako` and protocol proof files import or model canonical source. Component benchmarks remain separate from the outer protocol's development gate. |

Here, owned means maintained in this checkout, including the Masstree fork and
its storage support. It does not imply original authorship.

The native Masstree bucket counts the maintained source tree, including files
outside the current link. It is not the C++ linked-size claim. The default native
build compiles the 16 translation units listed in
[`native-storage-sources.txt`](../cmake/native-storage-sources.txt), with the
reviewed support closure in
[`native-storage-headers.txt`](../cmake/native-storage-headers.txt). SRPC's native
bucket is C and assembly, with roles and architecture selection recorded in
[`native-kernels.json`](../src/srpc/scripts/native-kernels.json). It does not
represent a C++ RPC backend.

Source imports also cross boundaries without a normal Cargo edge. Sharding
proofs import `shard-host-core`, `sto-core`'s verified protocol module and
`tla/mako` files with `#[path]`; SRPC's generated
crate view and verification harness reuse canonical SRPC modules. Some integration tests reuse another crate's contract test source. The ledger charges each physical file to one owner,
regardless of how many times it is imported.

`raft-store` still contains the earlier segmented WAL and its component tests,
alongside the production RocksDB journal. `historical-models` includes
`tla/mako-original` and `Janus.tla`. `repository-tooling` includes older experiment
scripts as well as current automation. These are maintenance inventory, not a
claim that every counted file runs in the distributed application.

### Size and interface review policy

Use these as initial review thresholds, not automatic build failures. They are
proposed budgets; the existing baseline records exceptions without requiring an
unrelated rewrite.

| Measure | Review trigger | Required review |
| --- | --- | --- |
| Source per component | Over 5,000 NLOC | Identify independent state/ownership responsibilities and an extraction boundary. Above 10,000, record an extraction plan or a concrete reason to keep it together. |
| Source per file | Over 1,000 NLOC | Inspect responsibility boundaries and embedded tests/proofs before splitting. A file move alone is not component decomposition. |
| Owned normal dependencies | More than 5 direct dependencies | Review whether this is deliberate composition or access to another component's internals. Composition roots can justify a larger count. |
| Adapter contract | More than 15 executable methods on one trait | Check whether all operations share one lifetime, authority and failure model. Include inherited operations when reviewing the real interface. |
| Cross-component interface change | Any new callback family, wire operation, persisted field or dependency cycle | Record caller/provider, ownership, ordering, failure/Unknown handling, compatibility and the contract test or proof that checks it. |

`CommitLog` currently declares 13 executable methods and inherits four from
`Journal`. Its effective 17-method contract already crosses the proposed
interface threshold. Review the journal state operations separately from
authority, checkpoint and gateway receipt operations before adding more.

A component split should reduce what each side must understand. Keep state and
its invariants together; expose a small request/result or trait boundary. Avoid
moving half an invariant behind callbacks or creating a cycle just to meet a
line budget. High fan-in identifies contracts with many consumers, so changing
those contracts needs broader compatibility review. Pub-hit growth is a prompt
to inspect visibility, not a numerical acceptance rule.

The largest files and package totals above identify where to investigate first.
For example, `sto-core` includes inline tests, so Source LOC includes more
than executable production code. The Masstree adapter now keeps its behavioral
regressions in separate native integration suites.
Candidate boundaries within the current crates are:

| Current component | Candidate responsibilities to assess separately |
| --- | --- |
| `mako-mongodb` | Assess BSON command decoding and query evaluation separately from session state. Keep transaction admission, snapshot ownership and Raft replay behind the storage adapter. |
| `mako-runtime` | Participant/coordinator services; journal application and checkpoint/recovery; migration host; gateway/Redis/API transport; node/configuration and CLI tools. Keep the final node wiring as a composition root. |
| `mako-sharding` | Routing/admission; range transfer; durable migration actors; native host bindings; proof-only modules. Preserve the independent models and same-source refinement links. |
| `sto-core` | Transaction frame and commit protocols; object capability contracts; optional specialized transaction datatypes. Preserve one owner for terminal cleanup. |
| `sto-masstree` | STO callback forwarding and predicate observations. Keep native row storage in C++ and core tests independent of real storage. |
| `sto-masstree-api` | Safe storage facade and affine participant workers. Preserve one ownership capsule and collect redo from the core write set. |
| `srpc` | RPC/channel/client/server policy; reactor/fiber execution; serialization and platform leaves. Keep platform bindings independently auditable. |
| `raft-core` and `raft-store` | Consensus transitions and their proofs; storage interface; production journal versus retained segmented-WAL inspection code. Do not count moving proof code out as reducing consensus complexity. |

Before an extraction, record its current files, total NLOC, consumers and
contract operations from the ledger. Afterward, compare both resulting owners,
new dependencies and the operations crossing the new boundary. Run each
component's focused tests and the relevant contract/proof checks. Performance
qualification stays in its separate scheduled suite.

## Supported storage composition

The distributed application supports RocksDB with the transaction wrapper, or
that same persistent store with optional Masstree acceleration. Both use the
common OCC + 2PC protocol and local/Raft journal. The Masstree mode serves
transactions from a full in-memory committed image. It writes committed
effects to RocksDB in bounded batches and recovers the committed gap from the
log.

The earlier standalone `mako-cache` and `mrx` engines, cache-only
`mako-engine*` facades, `mrxdb` C API, `mtx` ABI, cache benchmarks and their CI
entry points are retired. Their generic byte-store contracts now live with the
storage adapter in `mako-rocksdb-store`; the shared timestamp type lives in
`sto_core::clock`. No standalone cache engine or cache feature remains in the active
Cargo graph. The standalone RocksDB/Raft service and its separate RPC/C client
API are also retired. Deploy the distributed runtime with one shard for the
single-shard service case; it uses the same OCC + 2PC path and storage adapters.
`ci/replication.sh` qualifies the shared components and the RocksDB runtime.

The [retirement plan](plans/retire-standalone-caches.md) records the scope and
validation. Historical cache reports describe their original revisions; they
are not instructions for building the supported storage paths.

## Transaction execution

A `Client` identifies its coordinator shard and worker stream. Each attempt has
a random client incarnation and an increasing attempt number. Each participant
also issues a stream lease. The global transaction ID and participant lease are
different identities; a lease cannot replace a transaction ID during recovery.

[`Transaction::commit`](../crates/mako-runtime/src/client.rs) calls the common
[`commit::coordinate`](../crates/sto-core/src/protocol/commit.rs) driver for any
participant count. The Rust RocksDB API uses that client. A one-participant
application transaction has the same locking, prepare, saved-decision and
completion semantics as a transaction with several participants.

The repository also exposes lower-level local entry points.
[`WorkerBackend::begin` and `LocalTransaction`](../crates/mako-storage-api/src/lib.rs)
support loading and component transactions. `sto-core::LocalCommit` retains
local execution support for direct storage users and component tests. These entry points are
outside the distributed application's commit path. Grouping the transaction
manager as one architectural component does not imply those APIs have been
removed.

`Client::begin` enrolls the coordinator's local participant. Reads, scans and
private writes use the same retained worker service on local and remote shards.
The caller's `sto::Worker` argument still enforces database ownership and the
public borrowing contract. It does not own the prepared transaction frame.

Execution is optimistic. A transaction reads committed versions and its own
private writes. The storage adapter records present and absent point reads and
scan predicates. A failed operation poisons that attempt, so ignoring an
operation error cannot commit the successful prefix of a transaction body.
Remote writes are staged immediately as private intents. They do not acquire
all write locks until the commit driver begins preparation.

Participant membership, routes and the read/write sets stop changing before
preparation. The coordinator includes its own shard even for an empty or
read-only local participant. In a transaction that writes, participants that
only read follow the same validation and decision protocol as the writers.

## OCC and two-phase commit

The runtime connects `client.rs::NativeEffects` and `prepared.rs::NativeEngine`
to the two drivers in `sto_core::protocol::commit`. The `coordinate` driver
handles writes and recoverable results.

1. **Lock every participant.** Freeze execution and acquire each participant's
   write locks. A conflict causes cleanup before any Prepare is sent. Each
   participant returns a timestamp proposal above its read dependencies and its
   durability policy. The driver rejects mixed durable and volatile membership.
2. **Register and prepare.** After every lock acknowledgement, choose the common
   timestamp and save `Begin` at the coordinator. Send the exact frozen
   descriptor to every participant. Each validates its point reads, absent
   reads and scan predicates, exports owned redo, and saves `Prepare` before
   returning Yes. Prepare publishes no committed rows.
3. **Record the decision.** Commit requires every member's Yes vote. Otherwise
   the coordinator chooses Abort. Its journal atomically establishes one
   immutable decision. A lost acknowledgement means Unknown until that record
   can be read or the identical operation retried.
4. **Complete the decision.** Participants check the coordinator authority and
   save completion. Commit publishes the saved intent; Abort discards it.
   Completion is idempotent. Locks and migration pins remain until the physical
   terminal action finishes. A native installation failure after saved Commit
   fences the shard for recovery.
5. **Reply to the client.** Success requires Commit acknowledgements from every
   member. A saved Commit with missing acknowledgements is still committed and
   returns Unknown to the caller. It must never become a retryable Abort.

The `read_only` driver uses step 1 and the same common timestamp. It checks
each observation and confirms the original leader with a fresh majority
while the transaction is still protected. Since there are no changes to
publish and the caller can repeat the read, it releases every participant
without registering a transaction, casting a vote or saving a result.

The lock barrier and validation round are substeps of Prepare. They do not add
another transaction-commit phase. There is no shard-wide certification lock.

For example, A reads x and writes y, while B reads y and writes x. Both cannot
commit with their original observations: after all write locks are acquired,
at least one final validation observes a changed version or a conflicting lock.
The same obligation applies to absent keys and range predicates. Protecting
only existing point rows would leave phantom cycles possible.

Under the storage contract, the global lock barrier supplies a candidate serial
position. All of the transaction's reads precede that barrier; final validation
follows it. A conflicting writer that could invalidate an observation must
change its version or hold protection detectable by validation. The storage
adapter must enforce this for every writer and predicate. The upper state proof
alone does not prove that physical storage supplies these facts.

### Participant states and uncertain results

| State | Meaning | May release protection without a saved decision? |
| --- | --- | --- |
| Executing | Collecting private intents and observations | Yes |
| Locked | Frozen write locks acknowledged; no Yes yet | Yes |
| Preparing | Validated intent exists; prepare append may have succeeded | No |
| Prepared | Prepare is saved and Yes can be returned | No |
| Committed / Aborted | Saved outcome physically completed | Protection has been released |

Preparing is necessary because a storage error can follow persistence. A
participant must not treat a lost prepare acknowledgement as proof that it never
voted Yes. Higher terms, new stream claims, delayed ordinary Abort messages and
listener teardown cannot discard Preparing or Prepared work.

For recoverable work, `Transaction::id()` exposes the stable ID. The runtime
client's `resolve(store, id)` reads or establishes the authoritative decision
for its last attempt and retries completion without rerunning the body.
The client can resume after all acknowledgements or confirmed session expiry.
If a recoverable number never reached the log, resolution seals it as Abort
and prevents a late start. Unavailable authority or a missing registration
without a number leaves the outcome Unknown. For an unsaved read the client
can only check the session and ask the caller to try again.

### Numbered transactions

Embedded writes, explicit transactions and snapshot reads open a session
through the log if necessary. Snapshot reads still save no decision.
The gateway SDK opens a session by RPC. Each session
numbers transactions starting at one. Workers sharing the session may finish
in any order. A later request acknowledges the contiguous prefix of delivered
results and unused numbers. When a logged operation advances the prefix it
also deletes the corresponding results and gateway receipts. A retry of a
mutation above the prefix returns its saved result or joins the original
request. The sequential gateway SDK sends
the preceding sequence as its prefix. Pipelined clients send their own prefix
in `Message::NumberedGateway`. A session is named by its ID and a random
128-bit token from the open reply. Requests with another token, or a bare
`Message::Gateway` with a session ID, get `SessionExpired`.
Before sending a recoverable gateway request, save the pair returned by
`GatewayClient::request_id()` along with the exact operation. This finishes
any implicit `begin` needed to reopen a group before returning the session
key and sequence. The next operation uses that pair. Asking for the pair
again returns the same one until the operation finishes. A separate call to
`session_id()` explicitly refreshes the key if no request is pending.
On reconnect, pass the saved pair to `with_identity` and repeat the exact
operation. The SDK recovers the original group token by RPC. It can then
retry even a closing request whose reply was lost.
Gateway `begin` and `commit` still group operations that commit individually.

The gateway server repeats an operation which conflicts, up to 16 times, under
the same number. It saves the final answer for mutations and group commands.
A GET uses the same number window and checks. The leader remembers the prefix
and activity received with a read in memory. The next logged request carries
the prefix into the journal. After a leader change the client must keep
sending its contiguous prefix, including the reads. Never reuse a read
number for a different operation.

Plain embedded `DB` point reads and `multi_get` leave no result to look up.
With a live session they use its token, number window and result budget.
The handle accounts for each read in the contiguous prefix, even if it has
to discard the answer and try again. A read cannot acknowledge an earlier
write whose result is still missing. Before a session opens, or when an
idle session is due for expiry, a read checks capacity and uses a fresh
worker lease. It issues no session ID and logs no Open, Touch or Expire.
Session retirement still requires a logged command.

A session ends after `idle_ms` without a transaction. A new transaction
can open another session before it gets a number. The gateway SDK checks
its own session before assigning that number. A resumed session or an
already numbered request can report `SessionExpired` even on its first
delivery over this connection. Another copy may have committed. The caller
decides whether to start new work.

Dropping the last `DB` handle closes an open session except during a panic.
`mako_client` closes its session at the end of its input. Call
`GatewayClient::close` or `Client::close` in other programs. Closing is
refused while a transaction has no known result. Dropping a `GatewayClient`
only disconnects, so that its key can still be resumed.

Use `DB::session_limits` and `DB::set_session_limits`, the corresponding
gateway methods, or these JSON lines in `mako_client` to read and change the
limits while the database runs.

```json
{"op":"session_limits"}
{"op":"session_limits","limits":{"idle_ms":1800000,"window":128,"max_sessions":4096,"result_bytes":1048576}}
```

These are the defaults. All four values must be positive. The window can
reach 65,536. At 128, a stalled number 1 permits numbers 2 through 128.
`result_bytes` limits the saved results of one session. The database first
subtracts results acknowledged by the request. At or above the limit it
admits retries and the missing number immediately after the acknowledged
prefix. For example, if number 2 fills the budget before 1 arrives, 1 can
still run so the client can acknowledge both. Only one new request at a
time can use this exception in a session. Its result, the result that fills
the budget and work already running can take the session over the limit.

When earlier work on the same embedded handle fills the window or result
budget, new attempts wait in arrival order. Finishing the oldest work or
resolving a missing reply can free several numbers at once. Transactions
wait up to 10 seconds. Current point reads and `multi_get` wait up to
2.5 seconds or half the time left before the read deadline, whichever is
shorter. This leaves time for validation and cleanup.

If the wait times out, the caller gets `SessionBusy` without a new number.
This can happen if a caller keeps a transaction open while starting more
work on the same handle. The database session count limit and pipelined
gateway requests can still return `SessionBusy` immediately.

Lowering a limit preserves admitted work. Idle expiry frees sessions with
no running transaction or outstanding decision or completion. The leader
records expiry through the log. The settings and the highest issued ID
survive restarts and leader changes. Multiple owners and migration keep their
existing transaction records and reject changes to these settings.

## Durability and recovery

The optional [S3 storage tiers](architecture/rocksdb-s3.md) require
`s3-sim` and an explicit loopback destination. Use `--s3-sim` for working
SSTs and file metadata, `--journal-s3-sim` for LocalLog or Raft SSTs, or
both. The journal's WAL, MANIFEST, table references and host checkpoint
remain on durable local storage. Recovery also needs the remote tables
they reference. An unclean cloud working generation requires
[offline recovery](operations/s3-simulation.md) into a fresh location.
See [qualification results](testing/s3-simulation/README.md) and the
[remaining release checks](plans/log-centric-storage.md#remaining-release-checks).

All three backends implement `CommitLog: Journal`. The shared contract includes
journal apply/lookup, immutable decisions, durability reporting, admission,
readiness and shutdown. Every backend owns its journal; the store never supplies
a hidden memory fallback.

| Implementation | Use | Storage |
| --- | --- | --- |
| `MemoryLog` | Isolated tests and explicit volatile native test fixtures | Memory only, with no restart guarantee |
| `LocalLog` | A founding voter | Direct append to the common RocksDB journal |
| `ReplicatedLog` | Configured replicas | The same journal ordered by Raft |

`MemoryLog` lives in `sto_core::protocol::journal` and has no native backend dependencies.
Native test configuration must opt into it with `volatile: true`. The two typed
logs in `mako_runtime::log` share the same implementation. A running node owns a
single `Log<Mode>` so it can switch ordering drivers without replacing the state
machine, application handles or journal.
The upper protocol uses their backend-independent `Journal` contract.

Each participating shard chooses one journal policy:

| Policy | Journal acknowledgement | Restart guarantee |
| --- | --- | --- |
| Volatile | In-memory transition | None |
| Embedded local, one journal | RocksDB WAL written to the operating system and command applied. Optional disk barrier per transaction. | All acknowledged writes on process restart. A machine failure can lose recent writes after the last barrier. |
| Local servers and independent shards | Synchronous RocksDB log append and committed state-machine application | Recovery from the forced log on each shard |
| Replicated | Current Raft authority and applied committed record, with synchronous durable storage | Recovery from the surviving committed replica prefix |

The separate runtime setting `sync_writes: false` cannot advertise durable
transactions. All participants must agree on the journal policy. The embedded
API uses `sync_writes: true` and chooses the barrier for each transaction.

Both production modes use `<log-root>/log/base` for the ordered RocksDB log.
The configured `engine.directory` holds the common applied RocksDB state.
The `kind: masstree` compatibility spelling derives `<log-root>/data`. The log stores index/term/payload
entries, hard state, committed prefix, journal sequence, snapshot boundary and
exact authority metadata in one versioned format. The creation batch binds the
group ID, local server ID, original voters, initial row identity and routing
namespace to the private journal and data identity, durability policy and initial
hard state. The journal WAL stays enabled. Structural changes and all Raft
entries use synchronous atomic batches.

The common keys are `f` (format version), `a` (exact authority and sync policy),
`i` (store identity), `h` (term, vote and committed index), `c` (transition
sequence), `s` (snapshot boundary/reference), and `e` followed by a big-endian
index (entry). Entry values contain a little-endian term and a tagged payload.
Tag `0` means no-op, `1` precedes application bytes, `2` precedes the
membership and `3` precedes the checkpoint threshold in big-endian bytes.
The founding voter starts with a self vote and a committed term-1
no-op. Both drivers recover the same terms, receipts, checkpoint and membership
history.

A local append atomically saves its command and advances the committed prefix,
then calls the application state machine. Raft saves entries and advances that
prefix only through its consensus decisions. In either mode, recovery replays
committed commands above the application's saved position. Failure after a saved
command fences the driver until recovery, preserving an uncertain or committed
outcome. Append alone cannot make an uncommitted Raft suffix visible.

The direct path requires the original sole voter, its own vote, a fully
committed log and a committed entry from the current term. Membership history
makes the switch to Raft permanent, even after removing the last learner.
Changing configuration cannot turn a Raft suffix into committed data.

The journal records `Begin`, `Prepare`, `Decide` and `Complete`. A prepare stores
the full descriptor, final row intents and any gateway receipt. Completion
records committed rows, the participant outcome and the gateway receipt. The
direct adapter persists them immediately; the Masstree path batches them into
RocksDB while the committed log covers the gap. Prepared rows stay separate from committed rows.
The descriptor binds protocol version, transaction ID, common timestamp,
membership, participant leases and recovery endpoints.

Before foreground admission after startup or a leadership change, the service
loads unresolved prepares and reconstructs their native write protection. It
compares reconstructed redo with the saved intent. A mismatch fences the shard;
it does not turn a promised Commit into an Abort. Only after all unresolved
intents have been protected can new transactions execute.

A coordinator authority can save Abort for a still-pending registration. This
races atomically with the foreground Commit writer: whichever decision is saved
first remains authoritative. A participant cannot make that choice on its own.
If the coordinator is unreachable, prepared work blocks until authority returns.

Retained workers retry resolution after inactivity. Unprepared work may expire
and abort after 30 seconds without progress. Preparing and Prepared work instead
ask the coordinator to resolve the decision. Recovery retries preserve the
same ID and intent; no timeout authorizes an autonomous prepared abort.

When an internal migration write needs resolution, the server logs the type
of write, transaction ID, term, phase and error. It keeps the worker and any
prepared locks. Admission stays closed while the answer is in doubt. If the
group has lost quorum, restore quorum so the log can advance. A new leader
can settle the same transaction. The original worker publishes a saved Commit
once at its original timestamp. A leader that is still restoring its migration
view reports busy to new data requests.

A former leader can still fail closed when a new prefix conflicts with other
active native transactions. Damaged journal evidence or failed native
installation also requires recovery. Look for `shard requires recovery` or
`migration storage requires restart`. The latter stops the process. Preserve
the durable directory and restart from it so recovery can run before serving.

Closing an RPC listener preserves prepared workers in the `Store`. Explicit
shard shutdown joins those workers and closes their native scopes. Durable
records survive and must be recovered before serving again. Volatile mode loses
its state on process shutdown. The [session rules](#numbered-transactions)
determine which results and gateway receipts must survive a checkpoint.

### Automatic checkpoints and log size

By default a local database starts a checkpoint after applying 2 GiB of log.
A replicated group uses 256 MiB. Adding the first replica switches the
default to 256 MiB. An explicit limit follows the database through that
switch, even if the value chosen was 2 GiB. A checkpoint from an older
release keeps its saved limit, including 256 MiB.
Use `Options::set_checkpoint_bytes` at open or `DB::set_checkpoint_bytes`
while serving. A database group shares one limit through
`GroupOptions::checkpoint_bytes` and `DatabaseGroup::set_checkpoint_bytes`.
The value must be positive. The leader records a change in the log. Omitting
the option on reopen keeps the saved limit.

Local databases in a process share one in-memory log cache. It keeps the
newest entries up to 256 MiB (including slot storage) or 262,144 entries,
whichever limit comes first. Use `mako_rocksdb::set_log_cache_limits(bytes,
entries)` to set both positive limits. A shrink can return `Busy` while a
write is in progress. Writers wait if the oldest entries still need a WAL
sync or application. One larger command can run alone. An entry can leave
the cache once durable and applied. It remains in the journal until a
checkpoint covers it. Open validates the journal as a stream. Adding the
first replica can take a checkpoint first to bound the suffix passed to Raft.
Before the first membership entry the direct writer stops admission, forces
the journal, flushes all working databases and restores their synchronous
row WALs. A voter must remember its vote and acknowledged entries after
restart for other servers to rely on its replies. Replicated groups always
force, even if membership later shrinks to one voter.

The log byte counters include entry keys, terms, tags and payloads. Physical disk use
also depends on RocksDB compaction and checkpoint files. Use
`DB::replica_status` to compare `applied_log_bytes` and `retained_log_bytes`
with `checkpoint_bytes` and `hard_log_limit_bytes`. The retained count also
includes unapplied and uncommitted entries. New writes pause at the threshold
plus the larger of the threshold and 1 MiB. An admitted write can cross that
limit. Admission uses the smallest of the applied setting and all pending
changes. A full voter can still campaign and replicate a new leader's inherited
suffix through its first entry. Each election win adds one 18-byte no-op.
If the voter saves only part of a batch, it reports log pressure. The leader
retries a shorter prefix so the voter can confirm the election entry even
when it cannot yet accept a new write. Only a successful reply earns credit.
The 64 KiB reserve for singleton address changes never gates elections.
If preparation fails, the server reports `checkpoint_error` and retries without waiting for
another write. An uncertain journal update requires recovery.

The host freezes the exact applied state. Later writes can proceed while a
worker validates and syncs that private copy. One journal batch names the
durable image and removes the covered log prefix. A replica that needs entries
below the new boundary installs a snapshot and then copies the rest of the log.
While replicas catch up, the leader can resend up to 512 MiB or 2,097,152
committed entries across newer cuts, whichever limit comes first. This
in-memory window is shared by all transfers. A receiver that falls outside
the window needs a newer snapshot. Resends and ordinary transfers share the
same outbound byte limit. A server defers automatic cuts while two old
snapshots are awaiting or undergoing deletion.

Each fingerprint covers the preceding digest, index, term and tagged command.
The checkpoint keeps one cumulative fingerprint for its prefix. The working
database drops older fingerprints once the journal durably selects the image.
A cutoff or settings change participates in the same chain as a write.
The latest change keeps its position, predecessor and digest, together with
a separate storage receipt. After a cut, the sealed image authenticates
that change until a newer one appears in the journal suffix. At equal
positions recovery also compares retained row versions, transaction
outcomes, sessions and their replies, settings and the cutoff. Different
physical compaction schedules can leave obsolete versions on one copy.

Opening always checks the journal reference, manifest digest, membership,
file inventory and lengths. With a newer working state, the single-database
runtime verifies the checkpoint metadata it needs for the history check.
At the exact cut it can also keep the working rows if it proves they share
all their storage with the checkpoint. A group recovers its shared catalog
and may have to install individual members, so it checks the entire image.
Damage to an unused file can remain undetected until the image is needed.
The host verifies the entire image before recovering state from it or
starting a transfer. The receiver hashes the incoming bytes and checks each
digest, length and the inventory before staging the installation.

When sealing a checkpoint, the host carries forward an SST digest only if
the previous manifest still authenticates the same path and length and the
two names are hard links to the same file. It hashes every other file.
An equal-position comparison can establish row equality from identical
linked tables when both snapshots cover all writes, have no pending row
writes in memory and use the same history cutoff. Otherwise it compares
the retained versions. Metadata is compared in either case.

Opening checks the data against the journal history. Keep data and journal
together when restoring a database. Explicit rebuild descriptors are enrolled
separately so that an older descriptor can still be checked after truncation.
Each distinct descriptor adds one journal key.

The shared log directory format is `mako-rocks-log/1`. Only the current native
RocksDB row layout and transaction-journal commands are supported. Retired row
mirrors, file-only checkpoints, prefixed-key directories, row-command journals
and the C++ WAL have no compatibility reader or upgrade tool. Startup rejects
unsupported layouts while leaving their files intact. Use fresh Mako directories
when developing across incompatible format changes. Mixed old/new protocol
operation is unsupported.

Local logs reclaim obsolete checkpoint generations and abandoned attempts only
after validating recovered authority or flushing the replacement snapshot
reference. The current checkpoint remains intact. After the last outgoing
stream releases the old image, a dedicated worker removes it and syncs both
directories. Shutdown joins this worker before releasing the journal. Both
transaction adapters use the same native RocksDB checkpoint format.

## RocksDB with optional Masstree

RocksDB is the final data store in both configurations. Select the transaction
adapter with one flag and keep the data and log directories unchanged:

```yaml
engine:
  kind: rocksdb
  directory: /data/shard/data
  masstree: true # false uses the direct RocksDB STO adapter
persistence:
  directory: /data/shard
  create: false
  sync_writes: true
```

The direct adapter applies each committed command atomically to RocksDB. With
Masstree enabled, its STO adapter serves transactions from a full in-memory
committed image. Each transaction still saves its Prepare and decision through
LocalLog or ReplicatedLog. Already committed effects accumulate in bounded
batches for RocksDB. No second validation or transaction decision occurs during
materialization. Undecided Prepare rows remain invisible.

The default flush targets are 128 log records, 8 MiB of estimated buffered data,
50,000 row effects, or a 100 ms timer. A single legal command larger than a target
flushes alone. Checkpoints and orderly shutdown also flush. A failed or uncertain
flush fences admission, leaving recovery to the committed log.

Let C be the committed log position, A the applied application position and D the
materialized RocksDB position. Healthy application cuts satisfy D <= A <= C. Direct mode
keeps D = A; Masstree can have D < A. Each RocksDB batch atomically saves its rows,
tombstones, logical versions, protocol metadata, receipts, replay identities and
D. A checkpoint pauses committed publication to flush D to A and take a native
RocksDB snapshot. The host can trim only through that frozen position once it
has published the image, even if A has advanced in the meantime.
This includes a saved Complete even if its affine worker has not installed yet.

Recovery loads the RocksDB base and replays the committed log suffix above D.
Masstree reconstructs its in-memory image before restoring unresolved prepares,
write protection and migration pins. Previous RAM progress never authorizes
skipping replay. The two modes use the same owner/schema identity and checkpoint
format. Compatible replicas in one Raft group may use different adapters.

Stop the node, change only `masstree`, and restart with `create: false` to switch
modes. No conversion or data copy is required. This is a restart toggle; it does
not add live switching, eviction or lazy cache misses. Masstree must fit the full
committed image in RAM. Old file-only Masstree stores are unsupported. The [adjustment plan](plans/rocksdb-optional-masstree.md) tracks the change.

## Gateway and application APIs

The gateway commits each storage operation independently. Session grouping does
not undo already committed operations. Redis MULTI/EXEC uses the distributed
transaction client instead.

Gateway writes, including unsuccessful inserts and missing-key deletes, use
OCC and two-phase commit. The saved prepare includes the exact response. Completion
persists that response with the row effects, allowing an identical gateway
request to recover its result after a lost reply or failover. Reusing a gateway
write identity with another payload is rejected. A pending prepared gateway operation
returns Unknown and cannot be executed as a fresh operation.

Gateway GET, embedded DB point reads and read-only runtime transactions
without a result handoff lock the participants, choose the common
read time, validate point and range observations, and confirm current leader
authority before releasing the locks. They write no transaction or result
record. An interrupted read can be repeated and can see newer data.
The gateway SDK retries a standalone GET within the original
call deadline. The runtime's `Client::scan` does the same for a standalone
scan after confirming cleanup of the previous attempt. If a second cleanup
reply is lost, the stream stays fenced and the caller needs a new stream.
Neither API replays a read inside a longer transaction. Retry that whole
transaction only when its outcome permits it. Opening a session and changing
the session group still use the log.

| What happened | Runtime and gateway | Embedded DB point reads and `multi_get` | Caller action |
|---|---|---|---|
| No leader confirmed a quorum, the route changed, or a repeatable read lost its reply | `RouteChanged` | `TryAgain`, no transaction ID | Rediscover the leader and repeat the whole read or transaction. |
| The read conflicted with an update or the worker was busy | `Conflict` or `Busy` | `Busy` | Back off and repeat the whole operation. |
| Cleanup of the caller's runtime stream is unconfirmed | `Transport` on that stream, including a lookup of that read | The handle fences the stream and retries on an available one. An interrupted call returns `TryAgain` without an ID. | Use a new stream for the runtime read. Do not reuse a fenced one. |
| A write or an explicit embedded commit may have taken effect | A transport error or uncertain result can leave the original request pending. | Plain reads never enter this case. Explicit transactions can return `UnknownCommit`. | Keep the original request or transaction ID and resolve it before starting fresh. |

The runtime's `Client::run` returns the retry code to the application. It
does not repeat application code. A grouped gateway GET also returns the
error to its caller without replaying the group. A pending mutation or an
implicit session BEGIN keeps its identity even when a GET is attempted.

The native SDK accepts owned keys and values. Routed requests include the table,
owner and ownership generation. Paged scans verify cursor identity, ordering,
bounds, explicit EOF and snapshot provenance before returning rows to the caller.
Transaction resource and wire limits remain enforced independently of the scan
page size. A durable prepare record is limited to 32 MiB including its keys and
transaction metadata. Application RPCs and local/Raft journal commands allow
32 MiB plus 64 KiB for outer envelopes. Volatile prepared intents may aggregate
bounded messages up to 128 MiB. The durable Redis command-data limit remains
2 MiB; the native RocksDB API's limits are documented below.

## Rust RocksDB compatibility

`crates/mako-rocksdb` provides a Rust API subset modeled on the community
[`rocksdb` crate 0.25.0](https://github.com/rust-rocksdb/rust-rocksdb/tree/v0.25.0).
Its `OptimisticTransactionDB` and `DB` alias run Mako's distributed OCC + 2PC.
Every committed write reaches the configured local or Raft decision log.
The API supports direct RocksDB and RocksDB with optional Masstree through the
same types and methods. It does not introduce another native RocksDB binding.

As with plain RocksDB, close the database before ending the process. Finish
transactions, release iterators and snapshots, then drop all database handles
and any owning `DatabaseGroup`. Calling `std::process::exit` with the database
open can run native exit handlers while RocksDB threads are still working.
Clean close forces the journal and working data.

### Local write durability

**Killing the process preserves every acknowledged write. A power failure
or kernel crash can lose the newest writes.** By default, an ordinary write
to a local database returns after the operating system has accepted the
journal WAL bytes and Mako has applied the transaction. No acknowledged
write depends only on a buffer in the process. There is no fixed bound in
seconds or transactions on how much a machine failure can lose.

To persist a transaction and everything before it in the same journal, use
`WriteOptions::set_sync(true)` with `put_opt`, `write_opt` or
`transaction_opt`. A successful empty synchronous batch also forces earlier
writes. For example, after this succeeds both keys survive a machine failure.

```rust,ignore
db.put(b"first", b"one")?;
let mut options = mako_rocksdb::WriteOptions::default();
options.set_sync(true);
db.put_opt(b"second", b"two", &options)?;
```

One journal barrier covers the transaction. Concurrent callers can share it.
The same rule covers all members of an all-local `DatabaseGroup` that share
one journal. Transactions across independent shard journals keep synchronous
two-phase commit on every shard. If a participant restarts before the
coordinator, it keeps prepared keys locked and retries the decision lookup.
Reads of those keys can return `Busy` until the coordinator is available.
Replicated groups always force. MongoDB and Redis keep their existing
server durability settings. A SQL adapter using the embedded API must
request `set_sync(true)` if it promises durable commits.

On restart, the local database automatically recovers a consistent prefix.
RocksDB discards an incomplete final WAL batch. Recovery starts at the
working receipt or selected checkpoint, using the original seed before the
first checkpoint. It replays the surviving commands and finishes any
interrupted transaction according to its saved decision. A transaction
without a surviving decision aborts. Each transaction is complete or absent.

The journal contains the row changes. The direct writer applies them to
memory without a second WAL, forces the journal before flushing rows, then
flushes row families and their receipt atomically. A row can never outlast
its journal entry or the checkpoint that covers it.

Opening, closing or expiring a session, saving a retry result, changing a
setting and advancing the history cutoff force the journal. Replay rebuilds
these records, so a short session need not create a new table file. The
barrier also covers earlier writes. Creation, conversion, membership,
checkpoint files, selection and trimming still wait for disk. Clean close
and adding the first replica force the journal and drain the working rows
before giving up local ownership.

Local row flushes wait for their own files. They skip RocksDB's advance
check for a possible write stall in any family. A second compaction can
process metadata while a large data file is being rewritten. If compaction
falls behind, RocksDB can still slow or stop writes across the database
until it catches up. The default thresholds are 20 and 36 level-zero files
in a family. Slow storage can still delay writes, open and close.

Recovery assumes the disk honors a successful sync and a torn WAL ends
partway through its last record. A foreign journal, a journal behind the
saved rows or damage inside the log still fails ownership or integrity checks.

### Opening an embedded database

Enable the `rocksdb-engine` Cargo feature. Enable `masstree-engine` as well to
allow `Options::set_masstree(true)`. With default features disabled, the crate
contains only the facade and backend contracts, which the fast upper gate tests
without RocksDB, Masstree, SRPC or Raft.

Concrete integration tests enable `native-fixtures` to create and inspect files
with the upstream `rocksdb` crate. The native and RocksDB runtime CMake test
targets enable it explicitly. It is absent from ordinary facade builds and the
upper gate, so fixture dependencies cannot pull a native engine into that gate.

```rust
use mako_rocksdb::{OptimisticTransactionDB, Options};

let mut options = Options::default();
options.create_if_missing(true);
let db = OptimisticTransactionDB::open(&options, "/data/mako")?;
let tx = db.transaction();
tx.put(b"account:alice", b"100")?;
tx.put(b"account:bob", b"200")?;
tx.commit()?;
assert_eq!(db.get(b"account:alice")?, Some(b"100".to_vec()));
```

`open` starts a local single-shard node with four concurrent transaction
streams by default. `open_default` enables creation. `open_cf` accepts the full
set of column-family names and includes `default` automatically. Reopening must
supply the same family set; order does not matter. Names map to stable raw table
IDs. `set_error_if_exists` and `create_if_missing` are enforced. These methods
create the native layout described below and can adopt a stopped seed already
encoded in that layout. Opening an existing database does not require
`create_if_missing`. Supply the complete user-family set to `open_cf`.
Plain RocksDB and earlier Mako layouts are unsupported.

For distributed deployments, `DB::open_config(MakoConfig)` starts and owns one
shard using the existing runtime configuration. Raw governed or static tables
become named column families, including a required `default` table. Opening
returns once the listener starts, so replicas can be started before a quorum
forms. `ready()` reports recovered coordinator authority on this handle;
`wait_ready(Duration)` waits with a deadline. Followers stay open and replicate
while not ready to coordinate transactions. Single-node `open` waits for readiness. Configure
all shard peers, the same schema and worker count on every shard, and local
persistence or Raft with `sync_writes: true`. A standalone local node opened
with `open_config` has the same per-write choice as `open`. Data migration,
managed nodes and independent shards retain synchronous writes. This API
rejects warehouse tables and the runtime's origin-local `replicated` table kind. The
`replication` node setting still enables the normal Raft log. Point operations
and scans use the transaction's captured migration routing epoch.

The [compiled example](../crates/mako-rocksdb/examples/rocksdb_transactions.rs)
shows transactions and batches across column families. In the build container:

```sh
cargo run --locked --manifest-path crates/Cargo.toml -p mako-rocksdb \
  --features rocksdb-engine --example rocksdb_transactions -- /tmp/mako-api
```

Use the normal native build environment and `--features masstree-engine` to add
`--masstree` to the example's arguments. The same directory can be reopened with
that flag enabled or disabled.

### Native RocksDB directories and adoption

Each data column family, including `default`, uses the `mako.Hlc128BE.v1`
timestamp comparator. Pass the unprefixed user key and a separate 16-byte
timestamp to RocksDB. Keys sort in byte order. For each key the newest HLC
comes first. Each version has one entry. All integers use big-endian encoding.

| Field | Encoding |
| --- | --- |
| RocksDB timestamp | Physical microseconds (8 bytes), logical counter (4), origin (4) |
| Value bytes 0..16 | Original HLC, returned together with the payload by a point read |
| Value bytes 16..20 | Independent 4-byte transaction term |
| Value bytes 20..28 | Positive 8-byte conflict generation, incremented on every write |
| Value byte 28 | 0 for a deletion, 1 for a live value |
| Remaining bytes | User bytes for a live value, possibly empty. A deletion has no payload. |

The HLC orders commits for one key. A different term cannot break a tie.
The plain `__mako_internal_v2` family holds the catalog, counts, clock floor,
protocol records and applied-log position. One native `WriteBatch` publishes
rows and metadata across families. Snapshots and checkpoints cover every
family. Runtime features such as migration can create internal table families.
The public API exposes its configured application families.

An unmanaged seed must have the expected family set and comparator, with one
live generation-1 entry at zero HLC and term zero for each key. Write each
seed key once. RocksDB can hide earlier writes to an identical key and
timestamp. The previous writer must remain stopped throughout adoption.
Mako checks each exposed version and initializes counts and an initial-state
digest. Startup work is proportional to the seed size. Mako rejects an
active writer, incompatible comparator, reserved metadata family, malformed
row, key above 1 MiB or value above 16 MiB with an explicit error. There is
no in-place conversion of plain RocksDB files.

Adoption persists its identity before moving the directory or writing metadata.
No transactions run before publication. A process crash during the move,
metadata scan or publication can resume with the same schema. Missing metadata
on an established Mako database is corruption, never permission to adopt it again.
Failed preflight leaves the original database retryable with corrected options.
The creation marker and the database format both record the row comparator.
After a stop, reopen with the same journal location, server number, tables,
durability, placements and first voters. Only a lone founder may change its
addresses during creation. It keeps its random group ID across retries.
A shared database group records its ID and every member's database ID in
`GROUP.creating` before creating its members. Keep the whole directory
together, including creation records. Startup seals the journal binding
before an address change, an election or service. Keep the sealed record
with the data on every backup. A missing or substituted journal is an error.

You can change the local history window and snapshot age when resuming
creation. They take effect after the journal is ready. The collector starts
after the server has opened its listeners. Live history changes and the
first cutoff are ordinary log entries. They survive a restart and follow
the data to a new replica.

If a paged import stops, resume with the complete original source. Mako
keeps the partial copy out of service and skips cleanup until the import
finishes. A new learner must start empty even when compaction has removed
the last deleted row from an earlier database. This applies to both the
working tables and their backing store. A preloaded row or a timestamped
delete in either prevents the join before Mako binds the stores to the group.

Checkpoint installation still replaces whole generations. The public native
path is a relative symlink to the selected generation in a sibling control
directory. Adoption renames the original directory into it on the same
filesystem, preserving its user records. For `DB::open_cf` at `/data/orders`:

```text
/data/orders -> orders.mako/generation-0
/data/orders.mako/
  CURRENT                Mako generation selector
  LOCK                   Mako database lease
  ADOPTING               pending creation record, renamed to CREATED on success
  CREATED                sealed record identifying the original journal
  generation-0/          native CURRENT, MANIFEST, SST and WAL files
  install-<index>-<term>/ installed native checkpoint, when needed
  node/.log.allocating   founder ID while publishing the first journal
  node/log/              shared local or replicated journal
```

Publication switches the selector and link; recovery repairs an interrupted
link update. Native handles open the resolved generation. Mako keeps old
files until their snapshot leases end. In explicit node configurations,
`engine.directory` is the public data path, its sibling `.mako` directory
controls generations, and the configured persistence/replication directory
continues to locate the journal.

Use the Mako API to read a database. An offline native reader needs the
matching timestamp comparator, read timestamp and row decoder. Mutations must
go through Mako. Keep the selected generation, control state and journal together
when backing up. The public symlink alone is insufficient. With Masstree,
native readers see the materialized prefix. Runtime `flush()` or checkpointing
drains the committed gap. Recovery uses the journal after interrupted shutdown.

**Stop the original before starting a restored copy.** Keep it stopped and
disable automatic restarts. A full restore retains the database, group and
server IDs. The lock on one directory cannot protect another copy. Two copies
of a sole voter could each acknowledge conflicting writes.

When bootstrapping several voters together from existing rows, give each voter
the same stopped timestamped seed or a RocksDB checkpoint of that seed before
starting the group. Each server creates its own journal and private database ID.
The original table identities and contents must agree across voters. Pairing
a database with another database's journal is rejected. For a running group,
[add a learner](#add-a-server-to-a-running-database) with an empty directory.
Its first snapshot supplies the original row hash and all retained versions. For
multiple shards, initial rows must belong to the configured shard; bootstrap
rejects populated families owned by another shard. Adopted rows can later move
through transactional migration.

This file layout preserves Mako's OCC+2PC semantics. Distributed timestamps,
ownership and recovery records remain Mako metadata. Managed data uses
`STORDB04` for the synchronous-capable journal policy and `STORDBA4` for the
separate asynchronous runtime configuration, even before the first entry
applies. Existing `STORDB04` databases with the `sync` journal policy open in
place. The per-write option leaves both markers intact. Both drivers use
`mako-rocks-log/1` with a
`raft-host/4` header. Raft peer envelopes use version 9. Older databases,
checkpoints and recovery descriptors are refused without conversion.
All replicas must agree on the version and on the separate durability flag. See the [implementation plan](plans/native-rocksdb-layout.md).
The [qualification record](testing/native-rocksdb-layout/README.md) records the
original storage, recovery and engine-free verification results. The
[current-format cleanup](plans/drop-old-mako-formats.md) retires its old-format
conversion work.

### Supported operations and options

| API | Behavior |
| --- | --- |
| DB `get`, `get_opt`, `get_cf`, `get_cf_opt` | Certify current values without saving a result. Snapshot options select historical access. |
| DB `put`, `delete`, and their `_cf` / `_opt` variants | Commit through the distributed transaction log. Deleting an absent key succeeds. |
| `transaction`, `transaction_opt` | A transaction starts on its first operation. The consuming `commit` saves a decision even if the transaction only read. |
| Transaction `get`, `get_cf`, read-option variants, `get_for_update`, `get_for_update_cf` | Reads include staged writes. Both exclusive settings record OCC dependencies; write locks are acquired at prepare. |
| Transaction `put`, `put_cf`, `delete`, `delete_cf` | Stage work until commit. An operation error poisons the attempt even if the application ignores it. |
| `rollback` and Drop | Abort staged work. Successful explicit rollback allows reuse as a new attempt. Uncertain cleanup stays fenced. |
| `multi_get` on DB or transaction | Preserve order, duplicates and missing values. DB certifies the entire batch at one read time and repeats it as a unit. A failure applies to every key. Transaction reads join the enclosing transaction. |
| `WriteBatch`, `write`, `write_opt` | Ordered puts and deletes commit atomically across families and shards. A foreign handle or invalid batch rejects the batch. |
| `iterator`, `iterator_opt`, `iterator_cf`, `iterator_cf_opt` | Bytewise Start, End and From seek modes, forward or reverse. ReadOptions provide inclusive lower and exclusive upper bounds. |
| `snapshot`, `SnapshotWithThreadMode`, `Snapshot` | Read-only HLC snapshots with gets, CF reads, multi-gets and iterators. Each touched shard must admit the selected timestamp. |
| `snapshot_at`, `history_status` | Select a retained HLC or inspect the current cutoff and its limits. |
| `set_history_window`, `set_max_snapshot_age_seconds` | Set startup values on `Options` or change them live on the leader's `DB`. Use `DB::set_history` to change both together. |
| `ReadOptions::set_snapshot` | Applies a DB-bound snapshot to DB gets and iterators. Using it inside a transaction returns NotSupported. |
| `raw_iterator`, `_opt`, `_cf`, `_cf_opt` on DB or snapshot | Paged traversal with seek, seek-for-prev, next/prev, valid, item/key/value and status. Each page is bounded; a range can exceed the collected iterator limits. |
| `WriteOptions::set_sync` | `false` (default) writes the local journal to the OS. `true` forces this transaction and all earlier writes in that journal to disk before success. Replicated groups and independent shards always force. See [local write durability](#local-write-durability). |
| `WriteOptions::disable_wal` | `false` is accepted; `true` returns NotSupported before work starts. |
| `OptimisticTransactionOptions::set_snapshot` | `false` is accepted; `true` returns NotSupported. |
| `Options::set_max_transactions` | Mako extension for the single-node coordinator stream limit. Distributed configuration uses `workers`. |

Only listed methods and options are supported. There is no pessimistic
`TransactionDB` alias, strongly consistent snapshot, savepoint, merge operator,
zero-copy pinned reads, dynamic column-family creation/deletion, SST import/export, custom
comparator or RocksDB tuning facade. Unsupported methods are absent, and
unsupported values of implemented options return an error. For `transaction_opt`,
that error is reported by the first operation or commit. No C/C++ public
compatibility layer is included.

Collected `iterator*` methods eagerly collect at most 4,096 rows and 32 MiB. Exceeding either limit
returns an Incomplete item, never a successful truncated range. Use narrower
bounds for larger scans. An ordinary DB iterator certifies its read transaction before
returning rows. A transaction iterator leaves final certification to commit;
its buffered rows do not change after later writes in that transaction. Iterators
can themselves yield errors, so collect or handle their `Result` items.
Direct RocksDB keys are limited to 1 MiB and values to 16 MiB. The optional
Masstree engine retains its native 1 KiB key limit and cannot open images with
larger keys. Cloud uses the direct RocksDB engine. Batches are limited
to 10,000 operations and 32 MiB of key/value bytes. A durable participant's
encoded prepare record must fit in 32 MiB, including metadata, so a batch can
fail below the logical byte limit. An explicit transaction also limits cumulative
staged key/value bytes per participant to 32 MiB; rewriting a key consumes that
budget again. Over-budget work fails without committing a partial transaction.

### Embedded database groups

With `mako-rocksdb/rocksdb-engine`, a host can open several independent
RocksDB databases with one LocalLog or one Raft replica. The operator
sets `GroupOptions` on each node. A project can select its application
storage class through Cloud. Only the operator configures journal storage.
Cloud maps authorized projects to an existing database ID, including the
key prefix for a shared database. A dedicated project gets its own ID.
Each ID has its own working image, transaction history and column families.

```rust
use mako_rocksdb::{ApplicationOptions, DatabaseGroup, GroupOptions, HistoryWindow};

let mut node = GroupOptions::new("/var/lib/mako/group-a");
node.create = true; // First bootstrap into an empty directory only.
let mut pooled = ApplicationOptions::new(11);
pooled.history.window = Some(HistoryWindow::Seconds(600));
let dedicated = ApplicationOptions::new(22);
let group = DatabaseGroup::open(node, vec![pooled, dedicated])?;
let db = group.database(22)?;
db.put(b"key", b"value")?;
let (index, term) = group.checkpoint()?;
```

The default keeps both databases and the journal local. With `s3-sim`,
set `dedicated.placement` before opening to tier that image. The trusted
host may independently set `node.journal`. Every voter must use the same
logical catalog. Grouped replicas accept embedded operations on the
leader. Check authority after election and resolve uncertain commits on
the originating database ID. Each transaction or batch uses one database.
A group checkpoint advances the internal recovery boundary for every
member. It does not export a backup.

Each member has its own history window (300 seconds by default), maximum
snapshot age and cutoff. Set startup values in `ApplicationOptions.history`.
To change a running member, call `set_history` on its leader's database
handle. The shared log orders the change for that ID alone. The collector
visits idle members too. A reader or unfinished transaction in one member
can hold back only that member's cutoff. The shared checkpoint records
all members' settings changes and cutoffs at the same log position.

Reopen with `create = false`, the full catalog and the same root. Keep the
root and original journal. Existing standalone opens retain their current
format. See the [group design](architecture/rocksdb-s3.md#embedded-database-groups)
and [offline recovery procedure](operations/s3-simulation.md#repair-an-embedded-database-group).

### Mako Cloud integration

Cloud uses this Rust facade for its RocksDB-owned services and keeps SQLite for control state. Conditional writes use ordinary OCC+2PC without `set_snapshot(true)`. Cloud retries definite aborts and resolves unknown commits by saved identity; an unresolved result prevents further writes. Its read views advertise retained HLC versions without a globally closed or atomic cross-key snapshot.

`DB::property_int_value` forwards native RocksDB health properties through the storage contract. Unknown names return `None`; unsupported backends return an error. Native opening enables fsync, paranoid checks and WAL tracking. Cloud owns both the native image and adjacent Mako recovery directory on one persistent volume.

Physical database backup/restore is retired in Cloud for both RocksDB and SQLite. The facade intentionally has no public RocksDB `Checkpoint` API. Internal Raft snapshots, Masstree materialization checkpoints and SQLite WAL checkpointing remain recovery mechanisms. Development qualification exercises Cloud storage and domain behavior; performance and soak campaigns are separate.

The [compatibility qualification](testing/mako-cloud-compatibility/README.md)
records the paired Cloud/engine tests and proof results. This development gate
runs separately from production performance and soak qualification.

### Read-only snapshots

`db.snapshot()` returns `SnapshotWithThreadMode<'_, OptimisticTransactionDB>`.
Its `get`, `get_cf`, `multi_get`, `multi_get_cf`, iterator and raw-iterator
methods have the corresponding `_opt` variants. `Snapshot` is an alias.
The Mako extension `snapshot.timestamp()` returns the full HLC boundary.
Snapshot construction has the upstream infallible shape; an admission or clock
error is retained and returned by reads and `timestamp()`.

```rust
let snapshot = db.snapshot();
db.put(b"account:alice", b"150")?;
let before = snapshot.get(b"account:alice")?;

let mut read = mako_rocksdb::ReadOptions::default();
read.set_snapshot(&snapshot);
let through_options = db.get_opt(b"account:alice", &read)?;

let mut rows = snapshot.raw_iterator_opt(read);
rows.seek(b"account:");
while let Some((key, value)) = rows.item() {
    println!("{key:?}: {value:?}");
    rows.next();
}
rows.status()?;
```

Each read selects the newest available committed version whose HLC is at or
below the captured boundary. Updates add versions and deletes add tombstones.
Uncommitted private writes are invisible. On a single shard a delayed commit
with an earlier HLC on another key may become visible on a later read.
Iterator rows are buffered once and remain unchanged during traversal.

With several logged shards, the coordinating shard pins the HLC at capture.
Each additional shard pins that same HLC on first use. A shard whose cutoff
has passed it, or that still has an unfinished vote at or below it, returns
`SnapshotTooOld`. A successful registration prevents a late first vote
through that time. A batch cannot return just one side of a transaction.
If a shard is unreachable, all rows in the batch report the connection error.
Scans check every participating range before returning the first page.
After checking the other shards' pins, a replicated coordinator confirms
its leadership with a majority before returning a point read or a complete
scan. Internal pages share that confirmation. A later call to inspect
buffered rows checks again, even if it needs no more data from storage.
Each shard enforces its own snapshot age, measured from the original capture.
If any check fails, discard the entire read and restart with a fresh snapshot.

Historical reads use the same timestamped rows as current reads. A tombstone
hides all previous values at or after its commit HLC until a later put.
Masstree snapshot reads flush pending committed materialization, then read
this same RocksDB history. History survives local/Raft recovery and checkpoints.
An adopted seed supplies the initial version of each key.

Masstree serves current reads from memory. A historical point read or scan
uses its pinned timestamp even if the in-memory head has already changed.
Cleanup first brings the backing store through the entry before the cutoff.
The background worker then reclaims older in-memory versions, including
those on idle rows. On checkpoint replacement the cache starts from the
new image's heads. A key whose delete marker has disappeared stays absent.
Replay at an existing timestamp requires the original value or deletion
and the original epoch. A different payload is corruption.

Snapshot handles do not reserve transaction lanes or migration pins between
reads. Each read obtains normal authority/range protection and releases its
read-only attempt with rollback. Historical requests cannot acquire a 2PC vote
or join writes. `OptimisticTransactionOptions::set_snapshot(true)` remains
unsupported. `ReadOptions` owns its snapshot boundary, so it remains usable
after the snapshot object is dropped, but a different or reopened DB handle
rejects it. A routing generation change invalidates existing handles with
`TryAgain`. Create a new snapshot after a move. Migration transfers only the
current rows. The two shards keep their own cutoffs. On the new owner a read
of the moved range before its final copy completed returns `SnapshotTooOld`,
even for an empty range or with `KeepAll`. Other ranges can still be read at
that time if their history permits it.

Raw iterators retain one checked protocol page at a time, using the same HLC
and routing generation throughout. Short pages can have a continuation.
Forward and reverse continuation exclude the last binary key. Iterators
start invalid until a seek. Always check `status()` after traversal.

#### History retention on RocksDB

The history window defaults to **300 seconds**. Set it to zero to keep the
latest state and the versions still needed by active readers and unfinished
transactions. Use `HistoryWindow::KeepAll` to suspend advances. Increasing the
window preserves more history going forward. The previous cutoff still applies.

A positive window follows the leader's wall clock, including on a single
server. The leader subtracts the window from that clock to choose a cutoff,
subject to open snapshots and unfinished transactions. A jump forward can
expire unpinned history early. So can electing a leader whose clock is ahead.
A jump backward can delay cleanup until the clock catches up. Correcting the
clock cannot restore history below a logged cutoff. Keep server clocks
synchronized if you rely on a particular length of history.

The maximum snapshot age defaults to **600 seconds** from capture. A
monotonic clock measures age, so wall-clock steps do not change it. This limit
prevents a forgotten handle from blocking cleanup indefinitely. It applies
during scans and includes time spent idle. Activity and copies of
`ReadOptions` share the original lifetime. Choose a larger positive value
before a long analysis.
The age limit is independent of the history window, so an open analysis can
retain its chosen boundary for hours even with a short window.

```rust
use mako_rocksdb::{HistoryWindow, Options, DB};

let mut options = Options::default();
options.create_if_missing(true);
options.set_history_window(HistoryWindow::Seconds(300));
options.set_max_snapshot_age_seconds(3 * 3600);
let db = DB::open(&options, "accounts")?;
let current = db.snapshot();
let at = current.timestamp()?;
let view = db.snapshot_at(at)?;
drop(current);
let balance = view.get(b"alice")?;
let status = db.history_status()?;
drop(view);
db.set_history_window(HistoryWindow::Seconds(0))?;
db.set_max_snapshot_age_seconds(600)?;
```

The requested boundary is a full `MakoTimestamp` including origin. A future
timestamp or zero is invalid. Equality with a nonzero cutoff satisfies
that shard's history check. A moved range still requires its final copy
to have completed by that time. Reads below the cutoff and reads through
expired handles return
`ErrorKind::SnapshotTooOld`. A raw iterator becomes invalid and reports the
error from `status()`. A failed page returns no rows. Discard earlier pages
if the traversal reports an error. Capture a new handle after losing leadership.

Set the same startup defaults under the engine in the node configuration.
Use `keep_all` for unlimited history.
The settings apply with and without `masstree: true`. A logged node using
the short `kind: masstree` form starts with the defaults. To customize them
at open, use `kind: rocksdb`, its backing directory and `masstree: true`.

```yaml
engine:
  kind: rocksdb
  directory: ./data/shared-node/data
  history:
    window: 300
    max_snapshot_age_seconds: 600
```

Live changes go to the leader. They override the specified fields in the
startup settings and survive elections, checkpoints and restarts. Each new
leader uses its own startup values for any fields without an override. A
numeric window must fit in the microsecond clock (at most 18446744073709
seconds). The age is a positive whole number of seconds. Shortening
the window takes effect at the next advance. Shortening the age can revoke an
existing handle immediately. An expired handle stays expired.

```sh
mako_admin --format json history status 0 --address 127.0.0.1:7810
mako_admin history set 0 --window 0 --max-snapshot-age-seconds 10800 --address 127.0.0.1:7810
mako_admin history set 0 --window keep_all --address 127.0.0.1:7810
```

Status reports the applied cutoff, the limiting condition (`held_by`), the
oldest open snapshot and its age, the number of handles registered on this
node, and the oldest saved unfinished vote. A status of `caught_up` means
that the cutoff covers the latest known write. Admin timestamps use 32 hex
digits in big-endian order. Replicas report their locally applied cutoff.
Only the leader uses its startup defaults and the logged overrides to choose
the next cutoff.

These settings require a logged RocksDB database, with or without Masstree.
Each shard and each [group member](#embedded-database-groups) can set its own
policy. A transaction's commit timestamp must exceed every participating
shard's cutoff, including shards that only supplied reads.

The leader orders each advance through the log, including on a single server.
The cutoff can wait for existing transactions to release locks and must stay
strictly below unfinished votes. The engine skips redundant proposals when
all row times are covered. Row compaction preserves the newest version at or
before the cutoff and every newer version. If that anchor is a delete, it and
its predecessors can go. The original HLC in the row header survives native
timestamp collapse. The database-wide floor still protects deleted keys from
old writes.

While a learner catches up, promotion can hold the log at the learner's
snapshot so the leader can send the remaining entries. This does not pin
the leader's row history. The learner cannot serve reads. It has an
immutable snapshot and applies the suffix in order, including each cutoff
after the transactions that precede it. Saved unfinished votes and local
installs still protect the versions they need. Only session rules can
retire the result of a completed numbered transaction.

Logical expiry precedes physical reclamation. Each server installs the
compaction thresholds in the background. A local database enforces the
journaled cutoff immediately, but waits for its marker to reach the row
files before discarding older versions. The local checkpoint worker
revisits pending thresholds after publishing the checkpoint. The next
hourly flush also covers cold memtables after a cutoff advance.
RocksDB schedules cold SSTs for periodic compaction after 24 hours.
A delete can require a second pass
after the first collapses its older versions. Native snapshots, retained
files, backups and checkpoints can extend physical file lifetime. The window
does not trim the transaction log or delete retained transaction results.

The [snapshot plan](plans/rocksdb-snapshots.md) and
[qualification record](testing/rocksdb-snapshots/README.md) describe the
original checks. The history policy in `sto-rocksdb` is verified with Verus.
The storage adapter and native compaction contract are exercised by host
and replication tests.

### Larger native values

Both direct RocksDB and optional Masstree accept binary values up to 16 MiB.
Each version occupies one timestamped RocksDB entry, including its 29-byte
row header. The user value limit excludes the header and also applies to
timestamped seeds. Transport, log and checkpoint handling create no chunk keys.

| Boundary | Limit |
| --- | ---: |
| User key / value | 1 MiB direct RocksDB, 1 KiB Masstree / 16 MiB |
| Encoded durable prepare, per participant | 32 MiB including metadata |
| Application RPC / local or replicated log payload | 32 MiB + 64 KiB |
| Raft transport frame | 64 MiB - 64 KiB, below SRPC's frame ceiling |
| Routed scan page | 64 rows, at most 17 MiB + 2 KiB |
| Collected Rust API iterator | 4,096 rows / 32 MiB of keys and values |
| Migration copy page | 1 MiB target, at most 17 MiB + 64 KiB |

Scan and recovery pages stop by bytes as well as row count. A maximum-size row
fits by itself and advances the exclusive cursor; an oversized row or collection
is an error, never a successful end-of-range indication. Runtime scans retain
one lookahead row instead of collecting a row-count-sized batch of large values.
Checkpoint export also bounds bytes before copying native buffers into Rust.

Application RPC ingress and egress, participant dispatch, Raft proposal admission
and Raft ingress each have a 128 MiB payload budget in addition to existing queue
counts. Reservations follow queued work and release on response or rejection.
These are admission budgets, not a bound on the database working image or retained
prepared state. A prepared transaction continues to hold its protection until its
saved decision is resolved. Registry and configuration limits stay at 4 MiB.

Bulk migration operations allow 30 seconds for transfer and durable row I/O;
ordinary control and discovery requests keep their three-second deadline.
A timeout cannot certify completion. Retried work retains its migration identity.
Byte-buffer serialization and the checked sharding codec use bulk copies with
the same encoded bytes and ordering/cursor contracts.

The isolated `protocol_large_values` suite checks the 64 KiB boundary, 1 MiB and
16 MiB values, an exactly full encoded prepare, one-byte overflow and preservation
of the bincode layout. Native API cases separately cover timestamped seed
adoption, both engines, near-32 MiB atomic writes, process-kill recovery, engine
switching, three-replica leader loss and migration with forward/reverse scans.
The maximum-value native fixtures include incompressible binary data. The usual
upper gate remains independent of concrete engines. See the
[implementation plan](plans/large-values.md) for qualification evidence.

### Isolation and uncertain results

All Mako transaction reads, absence observations and ranges participate in OCC
validation after the global write-lock barrier. This differs from plain reads in
RocksDB's optimistic transaction API. It does not provide an MVCC view fixed at
transaction creation. Values read during a transaction become certified only
when commit succeeds. The facade never replays an explicit transaction.

Without a snapshot, a DB point read or `multi_get` returns current committed
data. A successful write has finished installing on every participant before
it returns. A later read sees that write or a later change, including from
another thread or on a new leader. Each owner validates the current versions
and missing keys at the common read time under the transaction locks. It
confirms its original authority with a fresh majority check before release.
A new leader must apply the committed log and recover outstanding work
before admitting reads.

These calls write no log entry and return no transaction ID. If authority
or a reply is lost, the handle discards the buffered answer and retries
within the original ten-second limit. If the local replica cannot serve the
read in time, the call returns `TryAgain`. Read again on the current leader.
The new answer can include intervening writes. A failed plain read adds
nothing to `pending_transactions()`. A demoted server can release its own
read without waiting for another election. If a participant cannot confirm
release, that coordinator stream stays fenced. Other free streams can
serve retries. If none remain, recover the unavailable participant and
reopen the database.

DB is Send + Sync. A transaction is Send and not Sync. Internal threads own
native workers and SRPC listeners, and the handle joins them during cleanup.
Each started transaction reserves one coordinator stream until its terminal
result is received. Exhausting the limit returns Busy rather than waiting while
the same caller may hold another transaction.

Busy reports a conflict or occupied stream. TryAgain reports changed routing or
unavailable authority. For writes and explicit transactions an UnknownCommit
error carries `transaction_id()` when an attempt exists. Save that identity
and call `db.resolve(id)` against its
coordinator. Resolution completes the recorded Commit or Abort at every
participant and never reruns application code. It also works after reopening
the coordinator with the same durable data while the result is retained. If the
transaction never reached the log, resolution makes that final and returns
Abort. A number which this handle has not used yet stays unknown. A lost
commit reply holds its stream until resolution or confirmed retirement.
When resolving a pending commit on this handle, Mako forces the journal
before confirming the result, since the original sync request may have been
lost with the reply. `OldNumber` means the session acknowledged
the number. `SessionExpired` means the database retired the session. Neither
error tells you whether the transaction committed. Never repeat the body on
the strength of either answer.

`pending_transactions()` lists uncertain results and failed Drop cleanup seen by
this DB handle. The list itself is not persistent. Keep returned identities in
the application if they must survive application restart. Resolution refuses a
stream with a live transaction. Preserve an ID before commit with
`tx.transaction_id()` after the first operation, or obtain it from the error.

The retired `mrxdb_rocksdb_compat.h` cache API did not supply these
distributed transaction semantics. The [implementation plan](plans/rust-rocksdb-api.md)
records the completed work. The [qualification record](testing/rust-rocksdb-api-2026-11-25/README.md)
contains the upper, native, sanitizer and build results. The final upper gate
completed in 159 seconds on 32 CPUs, including the facade contract tests.

## Standalone cluster manager

`mako_manager` runs as a separate process. It owns the configured cluster
catalog, shard endpoints, routing publication and durable migration decisions.
Data shard zero is an ordinary data shard. Each application can embed a data
shard using `mako-rocksdb`; `mako_node` remains a process wrapper for that same
runtime. The manager has no user-row database, transaction participant or
Masstree. Its dedicated build requires Rust SRPC and the RocksDB local/Raft log.

```text
                   mako_manager process/group
                   catalog, registry, routes, migration decisions
                          /              \
                  control RPC          control RPC
                       /                  \
           Application + shard 0 <----> Application + shard 1
           Rust RocksDB API             Rust RocksDB API
           Distributed STO              Distributed STO
           RocksDB [+ Masstree]         RocksDB [+ Masstree]
                     direct transaction and row-transfer RPC
```

![Processes at run time: clients reach a data shard, data shards run two-phase commit and row transfer among themselves, and the manager exchanges registry and migration messages with each shard](figures/mako-runtime-processes.svg)

The figure shows one data shard in detail and names the messages on each path.
A transaction is coordinated inside a data shard and reaches the other shards
directly; the manager is not on that path. Shard A exchanges the same messages
with the manager as shard B. Every arrow between Mako programs is SRPC. Redis
clients speak RESP over TCP to the listener that `mako_redis` opens beside the
shard it hosts.

The manager reuses the existing verified migration coordinator. Its host
interface supplies current quorum authority, atomic metadata batches and peer
RPC. Metadata batches are proposed to `raft_host::LocalHost` or
`raft_host::Host` and applied by the manager's own state machine. Both hosts
store the common journal format in RocksDB. The manager does not use the data
shards' `LocalLog` or `ReplicatedLog`. Ordered replay reconstructs the metadata
map. Checkpoints retain its
exact applied position, cluster identity and checksum before the host trims the
journal. Revision checks prevent delayed writes from replacing newer actor
state. A successful batch must also have an application receipt at its own log
position. An uncertain result fences the actor until authoritative recovery.

Data shards retain the verified migration participant, transaction journals,
range guards and ownership generations. The manager directs transfer operations;
rows travel between data shards. Before an administrative migration reports
completion, both participants acknowledge completion and every Active or Draining
shard acknowledges the published routing snapshot. Normal transactions use cached routing and direct
OCC+2PC RPC; their coordinator is the initiating data shard. They do not ask the
manager for each operation or decision.

Established shards can continue transactions on valid ownership while the
manager is unavailable. New discovery and control changes wait for manager
availability. Frozen ranges and prepared transactions retain their protection.
A manager leader must confirm fresh quorum authority before serving metadata or
advancing control state. Losing quorum cannot authorize an Abort of a saved
Commit. The new leader restores and resumes the recorded migration.

### Starting the manager and an embedded shard

A minimal manager configuration for one data shard is:

```json
{
  "cluster": "example",
  "listen": "127.0.0.1:7000",
  "directory": "/var/lib/mako/manager",
  "create": true,
  "manifest": {
    "nodes": 1,
    "workers": 2,
    "tables": [{"id": 1, "name": "default", "kind": "governed", "warehouse": false, "initial_owner": 0}],
    "peers": {"0": "127.0.0.1:7100"}
  }
}
```

Start it with `mako_manager --config manager.json`. On restart set `create` to
false. The process prints `MAKO_MANAGER_LISTEN` after binding and
`MAKO_MANAGER_READY` after recovering authority. It handles SIGINT/SIGTERM and
supports `--exit-on-stdin-close` for a supervising launcher.
Replicated followers remain listening on standby without a readiness deadline;
only the authoritative leader announces READY. Use `mako_admin status` for
current health. A manager that loses its voting majority can retain the local
leader role while its readiness check fails. `contact_age_ms` and `stalled`
report how long it has lacked contact and why it cannot make progress.

```rust,ignore
use mako_rocksdb::{DB, ManagerConnection, Options};
let mut options = Options::default();
options.create_if_missing(true);
let db = DB::open_shard(
    &options, "/var/lib/mako/shard-0", 0, "127.0.0.1:7100".into(),
    ManagerConnection {
        cluster: "example".into(),
        endpoints: vec!["127.0.0.1:7000".into()],
    },
)?;
// Start all configured shards before waiting for cluster readiness.
db.wait_ready(std::time::Duration::from_secs(30))?;
db.put(b"key", b"value")?;
```

`open_shard` adopts supported timestamped seeds as well as creating a new
database. The manager supplies column families, topology and the common worker
stream count. `Options::max_transactions` continues to configure standalone
`open`/`open_cf`; managed shards use the manifest's worker count. The application
owns its shard's background workers, RPC listener and storage lifetime.
`DB::open` and `open_cf` retain fixed single-node operation without a manager.
Fixed-topology low-level configurations can also omit management; they have no
migration coordinator, including on shard zero.

Managed `mako_node` and workload configurations carry
`"manager": {"cluster": "example", "endpoints": ["127.0.0.1:7000"]}`.
Discovery checks the cluster identity, registered listen endpoint, durability
mode and replica group before opening local files. Workload CLI topology mode
accepts `--manager ADDRESS --cluster NAME`. The native example launcher starts
and joins a separate manager automatically and preserves endpoints for restart.

For a replicated manager, run three manager processes with distinct local
`directory` and client `listen` addresses. Generate one random, nonzero 64-bit
group ID for the manager quorum and use it on all three servers. Each
configuration adds
`replication: {group, id, listen, peers: [{id, address}, ...]}`. Managers do not
use the transaction `endpoint` that data shards list for each peer. Here `listen`
and peer addresses are Raft endpoints. Cluster name and manifest must match
across replicas; clients list all manager service endpoints. Manager replication
is independent of data-shard replication.

The bootstrap manifest fixes the catalog, warehouse geometry, worker count and
initial identities. Keep that manifest unchanged on restart. Logical membership
subsequently changes through the durable registry described below. Each shard's
replica group can change through the live replica controls below. Automatic
balancing remains separate work. Managers use the same trusted-network assumption as the data
RPC services; administration does not provide tenant authentication.
Existing shard-zero migration-control journals are not automatically converted
into a new manager authority. Use a fresh managed deployment; old format
compatibility remains outside the development contract.

### Administration and test boundaries

`mako_admin begin|poll|abort` uses the manager address and requires
`--cluster NAME`. Intent client/sequence IDs remain stable across retries.
`mako_admin checkpoint ADDRESS OWNER` continues to target a data shard.

Coordinator and participant proofs remain in the sharding component and run
without concrete engines. Manager host/checkpoint contracts are covered by
separate tests. Real process cases cover manager outage, native RocksDB adoption,
local and Raft manager recovery, stale-leader fencing, and migration Commit
recovery after loss of manager or data-shard leaders. No performance gate is
added to compilation or everyday protocol checks.
The [qualification record](testing/standalone-manager/README.md) lists the
147 native cases, proof results, process failures and build isolation checks.

## Dynamic shard registry

The manager can register, activate, drain and remove logical shards while other
shards and embedded RocksDB API instances keep running. The registry is separate
from the immutable bootstrap catalog. Adding shard 1 to a deployment bootstrapped
with `nodes: 1` does not change table IDs, log IDs or warehouse counts. Existing
ranges move through the normal migration protocol. No application restart or
replacement of the manager's bootstrap JSON is required.

| Phase | New local coordinators | New participant work | Placement |
|---|---|---|---|
| Joining, 0 | Closed | Closed | Start/recover the registered host, then activate |
| Active, 1 | Open | Open | May send or receive ranges |
| Draining, 2 | Closed | Open | May send remaining ranges to an Active shard |
| Removing, 3 | Closed | Closed | Wait for retained transaction obligations |
| Removed, 4 | Closed | Closed | Keep identity and durable history as a tombstone |

Drain is irreversible. Transactions already admitted keep their protections and
may finish. A transaction from a draining coordinator that tries to enlist a new
remote participant can be rejected and must abort safely. An Active coordinator
can still use a Draining shard as a participant. The gateway's single-key API
forwards coordination to the key's owner, so requests to that owner pause while
it drains; embedded distributed transactions can coordinate on another Active
shard. A gateway can still proxy requests for another owner.

`Remove` requires zero governed range ownership and no active migration. It first
persists Removing and closes admission at the target. The manager then requires
an epoch-drain certificate, no unresolved participant prepares, and completion
of saved coordinator decisions at every enrolled participant. A pending prepared
transaction retains its locks and cannot be discarded to finish removal. An
unavailable participant or quarantined transaction keeps removal pending. Other
pending removals are reconciled in turn. A Joining shard that never activated
can be cancelled with `Remove` without contacting its host.

Removed means excluded from placement and new transactions. It does not erase
files or transaction receipts. Retain the durable rows/log and a recovery endpoint
for historical coordinator outcomes and application retries. A removed shard can
reopen in this recovery-only role. Completed retirement certifies that its
participant obligations have finished, so later coordinator reconciliation can
skip that retired participant. Retiring a coordinator does not replace a saved
Commit with Abort.

### Registering a shard

Read the current registry with:

```sh
mako_admin registry 127.0.0.1:7000 --cluster example
```

Write an operation to a JSON file, for example `add.json`:

```json
{
  "client": 900,
  "sequence": 1,
  "expected_version": 0,
  "action": {"Add": {"id": 1, "endpoint": "127.0.0.1:7101", "replicas": null}}
}
```

Submit it with:

```sh
mako_admin membership 127.0.0.1:7000 add.json --cluster example
```

The reply contains the exact request, resulting version and `complete` flag.
Preserve the whole request file across lost replies and retries. Reusing the
client/sequence pair with different content is rejected. A new operation must
use the registry's current version; a stale version cannot replace newer state.
The Rust equivalents are `manager::Connection::registry()` and
`Connection::change(&Change)`.

Start `mako_node`, or call `DB::open_shard` with owner 1, its registered listener
and the existing manager connection. The host discovers schema and peers before
opening files. Wait for storage readiness, then send a new request with
`"action": {"Activate": 1}` and the current version. Activation probes the
recovered host and fails if it is unavailable or not ready. For a replicated
shard, `Add.replicas` is
`{"group": 8236140975632508417, "endpoints": ["10.0.0.1:7101", "10.0.0.2:7101", "10.0.0.3:7101"]}`.
Generate a random group ID for each shard and use the same one in the settings
of its servers. `mako_admin shard add` generates one if you give replicas alone.
Start its configured Raft group through `DB::open_config` or `mako_node`.
Activation finds its current leader.

If the shard starts with a single voter, that server generates its group ID
when it creates the journal. Before serving transactions it publishes this ID
to the manager. The registry version advances once, `replicas.group` reports
the journal ID and `founder_label` records the original setting for restarts.
Use the journal ID for learners. A restart cannot replace that ID or release
any reserved endpoint.

Use the existing `mako_admin begin|poll|abort` commands to move chosen ranges.
`{"Drain": 0}` closes new coordination on shard zero. Migrate all its governed
ranges away, then submit `{"Remove": 0}`. Repeat that same removal request until
`complete` is true. Manager restart or leader failover resumes pending operations
and retains receipts in the common local/Raft journal and checkpoint.

### Runtime and verification boundaries

Registry snapshots are versioned and immutable. Existing transactions retain
their enrolled participants and recovery endpoints; new transactions and gateway
forwarding use the current registry. Hosts poll for updates and the manager also
notifies the affected shard. Publication may lag; stale discovery produces a
retry instead of granting ownership. Equal-version conflicts, identity changes
and lifecycle regressions are rejected.

A new data-leader term must complete a fresh manager read before admitting new
transactions. A delayed publication cannot satisfy that check. Established data
leaders can continue using valid ownership during a manager outage. Removal
requires a direct admission-close and completion acknowledgement from the target,
so an offline shard cannot be declared removed using cached readiness.

The identity domain has 256 IDs and the receiver has 256 participant stream
slots. The lifetime allocation bound is `(highest allocated ID + 1) * workers <= 256`.
For example, four workers allow IDs 0 through 63 over the cluster's lifetime.
Removing a logical shard leaves a tombstone that reserves its shard ID,
registered data endpoints and group ID. Replacing a server within a live
shard keeps that logical identity. Unallocated IDs need no endpoint or
running process. Increasing this bound requires a receiver contract change.

The schema and warehouse population remain fixed. A newly added shard opens
warehouse tables lazily when ranges arrive. Replicated reference tables remain
an application contract: load their matching data before activation, using native
seed files or the application's loading path. Activation checks runtime readiness,
not application-level equality of reference rows. The registry does not provision
machines, copy arbitrary external files or choose a balancing policy.

The same-source lifecycle decisions in `src/cluster/registry.rs` run in the
engine-free upper gate. Verus checks identity allocation, readiness/admission,
valid migration roles, version ordering and the necessary retirement evidence.
Scenario tests exercise growth, drain and removal. Semantic negative controls
must reject removing owned ranges, ignoring pending participants, admitting new
coordinators while draining, and accepting conflicting equal versions. These
proofs assume the runtime supplies truthful readiness, epoch, journal and
completion evidence. Separate runtime tests exercise those adapters with local
and replicated logs, process failure, real prepared work, and both row engines.
See [the contracts](developer/upper-layer-contracts.md#dynamic-logical-membership)
and [qualification](testing/dynamic-shard-registry/README.md).

## Live replica membership

The manager changes a data shard's replica group independently of logical shard
ownership. Adding, promoting or removing a replica does not move a key range or
create a new transaction participant. Raft retains the same group and logical
owner throughout the change.

Use numeric IPv4 and a decimal port from 1 to 65535 for each advertised
Raft or transaction address. For example, `10.0.0.4:07100` is stored and
compared as `10.0.0.4:7100`. Each active address must be unique across both
roles. Host names, IPv6, multicast, `0.0.0.0`, port zero and inputs over 512
bytes are refused before the address is recorded. The same rules apply to
bootstrap settings, embedded applications and requests through the manager.
Saved membership entries and snapshots must already use the standard spelling.
The host rejects a malformed entry during validation and leaves it intact.

Inspect both the registry version and committed Raft configuration index:

```sh
mako_admin registry 127.0.0.1:7000 --cluster example
mako_admin replicas 127.0.0.1:7000 0 --cluster example
```

Submit a learner request using the reported values:

```json
{
  "client": 90,
  "sequence": 1,
  "expected_version": 12,
  "action": {
    "Replica": {
      "id": 0,
      "expected_index": 35,
      "change": {
        "AddLearner": {
          "id": 4,
          "raft": "10.0.0.4:24004",
          "endpoint": "10.0.0.4:7100"
        }
      }
    }
  }
}
```

```sh
mako_admin membership 127.0.0.1:7000 learner.json --cluster example
```

The manager persists the request and reserves the data endpoint before asking
Raft to admit the learner. Repeat the exact request until `complete` is true.
Then start the new `mako_node`, or open its embedded shard library, with the same
owner, manager, schema, group and durability policy. Give it the new replica ID,
its own Raft and data listeners, and fresh data/log directories. `replication.peers`
lists voter seeds and excludes the new ID. A joining process listens before
it becomes ready to serve transactions. Startup checks the reserved ID and
advertised addresses before opening local files. A new learner whose seed
list makes itself a bootstrap voter is rejected.

A listener may bind all interfaces if peers have a separate address to dial.
For the learner above, set `replication.listen` to `0.0.0.0:24004`,
`replication.address` to `10.0.0.4:24004` and the node's `listen` to
`10.0.0.4:7100`. The first image must name the advertised pair. An initial
voter gets its advertised addresses from its own entry in `replication.peers`.

The leader sends a snapshot that includes the learner's committed addition
and both addresses. It takes a new checkpoint if the last one is too old.
The learner installs the image and replays the retained suffix. If compaction overtakes the learner, the
leader sends a newer image. A partial transfer earns no replication credit.

Issue a new nonce with current versions and `"change": {"Promote": 4}`, or use
the CLI to observe the current versions and submit the promotion.

```sh
export MAKO_CLUSTER=example MAKO_ENDPOINTS=127.0.0.1:7000
mako_admin replica list 0
mako_admin replica promote 0 4 --request-id 90:2 --timeout-ms 60000
mako_admin request show 90:2
```

Promotion waits by default. The old voters commit the change. The command
finishes only after a majority of the **new** voters knows it committed
and has the entries already sent before the switch. This includes any
writes sent in the same batch as the promotion. Later writes do not move
the confirmation target.
The CLI prints the learner's gap on standard error, then reports how many
voters confirmed and which log index they must reach. The completed receipt
has `promotion: Confirmed`, `quorum.confirmed` out of `quorum.voters` and the
required index in `quorum.through`. Use `replica list 0` to see the current
leader's `membership_confirmed` count and `membership_confirmation_index`.
A new leader gathers its own confirmations after an election.

Once the manager accepts a request, a deadline with a pending receipt gives
exit 6. Ctrl-C stops the wait. The manager keeps retrying across restarts.
Use `request wait 90:2` or resubmit the same request ID and contents.

While the receipt says `Waiting`, you can withdraw the intent. Give the
withdrawal a new ID and name the original promotion.

```sh
mako_admin replica withdraw 0 90:2 --request-id 90:3
mako_admin request show 90:2
```

A successful withdrawal leaves the learner in place. The original receipt
says `Withdrawn`, and waiting on it returns exit 4. You can now submit another
change on that shard. The manager refuses withdrawal during dispatch, after
proposal, or when the outcome is uncertain. Inspect the original request
after a lost reply. A new leader can commit a promotion already saved in
its log even if the learner is now offline, far behind or installing a
snapshot. The readiness check governs new proposals only.

Pending operations serialize changes on one shard. Other shards continue.
Nonce reuse with changed contents, stale versions, retired IDs, addresses
still in use and removal of the last voter are rejected. The manager compares
the normalized request on retry. Use separate add and promote
steps when increasing replication. `"change": {"Remove": 2}` removes replica ID 2.

### Moving through two voters

Two voters need both servers to elect, commit writes and change membership.
A disk stall of **about three seconds** can cost the leader its role with the
default election timeout. Followers randomize the election delay from three
to just under six seconds, so three seconds is a risk threshold.
**Three voters are the first group size that survives one failure.** Wait
for the 2-to-3 promotion to finish before stopping a server. For example,
the second voter may have saved the promotion and the next write together
while still using the old voter list. If the leader stops, the new voter
needs that write to win the second voter's vote. Seeing three names in the
leader's voter list alone does not establish that the two survivors can elect.

If one of two voters is lost, preserve the survivor's data and journal.
Restore connectivity or bring the missing voter back with its original
identity and intact durable state. Wait for quorum and replication to recover,
then add and promote a third server. The survivor cannot vote out its partner
or promote a replacement by itself. There is no force-remove operation.
If the other voter cannot be recovered, fence the old group, preserve its
files and restore a verified consistent backup into a separate group. Resolve
any uncertain transactions and account for writes after the backup before
redirecting clients. Never bootstrap a new group over the survivor's log.

### Promotion limits and status

The leader checks all of the following together when admitting a promotion.

- The learner confirmed a usable prefix in the current term. The leader
  measures the age from the start of that RPC, including transmission and
  reply handling. It must be less than one election timeout. A new leader
  needs its own confirmation.
- The learner needs no snapshot and is not installing one, whatever the gap.
  Entries that a checkpoint in progress will compact count as compacted. A
  learner confirms no entries while it installs a snapshot, so this also holds
  for a leader elected during the installation.
- The gap from `matched` to the leader's `last` index, including uncommitted
  entries, is at most `max_entries` (default **5,000**).
- The payloads in that gap total at most `max_bytes` (default **2 MiB**,
  2,097,152 bytes). Data commands count their encoded payload, membership
  changes count the encoded descriptor and no-ops count zero bytes.

Both limits are inclusive. Setting either to zero requires the exact tip
even for empty entries. Freshness still applies. The new voter copies the
remaining entries as a voter. Growing one voter to two requires both voters
for the next commit, so writes can pause while the new voter catches up.
A voter or learner that is behind receives up to 4,096 entries or 4 MiB per
replication RPC, or one larger entry. After two failed multi-entry attempts
the leader halves the batch for that peer, down to one entry. Successful
data replies grow it again. Each leader shares a 64 MiB allowance across
data sends and snapshot chunks to voters and learners. Heartbeats can still
go out when that allowance is full. A replica's local command limit applies
to its own proposals. Peers can receive entries up to the protocol limit.
The defaults keep the pause typically below 100 ms on the machine they were
measured on. Higher limits promote sooner and can pause writes longer. Lower
them on slower disks if the pause matters. A peer can still fail just after
replying.

`replica list OWNER` reports `promotion` and one `learner_status` record per
learner on the leader. Inspect `entries_behind`, `bytes_behind`, `offline`,
`snapshot_required`, `installing_snapshot` and `ready`. Offline means there
is no recent qualifying response. A snapshot in flight can overlap this
state. The byte count is a lower bound if the missing prefix was already
compacted before the leader started tracking it. Promotion waits for that
snapshot to finish. A checkpoint that would discard entries still needed by
a pending promotion returns `Busy`. Retry after the learner catches up to the
cut or the change commits. During a bounded promotion wait, automatic cuts
also give an online learner time to copy the retained suffix. This wait ends
on loss of contact or at the request deadline. If the learner restarts empty
and needs a newer admission snapshot, the leader can make that snapshot
even while the promotion is pending. The cut must cover the current committed
membership. The learner still has to confirm installation.

Set the limits under each replica's existing `replication` section. For
example, to permit at most 500 entries and 1 MiB, use the following fields.

```yaml
replication:
  promotion:
    max_entries: 500
    max_bytes: 1048576
```

The active leader applies its local settings. Update every replica so a
leadership change keeps the same policy. After editing the startup file,
send SIGHUP to each replicated `mako_node`, `mako_manager`, `mako_transactions`,
`mako_redis` or `mako_bench` process to reload the two limits. Group and
replica IDs must still match. Other startup options stay unchanged. A
benchmark Raft fragment supplied with `-F` accepts the same `promotion`
mapping at the top level. MongoDB's fixed groups accept
`makoRaftPromotionMaxEntries` and `makoRaftPromotionMaxBytes` through
`--setParameter` and `setParameter`. Manager and MongoDB groups retain
their fixed voter lists.

### Replica identity and recovery

The lifetime limit is **256 server IDs per Raft group**, counting active
and removed IDs. Admission checks the limit when adding a server. After the
manager confirms a committed removal it drops the departed address from the
directory and selects a surviving voter if the default changed. Once the
old server is stopped, a new ID can use its addresses. Old addresses have
no separate lifetime quota. Exact request receipts and saved 2PC descriptors
keep their original contents. Recovery also consults the current directory
for replicas of the same logical owner.

For a replicated gateway, call `GatewayClient::set_replicas(owner, replicas)`
with the group ID and at least one reachable transaction address. A member
can point the client to a leader added after the client was configured. Even
a follower can supply its current voter and learner addresses and its last
known leader. The client checks the owner and group, tries the suggested
leader first and asks the candidate for a fresh quorum in the observed term.
It remembers the confirmed directory for future calls. If every seed is
offline and the client has learned no other addresses, supply a reachable
member.

One operation probes at most 256 distinct addresses. Discovery, session
setup and the request share the caller's deadline. Failure to confirm a
leader returns a routing error. Discovery never sends the transaction body
to another server on its own. Ordinary transactions need no manager round trip.

Bootstrap membership is created atomically with the common RocksDB log identity.
Configuration changes use that replicated log. Snapshots and offline engine
conversion retain membership at their exact committed cut. Restart uses durable
membership even when the seed file names only removed voters. A later learner
can join after every original voter has left, using a snapshot and log replay.
A new learner always starts with empty directories, including in a group that
adopted native RocksDB rows. Its first snapshot carries the original rows and
their identity. A learner with rows of its own is refused.

If a managed shard has one server and a membership change is pending, reopen
that server at its saved addresses. A move returns `Busy` until the manager
resolves the request against the saved membership index. Check the resulting
membership before retrying the move.

Every entry in `replication.peers` needs `id`, `address` for Raft and `endpoint`
for transactions. All three are saved at creation. A managed shard refuses to be
created without the registered endpoints, because no later learner could then be
promoted.

These commands target data-shard groups. Manager replication has its own group
and service endpoint configuration. The manager does not provision machines or
choose replicas automatically. Admin and Raft traffic use the existing trusted
network assumption.

Upper-layer Verus checks that reconfiguration admission requires a participating
shard, no pending operation and the expected configuration index. Completion
requires a newer committed configuration matching the intended change. Semantic
negative controls reject stale-index admission and false completion. Separate
Raft proofs cover dynamic consensus safety under the documented host and
transport contracts. Host tests exercise the adapters. See
[host details](dev/raft_live_membership.md) and the
[integration plan](plans/live-replica-membership.md).


## Sharding and migration

Routing uses immutable snapshots. An admitted transaction retains its snapshot
and epoch pin through execution and terminal cleanup. Ownership generations
prevent an old grant from becoming valid merely because a range later returns
to the same owner number.

Range migration stages and pre-copies destination data while the source serves.
It then publishes Frozen metadata and reserves the source range through the
transactional range-lock interface, waiting for earlier pins to drain. After
joining the copy worker and fencing its generation, it reconciles
complete ordered scans, including destination-only deletions. Explicit EOF
certifies coverage. The old source is retired before the new ownership snapshot
is published, and both participants must finish before reporting completion.

Prepared transactions retain their migration pins across client disconnects and
listener closure. Migration must wait for their authoritative decision and
physical completion. It must not interpret a missing client or an expired RPC
as permission to drain them.

Migration uses the selected data engine and transaction log. Durable mode
requires `sync_writes: true`; Masstree and direct RocksDB work with LocalLog or
ReplicatedLog, including transfers between adapters. Replicas within one
Raft group may choose different adapters over the common RocksDB format. Volatile fixtures still use MemoryLog and have
no restart guarantee.

The migration coordinator journal belongs to the separate manager log.
Participant journals remain in a reserved internal table in each data engine,
using the same OCC + 2PC log as user rows. Data checkpoints include participant
control state; manager checkpoints separately retain routing and decisions. Application schemas and
ordinary data requests cannot access this namespace. Checkpoint identity binds
the migration format; enabling migration on an existing fixed-placement
directory requires a separate migration of authority. Toggling the data engine
does not enable migration.

Startup and leader changes restore retained transaction locks and epoch pins
before opening ordinary admission. Recovered prepares can resolve only their
saved decisions; they cannot execute fresh operations using recovery admission.
The migration actor rebuilds new range guards after publishing recovered Frozen
state. No pre-crash guard or epoch number proves that work has drained. Recovery settles
old internal row operations before examining migration journals, then resumes
the coordinator's saved phase and any required copy or cleanup. A saved Commit
is never changed to Abort. Temporary peer recovery failures are retried.

Control handles and row callbacks retain the admitting log term. Metadata
reads and source scans confirm quorum authority; writes bind the log proposal
itself to the captured term. Replica-group discovery finds the current owner
leader. Unknown physical outcomes fence or stop the process until recovery.
The older `MAKO_SHARD_METADATA_DIR` inspection path is separate and cannot be
combined with application-log-backed recovery.

The [migration chapter](architecture/sharding-migration.md) gives the protocol
proofs. Actual engine effects, serialization, filesystem durability, the Rust
runtime authority scopes and RPC delivery remain adapter obligations. Crash
qualification and release evidence are tracked in the
[optional-Masstree plan](plans/rocksdb-optional-masstree.md).

### Transactional range guards

Sharding calls `RangeLocks::acquire(plan)` after publishing the source's Frozen
or destination's Stage admission. The returned guard is initially pending.
`drained()` polls for earlier admitted work; `enter()` returns an affine scope
only after drainage. The scope authorizes physical callbacks for that shard and
the exact logical half-open range. Raw keys use their bytes as coordinates;
warehouse tables use the warehouse coordinate for all physical row aliases.

The shared implementation lives in `sto_core::protocol::range_lock` and is reexported
by `mako-storage-api`. The runtime owns one domain per Store and checks normal
point/range access against its reservations. It uses the same admission pins as
transaction execution, prepared intents and uncertain-work quarantine. Both
Masstree and RocksDB use this implementation; the index does not implement a
second migration protocol.

The first implementation drains every earlier admission pin in that shard,
including unrelated work. New accesses outside the reserved range continue.
Final copy retries while the destination guard drains; it does not turn an
ordinary wait into a migration abort. Cancellation, shutdown and authority
changes still interrupt that wait.
Precise overlap-based draining is a future optimization, not a current promise.
The guard excludes ordinary access, including absent keys and future inserts;
migration row effects still take the normal OCC write locks and journal their
decisions. An unguarded source precopy scan remains advisory and cannot certify
final transfer completeness.

Canonical plan identity includes generation, source/destination, bounds, nonce
and old ownership grants. Reuse with another identity is rejected. Completed
identities remain recorded to reject delayed reacquisition. Recovery increments
the guard incarnation, invalidating old handles even when a migration generation
is reused during reconstruction. Reset requires closed admission and settled
physical effects. Outstanding I/O scopes prevent reset or release.

Neither dropping a guard nor losing a callback releases the reservation.
`finish()` is explicit and follows the terminal ownership publication and any
required cleanup. On Commit, old-owner admission remains non-serving after
release; stale routing grants cannot regain access. Abort may release a pending
guard after restoring the appropriate admission, without releasing any retained
transaction pin. The old epoch callback slots remain in the retained host ABI,
but live migration requires the typed provider. The live peer handshake version
rejects peers using the previous contract; persisted row/journal formats are
unchanged.

The range-lock implementation is ordinary Rust with deterministic and concurrent
contract tests. It is not claimed as a new Verus proof. Existing actor proofs
retain their explicit storage/quiescence assumptions, and the upper gate runs
the engine-free range tests alongside those proofs:

```sh
cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_range_lock
```

See the [revision plan](plans/migration-range-guard.md) and
[qualification record](testing/migration-range-guard/README.md).

## Storage format policy

Mako is under active development and does not preserve compatibility with its
retired formats. The converter, old row mirror, file-only checkpoint reader and
prefixed-key decoder have been removed. The runtime uses native RocksDB column
families for durable data, with optional Masstree materialization and the common
local/Raft transaction journal. Unsupported existing Mako directories are
rejected rather than converted or overwritten.

An unmanaged seed must already use the current timestamped layout. To enable
or disable Masstree, stop the node, change `engine.masstree`, and reopen the
same current-format data and log.
Recovery and migration tests exercise that shared format. The
[cleanup plan](plans/drop-old-mako-formats.md) records the retired code and checks.

## Workers, RPC and ownership

Each participant stream runs on one affine native worker. Only owned requests,
redo and responses cross threads. The participant service creates workers as
streams arrive and retains them for later attempts. It currently bounds the
service to 256 participant workers; gateway streams use a separate ID range.

The RPC poll thread decodes owned bounded messages and dispatches work. It does
not run blocking journal or transaction work. A control worker performs recovery
admission and outcome lookup; participant workers serialize execution, prepare
and completion for their streams. A local transport uses the same service
without a socket round trip.

The deployment assumes trusted configured peers and non-Byzantine components.
Owner, transaction and lease checks detect stale or mismatched messages; they
are not a cryptographic authentication scheme. SRPC timeouts bound the caller's
wait and cancel pending futures, but do not prove that a remote effect stopped.

Rust ownership enforces worker affinity and keeps table and database allocations
alive. A prepared participant belongs to the service, so dropping a client frame
cannot invoke its ordinary abort-on-drop path. If that worker panics, its cleanup
fences the shard before releasing native locks and quarantines the migration pin.
The saved decision remains authoritative; serving resumes only after recovery.

## Clocks and identities

Keep these domains separate:

| Value | Purpose |
| --- | --- |
| Native OCC version and lock bits | Validate physical observations and conflicting writes |
| Distributed timestamp and application term | Common transaction row metadata and replay ordering |
| Transaction ID | Identify one coordinator attempt and deduplicate its records |
| Stream lease and request sequence | Fence retired senders and replay exact execution replies |
| Raft term and index | Identify consensus authority and committed log position |
| Routing version and admission epoch | Fence ownership and determine migration drain |

Every transaction timestamp uses `sto_core::clock::MakoTimestamp`, the existing
16-byte HLC format. Its canonical bytes are big-endian `physical_us: u64`,
`logical: u32`, `origin: u32`; ordering compares those fields in that order.
`CommitTime` pairs that HLC with a separate `u32` application epoch. Its row and
scan encoding is 20 bytes, without native struct padding. Epochs do not change
replay order. The former four-byte timestamp and decimal epoch packing are gone
from the production path.

After the write-lock barrier, the coordinator selects the maximum participant
proposal and binds its origin to the permanent coordinator shard ID plus one.
The process-wide HLC allocator uses Unix microseconds and advances beyond every
observed read dependency. Clock rollback increments the logical counter; logical
overflow carries into physical time. Exhaustion fails without wrapping. Recovery
observes persisted row timestamps and journal descriptors, including prepares
and transactions with no user rows, before admitting new transactions. A shard
ID of `u32::MAX` cannot mint an origin and fails explicitly.

The all-zero HLC is reserved for adopted/bootstrap rows and absent dependencies.
Live transactions require a nonzero origin. RPC envelope version 3, journal
version 2, native row ABI 7 and timestamped RocksDB entries use HLC metadata.
Old Mako timestamp formats and ordinary bytewise RocksDB families are rejected.

An HLC orders commits. On a single shard, late publication may change a
repeated read on another key. The [read-only snapshot API](#read-only-snapshots)
also checks each touched shard for outstanding votes when coordinating a
sharded read. The [history window](#history-retention-on-rocksdb) governs
how long an earlier HLC remains available.

Clock tests cover physical rollback, logical carry, concurrent allocation,
recovery floors and exhaustion. Wire and storage-contract tests exercise all
HLC fields, epochs above nine, tombstones and replay with decreasing epochs.
Native adapter tests cover history retention and checkpoint metadata; a fresh
process recovery test checks the journal-only timestamp floor. OCC+2PC Verus
proofs check protocol decisions under their storage/clock contracts; they do not
prove the wall-clock source or the native timestamp codecs. See the
[HLC qualification](testing/unified-hlc/README.md) for runs and source hashes.

Historical cache timestamp and ABI formats are documented in
[cache timestamp design](reference/cache-timestamp-design.md) and the
[local ABI contract](reference/mako-local-abi-v1.md). Those standalone cache
implementations are retired; their formats are not supported application APIs.

## Manager and cluster administration CLI

`mako_admin` connects to the standalone manager's configured `listen` address
using **SRPC over TCP**. It is a separate command-line program, not an HTTP
client or a library loaded into the daemon. Data-shard health and checkpoint
commands also contact shard listeners. It does not open a live database directory.
The CLI is included in both runtime build profiles; it builds without Masstree.

```sh
mako_admin --endpoint 127.0.0.1:7000 --cluster example status
mako_admin --endpoint 127.0.0.1:7000 --cluster example health --shards
mako_admin --endpoint 127.0.0.1:7000 --cluster example shell
```

Use `--help` at any level, for example `mako_admin replica add-learner --help`.
`--version` prints the client version; `status` includes the daemon version.
The manager address is separate from data-shard and Raft replication addresses.
Repeated `--endpoint` options or a comma-separated list enable manager failover.
The CLI resolves host names in manager connection profiles to IPv4. Addresses
published for servers must already be numeric IPv4.
Retries rotate resolved addresses and use bounded exponential backoff with jitter.
DNS entries and cached connections are limited to 256 per CLI session.
`--timeout-ms` is a total budget per command, including DNS, connection setup,
endpoint retries and `--wait`; its default is 10 seconds. A watch starts a new
budget for each observation. An in-flight call can take up to its remaining
budget to return after Ctrl-C; interrupting a client does not cancel server work.

### Commands

| Command | Purpose |
|---|---|
| `status` | Inspect every configured manager, including followers: authority, term, log positions, revisions, uptime and pending registry requests |
| `metrics` | Inspect local admission, worker liveness, queue occupancy and request counters, including while control work is blocked |
| `health [--shards]` | Require all configured managers to report health and at least one to confirm authority. With `--shards`, check fresh leadership for each participating replica group |
| `check` | Health plus registry validation and routing ownership checks |
| `diagnostics` | Collect status, local metrics, catalog, registry, routing and the first migration-history page; failures produce a partial report and nonzero exit |
| `cluster manifest` / `cluster capabilities` | Show deployment metadata or the supported/unsupported administrative feature set |
| `table list` / `table show NAME_OR_ID` | Inspect catalog entries |
| `route list [--table NAME_OR_ID]` / `route get TABLE KEY_HEX` | Inspect governed ranges or resolve one binary routing coordinate |
| `shard list` / `shard show ID` | Inspect durable membership and lifecycle state |
| `shard add ID ADDRESS [--group GROUP] [--replica ADDRESS…]` | Reserve a new shard identity and endpoints; the shard process is launched separately. With replicas and no `--group`, the reply holds a new random group ID for the settings of its servers |
| `shard activate ID` / `shard drain ID` / `shard remove ID` | Request lifecycle transitions under the existing manager rules |
| `replica list OWNER` | Inspect membership, configuration index, promotion limits and each learner's gap |
| `replica add-learner OWNER ID RAFT_ADDRESS DATA_ADDRESS` | Reserve and add a learner; launch its process with the matching identity/configuration |
| `replica promote OWNER ID` | Wait up to `--timeout-ms` and report the gap, voter confirmations and target index. Ctrl-C stops waiting |
| `replica withdraw OWNER CLIENT:SEQUENCE` | Withdraw a waiting promotion using a fresh `--request-id` |
| `replica remove OWNER ID` | Request removal under the existing voter quorum |
| `migration begin TABLE LO_HEX HI_HEX SOURCE DESTINATION` | Move a half-open range; `inf` is the unbounded upper limit and `''` is the empty lower bound |
| `migration list [--after GENERATION --limit N]` / `migration status CLIENT:SEQUENCE` | Read retained migration state without recording administrative delivery; `next` gives the next page cursor |
| `migration abort CLIENT:SEQUENCE` | Request abort before publication; a committed migration cannot be undone |
| `request list [--pending]` / `request show CLIENT:SEQUENCE` / `request wait CLIENT:SEQUENCE` | Inspect or await a durable registry/membership receipt |
| `request apply FILE` | Submit an exported request without changing its nonce or version checks; also accepts the legacy registry `Change` JSON |
| `history status OWNER [--address ADDRESS]` | Inspect the local cutoff and open reads |
| `history set OWNER [--window SECONDS\|keep_all] [--max-snapshot-age-seconds N] [--address ADDRESS]` | Change at least one setting through the leader |
| `checkpoint manager` / `checkpoint shard OWNER [--address ADDRESS]` | Compact recovery state on the manager or data shard |
| `config show` / `config list` / `config set` / `config use` / `config remove` | Inspect or edit local connection profiles |
| `config validate FILE` | Validate manager startup JSON, catalog and bootstrap topology without binding ports, installing a schema or opening storage |
| `completion bash\|zsh\|fish\|powershell\|elvish` | Generate a shell completion script |
| `shell` | Interactive command completion/history, or a script from redirected stdin |

A follower can be alive and locally healthy while `ready` is false. Its status
counters are local observations. Registry, catalog, routing and migration reads
require the manager's fresh authority check. Health checks all configured
endpoints, so it reports a failed replica even when authoritative commands can
still fail over and succeed. `check` does not scan user rows or prove on-disk
integrity. Raft membership commands currently target data-shard groups; manager
Raft groups retain their configured bootstrap membership.

Migration status reports `outcome: pending` while the plan is still active,
even if its phase already records a commit decision. A terminal outcome and
`--wait` success require the participant cleanup acknowledgments and removal of
the active plan. Inspection does not change the coordinator's delivery record.
Registry receipts report `complete` separately from acceptance of the request.
Range coordinates are hexadecimal bytes; warehouse coordinates use four
big-endian bytes. `route` only describes governed ranges, not the table-specific
placement rules for replicated or static tables.

### Safe administration and retries

Shard and replica mutations require `--request-id CLIENT:SEQUENCE`.
`migration begin` requires the same option; migration status/abort take that ID
positionally. Retain these caller-chosen IDs across retries. `--expected-version`
checks the registry version. Replica changes also accept `--expected-index` for
the Raft configuration index. Omitted checks are observed when constructing the
request; retries never silently rebase them. Reusing an ID for different intent
is rejected. Pending transitions remain visible in receipts.

```sh
export MAKO_CLUSTER=example MAKO_ENDPOINTS=127.0.0.1:7000

# Inspect and save an exact request before submitting it.
mako_admin shard add 2 127.0.0.1:7102 --request-id 501:1 \
  --dry-run --request-out add-2.json --format json
mako_admin request apply add-2.json --wait --timeout-ms 60000

# After launching the new shard with its registered configuration:
mako_admin shard activate 2 --request-id 501:2 --wait
mako_admin migration begin default 80000000 inf 0 2 \
  --request-id 501:3 --request-out move-range.json --wait --timeout-ms 60000
mako_admin migration status 501:3 --format json
```

`--request-out` creates a new file, writes and syncs the exact request before
submission, and refuses to overwrite an existing file. Exported requests bind
the cluster and preserve registry/configuration versions. `--dry-run` performs
inspection and encoding but sends no mutation; it is a preview, not a reservation
or a guarantee that the server will accept the request later. Apply the saved
file after review. The output of `request apply --dry-run` can be inspected too.

A lost mutation reply exits with **5 (uncertain)** unless retrying the identical
request obtains a durable answer. JSON errors retain the exact request when
available. Inspect the request/migration ID or replay the saved file; do not
invent a new ID to resolve uncertainty. A completed abort request is successful,
whereas waiting for a migration that ended aborted exits 4. A wait deadline on
an accepted operation exits 6 and retains its last observed state. Checkpoint
operations can be repeated, but a checkpoint is **not a portable backup** and
does not export RocksDB files or establish an independent restore point.

### Profiles, automation and output

Profile precedence is explicit command options, then environment values, then
the selected JSON profile. Supported variables are `MAKO_ENDPOINTS`,
`MAKO_CLUSTER`, `MAKO_TIMEOUT_MS`, `MAKO_ADMIN_CONFIG` and `MAKO_CONTEXT`.
The default file is `$XDG_CONFIG_HOME/mako/admin.json`, or
`$HOME/.config/mako/admin.json`. An explicitly named missing file is an error,
except when `config set` creates it. Profile files are atomically replaced and
created with mode 0600 on Unix.

```sh
mako_admin config set dev --cluster-name example \
  --server 127.0.0.1:7000,127.0.0.1:7001 --deadline-ms 15000
mako_admin config use dev
mako_admin --context dev --format json diagnostics --output diagnostic.json
mako_admin --context dev --format jsonl status --watch-ms 1000 --count 5
mako_admin --context dev --format csv shard list
mako_admin --context dev -c 'table list' -c 'route get default 61'
mako_admin --context dev --format jsonl -f operations.txt
mako_admin completion bash > mako-admin-completion.bash
```

`-c` may repeat. `-f FILE` or `-f -` reads one command per line with shell-like
quoting and comments; it does not execute shell commands or expand variables.
An explicit per-command `--context` or a different `--config` resets inherited
endpoint/cluster selectors before resolving that command's connection.
Scripts stop on the first failure. `--keep-going` continues but preserves a
nonzero final exit status. Commands are limited to 64 KiB per line, and request
and configuration JSON files to 64 KiB. Scripts may include `help`, `exit`,
`connect CONTEXT` and `format FORMAT`. `connect` switches the current session's
profile and clears explicit endpoint/cluster overrides. `config use` changes
the persisted default. Interactive history stays in memory unless
`--history-file PATH` explicitly enables persistence. Ctrl-D or `exit` leaves
the shell; Ctrl-C at the prompt abandons the current input.

`--format table|json|jsonl|csv|tsv` selects output. JSON/JSONL records have
`schema_version`, `command`, `ok`, `data`, `elapsed_ms` and, on failure, `error`
with `code`, `message` and `exit_code`. Use JSONL for scripts/watch and JSON for
complete nested diagnostic reports. CSV/TSV export the command's primary row
collection; they omit surrounding report metadata. Tables escape terminal
control characters and limit individual table cells to 100 characters. JSON
retains complete structured values. `--output FILE` creates a new file with mode 0600 on Unix and refuses to
overwrite an existing file, including a hard link or symlink. Results go there;
errors and `--timing` measurements remain on stderr. Watch accepts only read-only
commands; omit `--count` to continue until interrupted.

| Exit | Meaning |
|---:|---|
| 0 | Success |
| 1 | Local I/O or history/output-file failure |
| 2 | Invalid arguments or local configuration |
| 3 | Connection failure, unavailable configured endpoint, or command deadline |
| 4 | Server rejection, version conflict, missing object, or aborted migration |
| 5 | Mutation outcome uncertain; retain the same request |
| 6 | Unhealthy cluster, incomplete diagnostics, or accepted operation still pending |
| 130 | Interrupted; already submitted operations may still finish |

Uncertainty takes precedence over interruption after a lost mutation reply.
Help and argument-parser diagnostics follow the usual command-line text format.
The old positional `registry`, `membership`, `replicas`, `begin`, `poll`, `abort`
and `checkpoint ADDRESS OWNER` forms remain supported, including their original
output shapes. Legacy `poll` still records administrative delivery; the new
`migration status` command is read-only.

### Manager operation and release qualification

The [operations runbook](operations/manager.md) defines the private-network
release profile, startup/restart procedure, systemd example, monitoring,
capacity and recovery limits. Run `scripts/qualify_manager.py` in the container
for release-mode process qualification without Masstree or test hooks. Bootstrap
compilation is separate from the timed check. Reports include source and binary
hashes; protocol proofs and fault-injection regressions remain separate checks.

The manager admits 64 queued control operations and one active operation.
Shutdown closes admission and rejects queued mutations; an already admitted
operation may finish. Terminal worker/log failure exits the daemon for supervisor
recovery. `metrics` bypasses the control queue and reports process-local atomics,
not authority or a consistent durable snapshot. `status` retains its existing
encoding; metrics uses a separate versioned operation.

`shard list` includes `encoded_bytes`, `wire_limit_bytes` and `retained_receipts`.
The registry must fit within 4 MiB minus 1 KiB reserved for envelopes. Oversized
changes fail before proposal, preserving durable receipts. Checkpoints do not
remove receipt history or recycle permanent shard IDs. Monitor both registry
size and disk growth. There is no online receipt garbage collector.

The manager has no HTTP administration endpoint, authentication/RBAC/TLS,
SQL executor, online configuration editor, portable remote backup/restore, or
forced transaction cancellation API. `cluster capabilities` lists these limits.
Ordinary row operations use `mako_client` or the RocksDB-compatible Rust API.

CLI parsing, profiles, output and retry behavior use small transport fakes.
Separate process tests launch local and Raft managers plus RocksDB-only data
shards; they exercise replay, conflicts, migration completion, read-only history,
checkpoint/restart, scripts, follower status and leader failover. The runtime's
regular test runner includes these cases. Inside the container:

```sh
cargo test --locked --manifest-path crates/Cargo.toml -p mako-runtime \
  --features logging,rocksdb-engine --lib admin::tests
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features logging,rocksdb-engine --test admin
```

The [delivery plan](plans/manager-admin-cli.md) records qualification. This work
adds inspection operations 206/207 and preserves the existing control operations,
registry CAS and migration protocol. CLI modules belong to the node-runtime
component; they introduce no new logical component or native language boundary.

## Build, configuration and programs

Use the build container and pinned Rust toolchain:

```sh
./docker_build.sh build
./docker_build.sh ci upper 32
```

`NATIVE_RUST` is the default CMake profile and includes both data adapters.
`ROCKSDB_RUNTIME` builds the same distributed applications without Masstree.
Both profiles support one shard or multiple shards with local or Raft logging.
The standalone `ROCKSDB_RAFT` service profile is retired.
The retired `MAKO` application profile is rejected.
Native source and link audits constrain the remaining C++ dependency closure.

The primary programs are `mako_node`, `mako_transactions`, `mako_bench`,
`mako_client`, `mako_admin`, `mako_manager` and `mako_redis`. Each has `--help`.
JSON/YAML parsing lives in `crates/mako-runtime/src/configuration.rs`. Benchmark
topology conversion and the benchmark's CLI compatibility live in
`crates/mako-workloads/src/configuration/`. Validation runs before creating
databases, listeners or workers.

Node configuration specifies owner count, listen addresses, worker counts,
tables, peer endpoints and optional replica groups. Choose either local
`persistence` with a log directory or `replication`. Configure the RocksDB
data directory and optional Masstree layer with `engine`. Both log policies
default to synchronous writes. Omitting both is an error unless `volatile: true` explicitly selects
development/test mode. Volatile mode cannot be combined with either persistent
policy. Creating a new durable directory is explicit; use `create: false` when
reopening it. Initial durable data is loaded through
transactions after authority is ready. Colocated shards require explicit ports
and consistent topology and schema.

With a single initial voter, the journal generates the group ID when it is
created. You can reuse the original `replication.group` setting on restart.
The manager publishes each founder's saved ID to other shards. For a fixed
topology without a manager, create each founder first. Read the ID from
`db.replica_status()?.group_id` or the running node's `Handle::raft_status`
before configuring other shards' `replica_groups` or starting learners.
Use a native `--config` file for these routes. A single `--raft-group` base
cannot describe several independently generated IDs.

With several initial voters, generate one random, nonzero 64-bit ID per
shard and give it to every voter before starting them.

Inside the container, a bounded two-shard example is:

```sh
python3 examples/run_native.py transactions --build build --shards 2 --workers 3 --count 50
```

The launcher uses Masstree over RocksDB data and a local RocksDB log by default. Add `--replicas 3` for Raft, or
`--volatile` for an explicitly ephemeral development run. The launcher
owns its processes, assigns ports and retains failure diagnostics. Consult its
`--help` for supported combinations.

## Development tests and proofs

Use the fast upper gate for ordinary transaction, sharding and migration changes:

```sh
./docker_build.sh ci upper 32
```

It disables C/C++ compilers, checks the dependency graph, verifies the production
Verus cores, runs semantic negative controls, and executes deterministic
contract tests, including the backend-independent Rust RocksDB facade. It has a five-minute deadline. Choose a CPU budget suitable for
the machine. Detailed reports record the source inputs and wall time. The
[OCC + 2PC qualification](testing/occ-2pc-2026-11-25/README.md) records the
checks for that cutover. The later
[unified-log qualification](testing/unified-rocks-log-2026-11-25/README.md) records
the shared local/Raft format, crash/refusal tests and explicit backend contract
checks. The optional-Masstree upper run completed in 175 seconds on 32 CPUs,
including 29 semantic negative controls. Backend/component, process recovery,
release, sanitizer and link-audit evidence is recorded separately in the
[optional-Masstree qualification](testing/rocksdb-masstree-2026-11-25/README.md).

The 2PC proof covers the lock barrier, participant-specific Yes votes, the saved
decision requirement, decision immutability, completion acknowledgements and
retained prepared protection. Journal encoding and native mappings are ordinary
Rust tested separately. Small exhaustive histories check committed point,
absence and range observations against a serial-order oracle. They complement
the state proofs; they are not a proof of Masstree or a distributed storage stack.

Run component and adapter tests at their own boundaries. Native integration
checks include real SRPC, cross-shard write skew, prepared teardown, RocksDB
restart, Raft failover and gateway receipt recovery. Storage, RPC and Raft
component suites remain separate. Sanitizers use the repository's dedicated
instrumented builds and fresh processes for poison/fail-stop cases.

### Choosing test storage and builds

Run the two process suites with the same settings locally and in CI.

```sh
./docker_build.sh ci nativeRuntime 4
./docker_build.sh ci replication 4
```

The [case inventory](../scripts/ci/native-cases.tsv) identifies each case by
Cargo target and exact libtest name. `available` lists every build that must
discover it. `run` lists the builds that execute it. Each gate checks the
complete discovery list before filtering. A new, missing or duplicate name
fails the check. Review the case and its helpers when updating a row.

* Native integration runs the debug inventory. Release repeats tests sensitive
  to timing, optimization, debug assertions, unsafe code, FFI or races.
* Replication builds the RocksDB runtime twice in debug. The regular build
  runs the runtime and API tests. The runtime with `test-hooks` runs its unique
  cases and cases affected by the hooks. The last two inventory columns explain
  repeats. The two gates stay independent because the same test can use
  different storage engines.

The `rebuild::truncation` tests kill the direct driver and a single Raft voter
at `reference_rename` (before directory sync) and `trimmed` (after the journal
switch). Both check receipts and file reclamation. Direct `trimmed` also
rebuilds offline from the old enrollment. The `checkpoint_crash_prefix` proof
covers the replay decision across all cuts. The promotion test still kills
a process at all 14 stops, and the power tests cover torn journal writes.

For an individual reproduction, omit `--plan` from
`scripts/run_native_rust_tests.py`. An explicit `--test` or `--case` runs in
the requested build, including with `--release`. The runner still starts a
fresh process per case and observes the same timeouts and exclusive cases.

Each process tree gets a private `TMPDIR` under `/dev/shm` by default. Set
`MAKO_TEST_TMPDIR` to an existing directory **inside the container** to choose
another tmpfs or to force all cases onto disk. For example,
`MAKO_TEST_TMPDIR=/var/tmp ./docker_build.sh ci replication 4` uses disk.
The `disk-*` rows always use real storage. They cover process death, file
locks and leases, syncs, torn or damaged WALs and filesystem links. A clean
close and reopen can still check logical recovery on tmpfs.

Replication also runs standalone Cargo suites for the storage adapters,
Raft host, sharding metadata and Raft store. These keep their original
libtest processes on disk for physical file sizes, writer exclusion,
checkpoint publication, WAL recovery and filesystem-specific checks. The
script skips RAM-backed paths when choosing their `TMPDIR`.

The runner checks free space before every tmpfs launch. It reserves 512 MiB
per case or 1,536 MiB for a `large` row and leaves 256 MiB free. When
classifying a case, count allocated blocks across the whole process tree,
including each replica's WAL and checkpoints. Set
`MAKO_TEST_TMPFS_MIB` to change the shared reservation limit (default 5,120,
range 0–5,722). CI and local containers cap `/dev/shm` at 5,120 MiB.
An unavailable or busy tmpfs, a full budget or insufficient space produces
a diagnostic and a disk run. The runner removes each case directory after
joining its children and saves failed-case logs and configuration on disk.
The summary distinguishes sampled peak allocated bytes from peak reservations.

Performance belongs to the manual/weekly workflow. Do not run a throughput
benchmark on every edit or use an old speculative-protocol result as a target
that changes commit semantics. See [development](developer/development.md) and
the [native test mapping](developer/native-rust-retirement.md) for commands.

## Operational interpretation

A conflict before a saved decision is a normal abort and may be retried as a new
attempt. Unknown means the caller lacks a confirmed terminal result. Resolve
its stable ID or exact gateway request; do not repeat the application body.

A prepared transaction can block when its coordinator authority is unavailable.
Restore that authority or its committed replica prefix. Releasing its locks or
deleting its journal entry is not a recovery procedure. A native installation
fault requires shard recovery, and new admission stays fenced meanwhile.

For a stuck migration drain, inspect unresolved transactions and their saved
coordinator decisions as well as active execution pins. For a failed startup,
check the retained configuration, directory identity, ports and journal recovery
error. Avoid killing unrelated processes or deleting durable state to clear an
error.

### Reclaiming space on btrfs

Mako disables RocksDB file preallocation. On btrfs, an older SST can still
hold an entire reserved extent after RocksDB trims the file. Compaction
returns that space when it replaces the SST and the last reference is gone.
To rewrite one SST sooner on a zstd mount, run
`btrfs filesystem defragment -f -czstd /path/to/000123.sst`. Plain
defragmentation can skip a file with a single extent. Rewriting breaks
sharing with reflink copies and snapshots. They keep the old extent, so
total disk use can increase until those references are gone.

## Embedded application replicas

An application can link `mako-rocksdb` on every replica and keep ordinary local
`DB` calls. Each process owns its own data directory and runs its Raft and
transaction listeners once replicated. A new `DB::open_default` starts as server
1 in a group of one. It generates a nonzero random group ID at creation and
keeps it on disk. Reads and writes can continue through the same handle when
growing the group.

### Add a server to a running database

Obtain the leader's current term and membership index, then supply both
addresses for a new, permanent server number. Use the committed result to
configure the new server. This example uses loopback on one machine.

```rust,ignore
use mako_rocksdb::{DB, MembershipChange, Options, ReplicaPeer};
use std::time::Duration;

let db = DB::open_default("/srv/orders-1")?;
let wait = Duration::from_secs(30);
let status = db.check_authority(wait)?;
let added = db.change_membership(
    status.term, status.membership_index,
    MembershipChange::AddPeer(ReplicaPeer {
        id: 2,
        raft_address: "127.0.0.1:9202".into(),
        transaction_address: "127.0.0.1:9302".into(),
    }),
    wait,
)?;
let mut options = Options::default();
options.create_if_missing(true);
options.set_replication(added.learner_options(2)?)?;
let second = DB::open(&options, "/srv/orders-2")?;
```

Start the learner on an empty directory. A snapshot supplies all column
families, the original row identity, retained versions, transaction results and
committed membership. This also works when the founder adopted existing RocksDB
rows. The learner finishes creating its own database and journal before it
receives an image. It rejects ordinary log traffic until installation finishes.
The leader takes a covering checkpoint if its current one predates the add,
even when the entire log is still present. Writes can commit during transfer.
The learner replays those entries after installing the checkpoint.

Call `Promote` with the term and membership index returned by the add.
The call waits for the learner to meet both limits, then for a majority of
the new voters to confirm the change. The new voter copies the remaining
entries in batches. Repeat the add and promotion for server 3.

```rust,ignore
let two = db.change_membership(
    added.term, added.membership_index, MembershipChange::Promote(2), wait,
)?;
```

Both voters are required for progress between the two promotions. A group
of three can lose one voter. Keep the founder directory and reopen it with the
same options. Its committed membership determines which quorum it needs.

**Does the first add need a restart?** No, if the founder was opened with
addresses that the new server can reach. `DB::open_default` listens on loopback,
so growing such a database onto another machine takes one reopen first. Open the
same directory with `Options::set_replication`, server 1 as the only initial
voter and its real pair of addresses, then add the learner. The group ID, history
and transaction results stay the same.

Existing handles, column families and snapshots stay valid during the first add.
Transactions that are already open keep running. New transactions wait for the
change to finish. Waiting transactions count toward
`Options::set_max_transactions`, 4 by default, and one more than that gets
`Busy` as usual. `check_authority` reports `Busy` during the handoff.
A history update can also pause new transactions. `check_authority` waits
for that pause to end and uses the remaining time to confirm leadership.
If the deadline expires during the pause, the error names history collection.
`replica_status` stays available throughout both kinds of pause.

The deadline covers waiting for open transactions, a checkpoint holding the
journal, and the switch to Raft. A timeout before submission returns `Busy`
and leaves the direct writer in place. Once the switch has started, a timeout
returns `Incomplete`. The add may still commit. Writers wait until ownership
of the journal is settled, even after the caller returns. Check the leader's
committed membership before retrying.

The first add pauses new coordinator admissions while existing transactions
finish. It binds the founder's Raft listener, persists the membership entry
under its single vote, restores the same journal in Raft and confirms the next
term's no-op. The pause includes the drain, local replay and durable writes.
The learner transfer and promotion happen afterward. A bind failure leaves the
direct writer available. If interrupted, the atomic add is either absent or
committed. On the committed side a restart replays missing application work
and resumes Raft. Inspect membership after an uncertain result.

### Change the addresses of a server

A server that is alone can move. Reopen it through `Options::set_replication`
with its own server ID and a new pair of addresses. This works for a database
that has never grown and for the last server of a group that shrank to one
voter without learners. The new pair is saved in the log before the server
listens on it. A crash leaves either the old pair or the new one, and later
opens keep the saved pair even when they name no addresses.

The server checks the application's saved position against the committed log
before moving. A move can commit ordinary entries left at the end of the log.
An uncommitted membership change blocks the move.

In a larger group the other members hold the address, so an open with a
different one is refused. Add a replacement server under a new server ID and
with the new addresses. Wait for the promotion to finish before removing
the old one.

If a server saved its removal, the embedded database refuses to reopen its
old directory. A server that was offline may have missed the notice. It can
reopen with stale membership. A former learner may still be waiting for its
first snapshot. An installed learner may look healthy during the initial
grace period. Without a leader it then reports lost contact. It cannot serve writes.
A former voter can still list itself among the voters, even when reopened with
its original single-server settings. The current group ignores its requests
for votes. Check the current leader's committed membership to confirm removal.
Keep the old directory offline. To bring that machine back, add it with a new
server ID and an empty directory.

A `DatabaseGroup` cannot grow or change its members through its database
handles. It keeps the voters it was created with. Create it with all its servers
if it needs more than one. A single server can still change its addresses.

### Configure addresses at creation

The default listener is loopback. For separate machines give the founder a
reachable pair of private addresses through `Options::set_replication` with
`initial_voters: vec![1]` and its own `ReplicaPeer`. The options require a
nonzero `group_id`. A sole voter generates its own random ID at creation.
You can reuse the original settings to reopen it. Obtain its saved ID for
joining servers from `replica_status()`. The founder binds its Raft port on
the first add. When Mako chooses the port, it skips both addresses of the
new learner and the founder's transaction address. A duplicate address in
the request returns `InvalidArgument` before the membership changes.

A quorum that is set up in one step shares an assigned group ID and the same
bootstrap voters. Reusing an ID can let unrelated groups accept each other's
traffic. Generate one random, nonzero ID for the group and give that value to
every server. For example, set `ORDERS_GROUP_ID` once with the following
command and share its value before opening server 1.

```sh
export ORDERS_GROUP_ID=$(python3 -c 'import secrets; print(secrets.randbelow(2**64 - 1) + 1)')
```

```rust,ignore
use mako_rocksdb::{Options, PromotionLimits, ReplicaPeer, ReplicationOptions, DB};
let group_id = std::env::var("ORDERS_GROUP_ID")?.trim().parse()?;
let mut options = Options::default();
options.create_if_missing(true);
options.set_promotion_limits(PromotionLimits::default());
options.set_replication(ReplicationOptions {
    group_id,
    replica_id: 1,
    initial_voters: vec![1, 2, 3],
    peers: (1..=3).map(|id| ReplicaPeer {
        id,
        raft_address: format!("10.0.0.{id}:9200"),
        transaction_address: format!("10.0.0.{id}:9300"),
    }).collect(),
})?;
let db = DB::open(&options, "/srv/orders")?;
```

Keep the original bootstrap options for restart. A committed add distributes
both addresses to the group. New transactions consult the current directory.
Saved transaction descriptors retain the addresses they originally recorded.
Each group may allocate up to 256 server IDs over its lifetime, including
removed members. Keep both listeners on a trusted private network.

Opening a follower returns before election. `replica_status()` reports health,
leader, term, committed and applied positions, checkpoint and membership.
Inspect `awaiting_snapshot`, `stalled` and `peer_errors` to diagnose missing
progress. A follower or learner needs contact with a leader. A leader needs
a voting majority. After three election timeouts without that contact
(nine seconds by default), `healthy`, `serving` and `ready()` are false.
The local role can still say leader. `stalled` identifies the missing contact.
`contact_age_ms` is the elapsed time in milliseconds since the last evidence.
It is absent before first contact and on a sole voting leader, which already
has a majority. Before first contact the grace period starts at startup.

Status reads one published snapshot of the host state, even during a disk
stall. It also checks the local storage and shard failure flags.
`watch_replica().wait_for_change(timeout)` polls within the supplied budget
and may coalesce observations. Expiry wakes the watch. An increase in age
alone does not. For authority use `check_authority(timeout)`, which requires
a fresh quorum and applied read barrier. Transaction admission and commit
retain term fences even after that check returns.

Applications must finish recovery for each new leadership term before serving.
Followers should keep replication and liveness running while declining
application requests. Notifications alone cannot fence an external side effect;
retain the application's durable claim and idempotency protocol. Resolve an
unknown commit by its saved transaction ID, never by submitting its body again.

`change_membership(term, membership_index, change, timeout)` uses compare-and-set
admission for an unmanaged embedded group. Add a learner, call `Promote` with
the new membership index and remove the old voter only after promotion. The
call shares one deadline across the initial health check, readiness,
application, confirmation by a new majority and the final status observation.
A readiness timeout returns `Busy` with the gap. An impossible transition,
such as adding a duplicate address or a retired ID, returns `InvalidArgument`
with a reason on the first add as well as later changes. The manager reports
`Invalid` and leaves the registry unchanged. A term change requires a new
authority check.
`Incomplete` means the proposal may have taken effect. Inspect committed
membership, the leader's `membership_confirmed` count and the required
`membership_confirmation_index` before retrying.
Removed IDs cannot be reused. Manager-owned shards continue using manager
membership intents.

On the leader, `db.replica_status()?.learner_status` shows the current gaps.
Use `db.set_promotion_limits(PromotionLimits { max_entries: 500, max_bytes: 4 << 20 })?`
to change both limits live, even before the first add. A plain open also
honors `Options::set_promotion_limits`. For a shared journal use `GroupOptions::promotion`
at open and `DatabaseGroup::set_promotion_limits` on the group owner. Individual
database handles cannot change the group's limits. The
[promotion rules](#promotion-limits-and-status) apply on every path. Set the
new limits in the opening options too if they should survive restart.

Use identical original data on all initial voters of a provisioned quorum.
Such original data must already use the timestamped row format.
The usual way to grow an adopted database is to start with one voter and add
empty learners. The existing journal and transaction IDs stay valid. Older
journal formats are refused. The `growth` integration test exercises live
growth, founder loss, recovery and interruption of the first snapshot.

The `embedded_replication` integration test launches separately linked application
processes. It covers opening without quorum, acknowledged transactions across
leader loss, quorum loss, restart, saved outcomes and learner replacement. It
runs separately from the upper protocol proof gate. Performance and deployment
qualification remain separate from these development checks.
