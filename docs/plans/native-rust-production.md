# Native Rust production migration

Requested 2026-11-24. Worktree `/var/tmp/mako-shard-rust`, branch
`sharding-on-rust-engine`, starting revision `4703ec10a`.

All six stages are complete. The final implementation and sanitizer-driver
revision is `7b54fa72e`; the completion record below documents the tested
revisions and remaining supported-mode limits.

## Objective and completion criteria

Remove Paxos. Rewrite the remaining first-party application and integration
code in Rust. Production uses `src/srpc` through Cargo and rustc, with no
SRPC/Lion Rust-to-C++ transpilation. Keep C++ only for Masstree, RocksDB, and
the small storage ABI/runtime they actually require. SRPC's existing C OS
kernels and architecture context-switch assembly remain platform bindings;
they do not justify retaining C++ networking or application policy.

The previous retirement made the transaction engine Rust-only. It did not
complete this migration. Neither deleting build targets nor running a new
reduced demonstration counts as preserving the existing application.

Completion requires:

- No Paxos implementation, selectable mode, service, or production dependency.
- Native Rust production executables, using the existing transaction manager,
  sharding/migration machinery, SRPC and verified Raft core.
- No production C++ application, networking, replication, replay-policy, or
  workload objects, including generated C++ from Rust.
- An explicit native storage source list and build/link audit. No application
  code hidden in that list or behind storage-named directories.
- Preserved supported transaction, migration, replication, persistence and
  application behavior, with executable regression evidence.
- Rust transaction-manager tests independent of Masstree; separate Masstree
  component/ABI tests; Rust application and integration tests.
- Updated default build, CI, examples and documentation, and committed stages.

## Stages

| Stage | Work | Exit evidence | Status |
| --- | --- | --- | --- |
| 1 | Delete Paxos protocol, worker, services and selection. Preserve shared Raft state under neutral names. | Raft builds and relevant regression tests; removed protocol rejected; source/symbol audit. | Complete |
| 2 | Establish a storage-only native build and an idiomatic Rust application API over STO/Masstree. Separate storage runtime from worker/replay policy. | Cargo links against only the explicit Masstree native dependency set; local transaction/application tests pass. | Complete |
| 3 | Port shard clients/receivers, remote participants, admission, scan delivery, migration host, gateway and process lifecycle. Use native SRPC. | Real local and multi-process transactions, abort/cleanup, scans, warehouse relocation and shutdown tests. | Complete |
| 4 | Move replication application integration, callbacks, replay, snapshots and recovery into Rust using the existing verified Raft core and native SRPC. | Replicated transactions, failover, replay, snapshot and restart tests; no C++ Raft host dependency. | Complete |
| 5 | Port supported workloads, loaders, CLI/examples and integration tests. Switch default build and scripts to Rust. | TPC-C and simple-transaction cases for local, sharded and replicated modes; supported configuration compatibility. | Complete |
| 6 | Delete replaced C++ and obsolete transpiler/build paths. Update documentation and audit the complete dependency graph. | Clean default build, targeted/full relevant tests, proof gates, storage-boundary sanitizer checks and native object audit. | Complete |

Stages may overlap where a dependency requires it. A stage is complete only
after its checks pass; failures and remaining gaps stay recorded here. Work
continues without requesting confirmation for the authorized migration.

## Behavior to preserve

| Area | Required coverage |
| --- | --- |
| Transaction manager | Existing STO unit/property/compile-fail tests and proofs, without a Masstree dependency. |
| Native tree | Separate Masstree lifecycle, reclamation, point/range and ABI tests. |
| Application operations | Begin/get/put/insert/delete/scan/commit/abort, metadata, table ownership and bounded callbacks. |
| Distributed transactions | Participant retention, conflict/abort cleanup, dependencies, retries, remote scans and worker affinity. |
| Sharding and migration | Admission/fencing, source/target copy and replay, relocation during live traffic, route publication and restart. |
| Replication | Raft-only selection, leader/follower application, durability, unknown outcomes, replay ordering, failover and snapshots. |
| Persistence | Cache writeback and fresh-process recovery; existing direct RocksDB/Raft service continues to work. |
| Runtime | Start/stop/join, thread registration, connection teardown and multi-shard single-process ownership. |
| Workloads | Existing supported TPC-C transaction mix and loaders, simple transactions and current configuration/CLI workflows. |

Use the repository's existing container runner for builds and tests. Record
commands/logs and results at each checkpoint. Existing Rust modules are reused
directly; do not create a parallel transaction engine, sharding protocol or RPC
implementation. Do not remove a test merely because the port has not reached
the behavior it checks.

## Initial audit

The active native application still compiles `rust_sto_tpcc_wrapper.cc`, the
migration host and RPC adapters, Mako clients/receiver, startup/workloads,
replay/thread support, and DepTran integration. `src/rocks_interface` contains
gateway/application code as well as storage API declarations. Its directory
name is not an exemption.

`src/srpc` already has canonical Rust modules and native runtime tests.
`crates/raft-host` already uses the verified Raft core and native SRPC.
`src/cluster` is native Rust. `sto-core`, `sto-masstree`, and `sto-tpcc-ffi`
already implement transactions and retained participants. The port must connect
these existing components while preserving the current application contracts.

## Checkpoints

- Plan created before implementation; baseline worktree was clean.

+ Stage 1: Paxos protocol, worker, coordinator, RPC service, payload membership,
  mode and obsolete experiment configs removed. Existing Raft script names that
  contain "paxos" remain temporary compatibility names, with Raft-only selection.
  Raft application epoch/status definitions no longer import Paxos headers.
  Build passed for `dbtest`, `simpleTransactionRep`, `sto_tpcc_bench`,
  `test_raft_application_log`, and `test_legacy_raft_log`.
  Evidence: `/tmp/mako-native-rust-paxos-build-04.log` and
  `/tmp/mako-native-rust-paxos-tests-01.log`. Both separate-process and colocated
  two-shard Raft protocol cases passed, as did both log-format cases. A negative
  CLI check rejected Paxos and `nm` found no implementation symbols in the
  replication archive. This still validates the temporary C++ application.
+ The inline emitter generated an empty `namespace @unresolved-trait` when
  regenerating application command membership without the deleted payloads.
  Removed that empty declaration; retained the Rust source and valid generated
  membership definitions. This temporary compatibility header is removed when
  the native Rust application replaces its consumers.
+ Stage 2 initial evidence: a fresh `NATIVE_RUST` profile builds an explicit
  16-source storage archive, without configuring SRPC C++ or any transpiler.
  `/tmp/mako-native-rust-storage-build-01.log` records the build/source audit.
  The new owned application API uses the existing STO implementation and pins
  table lifetimes across attempts. Two native lifecycle tests, the !Send worker
  compile-fail doctest, and Clippy passed against that archive in
  `/tmp/mako-native-rust-api-tests-02.log`. Full adapter coverage is next.

+ Stage 2 complete: the storage archive no longer depends on `TThread` or the
  application's epoch runtime. Thread registration now owns only native RCU
  identity allocation. The old application delegates to that allocator while
  its replacement is in progress. `native::Database`, `Worker`, `Table`, and
  `Transaction` provide an owned Rust API with same-thread workers, table
  pinning, commit/abort, point operations and bounded directional scans.
+ `/tmp/mako-native-rust-adapter-suite-03.log`: 271 Masstree/STO-tree cases and
  78 application-adapter cases passed against `libmako_native_storage.a`.
  The latter include four public Rust API cases for CRUD/scan/abort/lifetime,
  forgotten-guard cleanup, concurrent conflicts and foreign-database rejection.
  Existing poison/limit tests retain the old runner's fresh-process contract.
  Earlier aggregate runs exposed that contract and were corrected in the runner,
  without removing or weakening cases.
+ `/tmp/mako-native-rust-components-01.log`: the independent `sto-core` and
  `sto-test-datatypes` suites passed, including compile-fail cases and doctests;
  the new API's !Send doctest and all-target Clippy also passed.
+ `/tmp/mako-native-rust-storage-audit-02.log`: fresh-profile build and CTest
  audit passed. The compile database contains only the 16 named native storage
  sources plus the toolchain standard-library module. The archive has no
  application worker/epoch, shard client/receiver, SRPC, or DepTran definitions.
+ This profile is still opt-in and currently builds the storage dependency and
  Rust test targets. Stage 3 starts the production application port; the default
  C++ application is not yet switched or deleted. Paxos removal is committed as
  `195ceb8a0`.

+ Stage 3 checkpoint: native Rust SRPC now carries retained STO participant
  requests. `crates/mako-runtime` owns bounded affine worker lanes, exact request
  identity checks, terminal reply retention, coordinator callbacks, table
  ownership, shutdown and migration admission epochs. The existing STO scalar
  coordinator still chooses timestamps and drives certification/installation.
  No transaction or migration algorithm was replaced with a second engine.
+ The owned STO API now supports versioned reads/scans, remote dependency
  observations, retained participant phases and typed coordinator callbacks.
  Body errors release remote sessions. Dropping an installed participant fences
  its worker rather than reporting a successful abort. Uncertain receiver and
  coordinator outcomes retain their migration epoch pins.
+ `/tmp/mako-native-rust-participant-tests-02.log`: 81 adapter cases passed.
  `/tmp/mako-native-rust-runtime-unit-03.log`: eight admission, epoch and native
  SRPC cases passed without the native-storage feature. The participant and
  coordinator integration suite in
  `/tmp/mako-native-rust-runtime-integration-02.log` passed 13 cases in fresh
  processes, including real two-shard transactions, body-error cleanup,
  retained log failure, duplicate INSTALL receipts and stale ABORT rejection.
  All-target Clippy passed for the new runtime with its storage feature.
+ This checkpoint is a library/runtime port, not the completed production
  switch. Stage 3 still needs migration host/bootstrap, route and scan orchestration,
  gateway behavior and multi-process coverage. Stages 4 through 6 remain pending.
  CMake now exposes separate `rust_runtime_tests` and `rust_shard_integration_tests`
  targets alongside the existing transaction-manager and Masstree targets.
+ The migration storage adapter now has an owned Rust registry and affine
  worker. It calls the existing `shard-host-core` storage verbs and retains
  table handles until every registered worker stops. Raw/warehouse scans,
  copying/deletion, registry lifetime and foreign-database rejection passed in
  `/tmp/mako-native-rust-migration-api-01.log`: 83 adapter cases and Clippy.
  `/tmp/mako-native-rust-runtime-cmake-01.log` also confirms the new CMake
  integration target and adapter target pass. Native sharding Host callbacks
  and process bootstrap are the next step, not yet connected by this checkpoint.
+ Stage 3 migration-host checkpoint: `mako-runtime::migration` now owns native
  table provisioning, raw/warehouse handle identities, sharding Host callbacks,
  native SRPC control delivery, epoch cuts and stop/join. It reuses the existing
  sharding actors and storage verbs. Callback anchors own Weak references so
  failed startup and concurrent shutdown cannot leave dangling host pointers.
+ `/tmp/mako-native-rust-migration-integration-02.log`: 15 native runtime cases
  and all-target Clippy passed. The relocation case holds an admitted transaction
  across source freeze, commits a later value, then checks final capture,
  destination reads and source cleanup. It also relocates a warehouse into a
  lazily provisioned destination and checks local replicated-reference reads.
  A separate failed-cold-start case exercises retained opener callbacks after
  their owner has gone. The first test run exposed a test-port reservation race;
  listeners now support port zero and report their actual bound address.
+ `/tmp/mako-native-rust-cluster-tests-01.log`: all 69 existing sharding library
  tests passed after adding owned callback anchors. The previous native SRPC
  participant/coordinator checkpoint is committed as `a392f4e68`.
+ Stage 3 remains in progress. Multi-process coverage, complete paged/routed
  scan delivery, gateway behavior and the production process entry point remain.
+ Stage 3 scan checkpoint: native requests now carry the checked FullScan
  identity/cursor format. The receiver uses the existing Page serializer; the
  coordinator uses FullScan admission and completion checks. Routed scans take
  all segments from one protected snapshot, retain exact binary cursors, carry
  scan dependencies and apply limits across segments in either direction.
+ `/tmp/mako-native-rust-scans-integration-01.log`: 16 native runtime/integration
  cases and all-target Clippy passed. The new case migrates half a raw table,
  scans through both owners over multiple byte-limited pages, and checks binary
  key extensions at a page boundary, reverse inclusive bounds and global limits.
  Migration-host integration is committed as `e1e82649c`.
+ Gateway/client-service behavior and multi-process production startup remain
  before stage 3 can close. Replication, workloads, defaults and C++ retirement
  in stages 4 through 6 are still outstanding.
+ Stage 3 gateway checkpoint: native workers now execute the existing verified
  auto-commit gateway protocol, with route discovery, insert/delete result bits,
  retained read bytes, forwarding and exact terminal deduplication. Session
  grouping retains the existing behavior: each operation commits independently.
  The Rust client uses the existing verified pending-request sequencer and can
  build without the native-storage feature.
+ `/tmp/mako-native-rust-gateway-integration-03.log`: 20 runtime/integration
  cases and all-target Clippy passed. A proxy discards a successful forwarded
  write reply; the retry resolves through the destination receipt with one log
  submission. Other cases cover uncertain local commits, duplicate INSERT/DELETE
  result bits, retained GET bytes and SDK routing identity across retries.
  `/tmp/mako-native-rust-gateway-client-only-02.log`: all nine default-feature
  runtime/client unit cases passed without Masstree linking. The older RPC unit
  tests now bind port zero directly to eliminate their parallel port-picking race.
+ Paged/routed scans are committed as `8a67e366a`. The next stage-3 work is the
  native process entry point and multi-process coverage. This still does not
  switch the production default or complete replication/workload retirement.
+ Stage 3 is complete. The native-storage CMake profile now builds `mako_node`
  through Cargo. Its JSON configuration validates topology/schema before startup,
  owns loaders, listeners and migration hosts, reports readiness, and joins workers
  on SIGTERM/SIGINT or controlled stdin shutdown. The profile remains opt-in.
+ `/tmp/mako-native-rust-node-integration-01.log`: an independent child shard
  advances its own clock, then participates in a distributed commit with equal
  local/remote metadata above that dependency. Body-error cleanup releases remote
  locks. Clippy and the CMake executable target passed.
+ `/tmp/mako-native-rust-node-integration-02.log`: all 22 runtime cases and
  all-target Clippy passed. Two separate native server processes migrate raw and
  warehouse data, lazily create destination tables, route subsequent reads/writes
  through the gateway, and shut down cleanly. Schema log IDs now respect the
  existing format's delete bit instead of admitting unusable IDs above 32767.
+ Stage 4 starts with the owned replay API and durable application adapter.
  Reuse the native Raft host and existing RocksDB checkpoint machinery. Local
  proposals must not replay into their own locked Masstree rows; snapshots must
  use committed durable state and retain uncertain-outcome fencing.
+ Stage 4 replay/replication checkpoint: owned `Worker::replay` delegates to
  the existing STO compare/apply path. A checked Rust decoder consumes complete
  local log frames before exposing rows. `DurableRows` uses the existing
  sto-rocksdb atomic batch and checkpoint-generation implementation, retaining
  source metadata and tombstones. Schema identities and applied-entry hashes
  reject mismatched reopen, snapshot and replay inputs.
+ The native Raft application adapter keeps owned pending proposal identities
  so a leader never replays into its own retained locks. Followers apply through
  a dedicated affine worker. Quorum admission guards every transaction; changed
  leadership invalidates guards. Unknown installed outcomes fence the replica
  until restart rebuilds RAM from committed durable state. A former leader with
  live speculative transactions also requires recovery before foreign replay.
+ `/tmp/mako-native-rust-replication-integration-03.log`: all 28 runtime cases,
  all-target Clippy for changed application/adapter crates, and the native CMake
  server target passed. Cases cover real Raft commits, tombstones, checkpoint
  transfer to a missing peer, failover, lost-quorum fencing, and a native server
  restart in a fresh process. The first process-restart run exposed readiness
  being reported from the previous applied term; readiness now requires a known
  leader and an applied prefix in the current Raft term.
+ `/tmp/mako-native-rust-durable-01.log`: durable rows, schema refusal, duplicate
  position checks, tombstones and checkpoint-generation tests passed. Its owned
  replay test initially attached two native workers on one OS thread; the test
  now releases the first worker before checking foreign-database rejection.
  `/tmp/mako-native-rust-replication-check-01.log` confirms that replay case passes.
+ The existing runtime explicitly rejects live migration with replication replay
  (`src/cluster/runtime.rs`); native configuration preserves that restriction.
  Migration metadata restart remains inspection-only, as before. Replicated
  loading must use committed transactions after leader readiness, never the
  volatile process's initial-row shortcut. This port does not promise a new
  combined migration/consensus recovery protocol.
+ Stage 4 remains in progress: durable client retry receipts and routing after
  replica leadership changes need review and coverage, along with supported
  persistence/configuration workflows. Stages 5 and 6 remain outstanding. No
  default switch or C++ application retirement is claimed by this checkpoint.
+ Durable gateway receipts now share the committed row batch, including exact
  GET bytes and no-change INSERT/DELETE outcomes. A new leader checks receipts
  under quorum admission before executing an operation. The Rust SDK can discover
  a configured replica group's leader while retaining the exact pending request.
  Distributed clients discover participants once per attempt and pin those
  endpoints through cleanup; they never redirect an in-flight INSTALL.
+ `/tmp/mako-native-rust-receipts-crash-01.log`: a SIGKILL/restart case recovers
  INSERT, DELETE and GET receipts, returns their original results, and leaves
  later row generations unchanged. Altered requests cannot reuse that identity.
  `/tmp/mako-native-rust-replica-clients-01.log`: real replica failover preserves
  those receipts and permits the next distributed transaction to select the new
  leader. Discovery checks the configured shard and Raft group identity.
+ `/tmp/mako-native-rust-replica-clients-02.log`: all 29 runtime cases pass;
  all ten default-feature runtime/client unit tests also pass without native
  storage settings. Gateway session grouping remains tied to its gateway;
  the SDK reports closure if discovery moves an active group to another replica.
+ Remaining stage-4 work is configuration wiring for replica groups and supported
  local disk persistence. The core replicated path and its client recovery checks
  are implemented; production-default and workload retirement are still pending.
+ Stage 4 is complete. Native configuration now carries replica groups for
  gateway forwarding, and the forwarding test continues through a leader change.
  Local disk persistence uses the same atomic row/receipt store and owned replay
  path without starting Raft. Creation is explicit, sync policy is recorded, and
  uncertain local writes fence the node. Durable startup uses transactional
  loading; live migration still has no supported durable restart protocol and
  cannot be combined with these persistence settings.
+ `/tmp/mako-native-rust-persistence-final-01.log`: all 30 runtime cases and
  all-target application Clippy passed. The local disk case recovers committed
  rows and exact client receipts after SIGKILL. CMake built `mako_node` plus the
  existing native `rocksdb_raft_server`, `rocksdb_raft_client` and
  `rocksdb_raft_bench`, using Cargo/SRPC directly.
+ Stage 5 pacing: first port TPC-C schemas/codecs, loaders and supported
  transactions through the native application API, with local/sharded/replicated
  behavior checks. Then port benchmark/simple-transaction entry points and
  supported YAML/CLI workflows, including replica-group configuration and worker
  lifecycle. Only after those gates pass will the native profile become default.
  Stage 6 then removes replaced C++/transpiler paths and runs the final proof,
  storage-boundary and dependency audits.
+ TPC-C data codecs, deterministic bounded loading and all five transaction
  bodies now use the native shard client. Physical keys preserve origin-local
  warehouse IDs, customer data at district+100, and delivery balances at
  district+200. Loader progress and completion share ordinary transaction
  durability; incomplete loads verify their committed prefix and completed
  loads do not overwrite later workload changes. History date reservations
  retain a restart-safe high-water mark.
+ `/tmp/mako-native-rust-tpcc-load-tests-01.log`: all-target Clippy and three
  focused application cases passed. Concrete codec vectors match existing
  fused-kernel layouts; interrupted loading resumes; two native shards execute
  NewOrder, Payment, Delivery, OrderStatus and StockLevel. A missing late item
  aborts the order header and prior remote stock work. Workload scheduling,
  executable/CLI/config ports, persistent workload checks, and the default
  switch remain outstanding. Stage 5 is still in progress.
+ Native `mako_bench` now owns workload threads, the configured TPC-C mix,
  local loading and all-shard completion checks. Each worker owns its STO
  context and native SRPC stream. Replicas remain available after the workload;
  controlled shutdown joins work before closing the node. Single-shard runs
  can explicitly exit after completion. The native CMake profile builds it.
+ The replicated workload exposed two lifecycle gaps: readiness could conflict
  with another shard reserving dates, and a new client could not reuse a
  cleaned-up loader stream. Readiness now retries confirmed aborts. An explicit
  OPEN binds a receiver-generated lease; replacement requires physical cleanup,
  stale requests cannot use retired leases, and uncertain installed outcomes
  remain fenced. Paged scans bind their identity to that participant lease.
  Failed remote cleanup now returns Unknown immediately instead of a retryable
  conflict followed by a later fence. The unreleased native wire version is 2.
+ `/tmp/mako-native-rust-stream-handoff-03.log`: all 38 runtime cases,
  all-target Clippy, and native CMake server/benchmark targets passed. Coverage
  includes two shard processes with three Raft replicas each running remote
  NewOrders, verified against committed order counters; three local workload
  threads; and two executable runs reopening the same persistent TPC-C data
  without reloading it. The separate default-feature library suite has 11
  passing cases (`/tmp/mako-native-rust-stream-handoff-02.log`). Earlier runs
  exposed the startup conflict, client handoff and scan identity issues above.
+ Remaining stage-5 work: the micro workload, configuration/CLI compatibility,
  simple-transaction/examples and colocated orchestration, then the default
  switch. The old production profile and C++ application remain until those
  ports pass. Stage 6 retirement and final proof/dependency audits are pending.
+ The native benchmark now also runs the micro workload: four operations by
  default, a configurable read/write mix, and an optional first access on a
  different shard. It preserves the existing big-endian item keys and padded
  eight-byte values. Micro loading uses the same bounded resumable transaction
  path, keeps a separate completion marker, and refuses mixing TPC-C and micro
  layouts in one database. Metrics identify the selected workload.
+ `/tmp/mako-native-rust-micro-tests-01.log`: all-target Clippy, the two-shard
  micro workload/rollback case, interrupted-loader regression, and persistent
  executable restart regression passed. Configuration/CLI ports, remaining
  examples and the production default switch are still outstanding.
+ Native configuration now accepts typed JSON and YAML, including anchors,
  through the Rust `serde-saphyr` parser with only its deserialize feature.
  Configuration files are bounded to 4 MiB. A benchmark file can select one
  node or several colocated shards; validation rejects ambiguous selection,
  duplicate owners/listeners/directories and incompatible local topologies.
  The supervisor starts, monitors and joins each shard's workload separately.
  Complete unreplicated local clusters can exit after all their workers finish.
+ `/tmp/mako-native-rust-yaml-colocated-01.log`: all-target Clippy passed,
  as did YAML anchor/invalid-configuration checks, two colocated shards running
  the micro workload, the two-shard/three-replica TPC-C executable case, and
  persistent executable restart. Legacy CLI/configuration translation and
  remaining application examples are next; no default switch is claimed.
+ Native CLI compatibility now reads both existing topology formats, including
  site selection, shard selection and colocated shard lists. Worker count,
  runtime, readiness timeout, CPU duty cycle, Rust engine selection and the micro
  workload have native options. Raft configuration accepts mode/site fragments
  and explicit shard-qualified files for colocated groups. Durable topology mode
  requires an explicit data directory; `--create` allows first creation.
+ Per-worker Raft logs convert to one native log per shard using the first
  group's peer ports. Conversion checks membership consistency and reports the
  grouping change and retired mode batch/retry knobs. The native runtime uses
  committed load markers instead of the old `--sync-dir` barrier. `--print-config`
  emits validated JSON without starting listeners or creating storage.
+ `/tmp/mako-native-rust-compat-tests-01.log`: all-target Clippy, four native
  configuration/CLI cases, the multithreaded TPC-C case and the two replicated
  shard workload passed. Tests read the repository's role-based and site-map
  YAML and its six-group Raft configuration, checking ports, membership, worker
  selection and the absence of filesystem side effects during conversion.
  Remaining stage 5: application examples and launch scripts, then default
  native build/CI. Stage 6 C++/transpiler retirement remains pending.

+ Stage 5 transaction-example checkpoint: `mako_transactions` replaces the
  simple/continuous example behavior with owned Rust workers and the production
  shard coordinator. It checks CRUD, ordered scans, growing/shrinking values,
  explicit local/remote abort, delete/reinsert, and concurrent cross-shard
  counters. Fixed runs count successful commits; duration-based runs continue
  until their deadline. Native persistent reruns preserve the counter.
+ Process startup, leader admission, cancellation and joins now share one Rust
  supervisor with `mako_bench`. Example schema validation is independent of the
  TPC-C catalog. `examples/native/transactions.yml` is a runnable local config.
+ `/tmp/mako-native-rust-transactions-01.log`: Clippy and all three executable
  transaction cases passed: local persistence/reopen, separate shard processes,
  and two three-replica Raft shards. The four configuration/colocation regression
  cases also passed after sharing the supervisor. The external client/Redis
  entry points, launch scripts, production default switch and C++ retirement
  remain outstanding.

+ Stage 5 client/server checkpoint: native `mako_client` provides binary-safe
  JSON-line CRUD and the existing gateway's auto-commit session contract.
  `mako_admin` now sends begin/poll/abort directly through native SRPC with the
  checked migration codecs. Both clients build without native-storage features.
+ `mako_redis` replaces the Redis example's C++ callbacks with native Rust
  transactions. GET/SET/DEL and MULTI/EXEC use the production shard coordinator;
  keys route by a stable byte hash. Bounded RESP parsing, transaction queues and
  nonblocking connection handling preserve binary/empty values and allow more
  idle clients than workers. Unknown outcomes stop serving rather than reusing
  the worker. `examples/native/redis.yml` is runnable.
+ Executable testing found a logging deadlock: the CLI held stdout across an RPC
  while the SRPC reactor tried to log there. Output locking now covers only the
  result write, and SRPC diagnostics go to stderr. Native entry points default
  to WARN. A test also exposed a listener reservation race; the origin's port
  stays reserved while the remote chooses its ephemeral Redis port.
+ `/tmp/mako-native-rust-clients-06.log`: all-target Clippy, gateway CLI and
  cross-shard Redis cases, native admin migration, replicated TPC-C regression,
  SRPC logging tests, and all four new CMake executable targets passed. Redis
  coverage includes concurrent atomic batches, invalid/discarded batches,
  growing connection counts, fragmented/pipelined requests, half-close, and
  shutdown with idle clients. The bounded parser's unit case passed in the
  preceding run. Default build, cache/tool dependency conversion, launcher/CI
  replacement and C++ retirement still remain.

+ Cache dependency checkpoint: `mako-cache`, `mrx`, `mrx-ffi`, their Masstree
  adapter and benchmark tools now select `libmako_native_storage.a`. The index
  adapter validates and links the allocator selected by the same CMake build.
  The native profile builds the existing Rust cache comparison/GC tools and
  exposes the existing adapter/cache qualification runner.
+ `/tmp/mako-native-rust-cache-01.log` passed: cache tools built, all eight
  native index tests passed, and `build_native/rust-cache-tests.json` records
  the adapter/cache gate's pass. It includes 52 engine cases and 237 cache
  cases, plus the independent local-version tree cases. No legacy application
  archive participates in those links.
+ Compiler dependency inspection is saved at
  `/tmp/mako-native-storage-project-deps.txt`. It identified an unused
  `thread.h` include in `rcu.cc` for removal during retirement. Native storage
  currently still imports the third-party ownership library's umbrella header;
  that library's transpiler is not built by the native profile.

+ Native launchers now use argument arrays and the Rust CLI. `bash/shard.sh`
  requires an explicit native storage directory for Raft, accepts explicit
  creation, and uses `MAKO_RAFT_CONFIG_DIR`. `examples/run_native.py` generates
  small workloads for separate/colocated, persistent and replicated topologies;
  it retains port reservations through startup and stops only its children.
+ `/tmp/mako-native-rust-launchers-02.log`: shell syntax and topology conversion,
  two colocated three-replica transaction shards, colocated persistent micro,
  and separate TPC-C shard processes all passed and joined their workers.
  The first launcher command had a check expecting the native JSON `node` form;
  conversion emits the equally valid `nodes` form. Corrected that check.

+ Default build checkpoint: CMake now selects `NATIVE_RUST`, builds optimized
  Rust executables for Release, and rejects the retired C++ application profile.
  The old application target definitions have been removed. Debug builds retain
  Rust's development profile; native sanitizer switches apply to storage only.
+ `/tmp/mako-native-rust-default-release-01.log`: a fresh default configure and
  all twelve optimized tools built. Colocated Raft transactions and persistent
  micro passed. Separate-process TPC-C exposed an optimistic read interleaving:
  another order can commit after the district's next-order read and before a
  later order-line insert. Generated order-key collisions now abort the attempt
  with Conflict. Other duplicate insertions remain invalid input.
+ `/tmp/mako-native-rust-tpcc-release-04.log`: the deterministic regression
  covers all four generated order-key types, preserving the winner's rows and
  rolling back speculative writes. Clippy, the optimized two-shard/three-worker
  workload with 500 attempts per worker, and the native source audit passed.
  Launcher failures now retain artifacts under the build directory and print
  process log tails. CI/script conversion and replaced-source retirement remain.

+ Native CI checkpoint: CI now builds native Rust, runs transaction-manager,
  supporting Rust, tree/ABI, application-adapter and cache gates separately,
  then runs runtime/process suites in debug and release. The SRPC gate builds
  a copied Rust/C/Lion tree with CXX disabled. Proof and Miri jobs remain.
  Docker and scoped example entry points now select native executables.
+ Cargo's tree adapters now use `static:-bundle=mako_native_storage`, leaving
  one inspectable storage archive in the final links. The expanded audit checks
  compiler header dependencies, every Cargo native-library declaration,
  first-party Rust archive members, all twelve executable link maps and retired
  C++ application symbols. `/tmp/mako-native-rust-ci-gates-02.log` records a pass
  for all twelve links and 37 Rust archives, followed by component passes:
  independent transaction tests, supporting crates, cache qualification,
  302 tree/ABI cases and 84 application-adapter cases.
+ `/tmp/mako-native-rust-ci-runtime-01.log`: all 50 native runtime/process cases
  passed in both debug and release. A subsequent optimized workload matrix
  exposed the example counter's optimistic read comparison and cancellation
  masking the initiating worker error. Cross-shard equality now aborts a
  speculative read with Conflict; certified initial/final reads still treat
  inequality as Fatal. Worker joins retain the initiating error.
+ `/tmp/mako-native-rust-ci-workloads-02.log`: the separate and colocated
  transaction/Raft matrix, persistent micro, separate and replicated TPC-C, and
  a duration-based throttled workload passed. Native health-runner unit checks
  and shell/Python syntax checks passed. Source retirement, sanitizer port
  qualification, documentation and the final fresh-build audit remain.

+ Source-retirement checkpoint: removed 353 replaced first-party C/C++ sources,
  obsolete generators/build scripts, the old Raft transpiler shell and unused
  submodules. Root Raft is now a virtual workspace for core/store/replay.
  The native production build passes after deletion. Current README, developer
  instructions and SRPC instructions describe Cargo-only production.
+ `docs/developer/native-rust-retirement.md` maps removed application code and
  test drivers to native coverage. Separate C++ storage tests use standard
  containers and do not need a Rust-to-C++ collection provider.
  `/tmp/mako-native-rust-storage-tests-04.log`: 236 storage tests passed.
  Soak/performance target qualification is in progress in a fresh profile.
+ `/tmp/mako-native-rust-proof-gates-01.log`: native sharding and host Verus
  gates passed, including semantic negative controls. Production sharding
  verified 1495 obligations and its independent model verified 707.
+ `/tmp/mako-native-rust-retired-gates-03.log`: actual native poison-transition
  proof and copied-source SRPC independence passed after retirement. The
  kernel inventory's negative controls now reject a restored CMake path.
+ The sanitizer driver has been ported to the storage-only archive and native
  Cargo applications. Qualification is pending, including its rebuilt std,
  exact quarantine inventory and leak controls. No sanitizer success is claimed
  by this source-retirement checkpoint.
+ Fresh storage profile: all 238 tests passed, including the retained soak and
  performance smoke. The Clippy gate found a cache-only helper compiled when
  the cache feature is off; its cfg now matches its callers.
+ Initial sanitizer qualification exposed a fresh-process runner working-dir
  bug in trybuild. Tests now use their Cargo crate directory. TSan also needs
  the container to permit its ASLR personality syscall; the sanitizer workflow
  records that requirement. These initial lanes did not pass.
+ The external redis-py suite exposed a four-argument CLIENT SETINFO handshake
  being rejected by the RESP frame parser with a closed connection. The parser
  now bounds argument count at 64 and returns the normal unsupported-command
  error, allowing clients to continue. Native process coverage asserts the
  handshake error followed by a successful PING on the same socket.
+ `/tmp/mako-native-rust-retired-runtime-audit-01.log`: all 50 runtime cases
  passed in debug and release after source retirement and the handshake fix.
  The final link audit passed for 12 production executables and 37 Rust archives.
+ `/tmp/mako-native-rust-retired-rocksdb-01.log`: direct RocksDB/Raft's 11 CTest
  gates and all process scenarios passed. This includes every commit-boundary
  SIGKILL, interrupted >64 MiB snapshot transfer, snapshot publication faults,
  and a full-cluster restart with matching dataset digests.
+ Sanitizer diagnostics passed 334 independent transaction cases, 284 tree
  cases and 84 adapter cases in each of ASan/UBSan/TSan. The adapter inventory
  runner now normalizes Cargo staticlib/rlib test targets as library suites.
  Runtime diagnostics passed all 53 cases under ASan and UBSan. TSan reported
  a race inside uninstrumented system RocksDB's reclamation/read paths. A
  pinned, instrumented RocksDB build and executable linkage check are being
  added; TSan runtime qualification is not complete.
+ The external Redis suite uncovered larger values, long keys and 500-command
  batches supported by the previous service. A native Rust record directory
  now disambiguates hash collisions by full keys and stores large values in
  transactional chunks. Deleted directory entries retain collision-chain
  identity. Overwrites remove obsolete chunks. Durable writes are bounded
  before installation to fit the existing redo protocol.
+ `/tmp/mako-native-rust-redis-large-01.log`: codec collision/chunk tests,
  native Redis/gateway process tests, Clippy and doctests passed. The native
  cases include 10 MiB values, 4 KiB keys and a 500-command atomic transaction.
  `/tmp/mako-native-rust-redis-correctness-05.log`: all 83 external correctness
  tests passed. One old abort test assumed read-your-writes was an OCC error;
  it now actually dooms MULTI with an invalid command, asserts EXEC rejection
  and checks that no queued row exists. It no longer relies on a retired bug.
+ `/tmp/mako-native-rust-storage-fuzz-03.log`: the preserved Masstree fuzzer
  compiled and completed 1000 inputs. Its packaged libFuzzer dependency uses
  libstdc++; only that separate test target links the additional runtime.
+ `/tmp/mako-native-rust-final-runtime-audit-02.log`: all 53 runtime/process
  cases passed in debug and release. All twelve production executables built,
  and the source/link audit passed for twelve links and 37 Rust archives.
+ `/tmp/mako-native-rust-sanitizer-undefined-03.log`: the full UBSan gate
  passed at `3549c6d95`, including runtime, cache, leak controls and the
  single-std audit across 94 target artifacts. TSan's pinned RocksDB 8.9.1
  build instruments all 335 compilation units; all 53 runtime cases passed
  with it in `/tmp/mako-native-rust-sanitizer-thread-runtime-04.log`.
  CI now retains its compilation inventory, configuration and library digest.
+ Fresh ASan and TSan gates reached gateway failover but exposed a test
  readiness assumption: observing a local leader does not guarantee gateway
  discovery succeeds immediately. The test now resolves the same client's
  exact pending intent within a deadline. Terminal aborts still fail; receipt
  identity, stored values and distributed commit assertions are unchanged.
  The changed case passed under all three sanitizers in
  `/tmp/mako-native-rust-gateway-{address,undefined,thread}-04.log`.
  Fresh full ASan and TSan qualification remains pending.
+ At `f7183cf72`, fresh runs passed all 334 transaction, 284 tree, 84 adapter
  and 53 runtime cases in each sanitizer, plus cache qualification. Full UBSan
  passed, including 94 executable std audits. ASan and TSan stopped at the
  final Rust instrumentation audit because nightly Cargo stores archives in
  `debug/build/<crate>/<hash>/out`, while the audit searched only `debug/deps`.
  The audit now searches both layouts within the instrumented target tree.
+ `/tmp/mako-native-rust-sanitizer-{address,thread}-final-audit-04.log`:
  the corrected search finds the required compiler hooks. Both lanes pass
  the single-std check across 92 executables; TSan verifies all 38 RocksDB
  consumers use its instrumented library. Fresh complete ASan and TSan runs
  are still required to qualify the corrected driver end to end.
+ `/tmp/mako-native-rust-final-quality-03.log`: Clippy, doctests, all twelve
  production dependency audits and sanitizer workflow parsing passed.
  Nested storage documentation now describes the native application and
  current test targets. Stale comments about a C++ Raft/Paxos identity mirror
  were removed; the Raft protocol and SRPC regression logic are unchanged.
+ 2026-12-12, after completion: the sharding crate's C export layer is
  removed. `mako-sharding` exported 57 C functions for the retired C++ host:
  38 in `src/cluster/ffi.rs`, 6 in `gateway_ffi.rs` and 13 in a private module
  of `full_scan.rs`. No source in the tree called them and none of the seven
  programs contained the symbols. The two files, that module, the `staticlib`
  crate type and `host::AdminRpc`/`admin_call` are gone. `full_scan.rs` keeps
  its page-draining helper and ten scenarios and is compiled only for tests.
  Verus therefore no longer compiles it; it held no verified item.
  Logs are in `~/mako-archive/cleanup-round-2-evidence-20261212/`. All runs
  used the build container on a host with a load of 26 to 47.
  - `ci/upper.sh --cpus 32` passed on the base tree and on the final tree
    with the same numbers: 29 sharding scenarios, 87 negative controls
    rejected, and 1654 verified with 0 errors for production sharding. The
    floor is 1654, so there is no slack. In the four-CPU form the gate ran
    out of its 300 s deadline on this host, on the base tree and after the
    change, at the same control; that form has no local pass. The hosted
    four-CPU job took 180 s on `5f36c3724` and 213 s on `ad12db5ee`, which
    have the base tree's sharding sources.
  - `scripts/native_sharding_proof_sources.py` reaches 126 files; it reached
    128 before.
  - `mako-sharding` tests on the final tree: 62 in the default profile (69
    before) and 24 in the protocol profile (24 before).
  - Seven tests went with the code. Six tested the thread-local read cache
    behind the C read handle (`ffi::read_cache_tests`). Their
    `AdmissionSnapshot` assertions remain covered by
    `src/cluster/epoch_admission_tests.rs` and by
    `crates/mako-runtime/tests/migration.rs`, with one exception: no test
    checks on a real `Node` that stop or a metadata fence refuses a new
    `admission_view` while a held view stays usable. The deleted test checked
    that against a mock. The seventh tested the C gateway request struct
    (wire version 2; an unknown route must carry `NO_SNAPSHOT`); the Rust
    gateway path builds the request directly and has no such struct.
  - Two guards existed only in the C wrappers and had no test: the budget
    check and error latch of `mako_scan_page_observe_max`, and the rejection
    of a finished scan in `mako_full_scan_request`. The Rust runtime does
    not use `Maximum`, and its client loop stops when the driver reports
    done.
  - The gates below ran after the removal and before the last two edits to
    `src/cluster`, which changed one comment line each in `host.rs` and
    `warehouse.rs`. `ci/native_rust.sh proofs`, `compile`, `quality`,
    `workloads` and `audit` passed; `audit` needs the build directory inside
    the checkout. `runtime` passed on the third run. Run 1 failed in
    `admin::tests::lost_reply_never_reports_clean_abort_or_rebases`, which
    has a 5 ms wall-clock deadline. Run 2 failed in
    `replicated_shards_run_transaction_example` with "no healthy leader".
    Neither path is touched by the change. These gates have no base run.
    A deliberate compile error in `src/cluster/lib.rs` failed the compile
    gate, so the builds were not stale.
  - Not run locally: `components`, `storage`, `masstree_tx`, the full
    `ci/replication.sh`, `srpc`, Miri, the Raft proofs, the sanitizer
    workflow and `scripts/qualify_manager.py`.
  - Left in place: `epoch_admission::complete_request`, which nothing calls
    but which a negative control mutates, and public items that now have
    callers only in tests or none (`Runtime::enabled`, `catalog_tpcc`,
    `raw_proxy`, `route`, `replication_replay`, `warehouse_local`,
    `Catalog::by_name`, `Node::quiesce`).

## Completion evidence

The fresh ASan and TSan gates passed end to end at `7b54fa72e`. UBSan passed
at `f7183cf72`. Between those revisions, changes were limited to documentation,
comments, and archive discovery in the ASan/TSan instrumentation audit. No
application behavior changed. Each gate checked that HEAD and the working
tree remained unchanged throughout its run.

| Gate | Retained evidence | Result |
| --- | --- | --- |
| ASan | `build_native_san_address_05/rust-sto-sanitizer-manifest.txt`, `/tmp/mako-native-rust-sanitizer-address-05.log` | Passed; 92 executables use one instrumented std; compiler hooks, exact quarantine reruns and leak negative control checked. |
| UBSan | `build_native_san_undefined_04/rust-sto-sanitizer-manifest.txt`, `/tmp/mako-native-rust-sanitizer-undefined-04.log` | Passed; 94 executables use one std. Native C/C++ is instrumented; Rust UBSan instrumentation is not claimed. |
| TSan | `build_native_san_thread_05/rust-sto-sanitizer-manifest.txt`, `/tmp/mako-native-rust-sanitizer-thread-05.log` | Passed; 92 executables use one instrumented std; all 38 RocksDB consumers link the pinned, instrumented library. |

Every sanitizer lane passed 334 independent transaction cases, 284 tree cases,
84 adapter cases and 53 runtime cases. Cache qualification also passed: 26
ASan executions, 10 UBSan executions and 12 TSan executions. ASan and TSan
run the Loom models separately without sanitizer instrumentation, as recorded
in the cache reports; these model executions passed.

The earlier checkpoints retain the other completion evidence: all twelve
optimized production programs and their dependency audit; 53 runtime cases
in both debug and release; the workload topology matrix; 83 external Redis
correctness tests; 238 separate C++ storage tests and 1000 fuzz inputs; native
SRPC independence with C++ tools disabled; sharding/host proof gates and
negative controls; and the direct RocksDB/Raft fault, snapshot and restart
scenarios. Clippy, doctests and workflow parsing passed.

Production C++ is limited to the 16 sources in
`cmake/native-storage-sources.txt`, their storage-only header dependencies,
and external RocksDB. SRPC retains its nine pinned C platform bindings and
architecture fiber assembly. Paxos, the C++ application backend and the
SRPC/Raft Rust-to-C++ build paths are removed.

The [retirement map](../developer/native-rust-retirement.md) records the
supported-mode limits: live migration rejects replicated or locally persistent
storage; old C++ WAL import and a new durable distributed coordinator protocol
are outside this migration. Unknown installed outcomes remain fenced. The
completion commit changes only documentation.
