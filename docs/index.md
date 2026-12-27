# Current native Rust implementation

Start with the [repository README](../README.md), [development guide](developer/development.md)
and [source retirement mapping](developer/native-rust-retirement.md). Older entries below
include historical architecture and experiment reports; their C++ build instructions
do not describe the current production path.

# Mako Documentation

Welcome to the Mako documentation.

---

## Documentation Structure

| Section | Description |
|---------|-------------|
| [Getting Started](#getting-started) | Installation, setup, and first steps |
| [Architecture](#architecture) | System design and components |
| [Configuration](#configuration) | YAML configuration reference |
| [Developer Guide](#developer-guide) | Development setup and internals |
| [RPC Framework](#rpc-framework) | RPC system documentation |
| [Persistence](#persistence) | Storage and disk persistence |
| [Performance](#performance) | Profiling and benchmarking |
| [Migration](#migration) | Inline-Rust DSL conversion, RustyCpp, and Raft migration docs |
| [Development Plans](#development-plans) | Active development plans |
| [Reference](#reference) | Analysis and reference docs |
| [Testing](#testing) | CI and code review |
| [Troubleshooting](#troubleshooting) | Common issues and solutions |

---

## Getting Started

- **[Introduction](getting-started/introduction.md)** - What is Mako and its capabilities
- **[Quick Start](getting-started/quickstart.md)** - Get up and running in 10 minutes
- **[Installation](getting-started/installation.md)** - Step-by-step installation for Debian/Ubuntu
- **[Concepts](getting-started/concepts.md)** - Fundamental concepts: shards, replicas, transactions
- **[Use Cases](getting-started/use-cases.md)** - When and how to use Mako
- **[Docker Setup](getting-started/docker.md)** - Running Mako in Docker containers
  - [Docker Verification](getting-started/docker-verification.md)

---

## Architecture

- **[Architecture Overview](architecture/overview.md)** - High-level system architecture
- **[S3 storage for the working database and journal](architecture/rocksdb-s3.md)** — Independent SST placement, local recovery and portable checkpoints.
- **[Client-Server Architecture](architecture/client-server.md)** - Client-server design
  - [Client-Server Roadmap](architecture/client-server-roadmap.md)
- **[Multi-Shard Single Process](architecture/multi-shard.md)** - Running multiple shards in one process
- **[Design Principles](architecture/design-principles.md)** - Core design philosophy and principles
- [MongoDB 8.0 compatibility plan](architecture/mongodb-8-plan.md) - Implementation stages, compatibility gaps, and verification
- **[Rust STO Paper / Whitepaper](architecture/rust-sto.md)** - Paper-style narrative following the original EuroSys 2016 STO paper, plus current implementation contracts and evaluation
- **[Speculative 2PC](architecture/speculative-2pc.md)** - Speculative two-phase commit protocol
- **[Sharding and Range Migration Design](architecture/sharding-migration.md)** - End-to-end protocol, transaction integration, storage requirements, recovery, and implementation status
  - [Live Native Sharding](mako-book.md#data-migration-protocol-live-native-sharding) - Production integration and operational boundaries
  - [Specification and Verification](../tla/mako/README.md#native-rust-correspondence) - Ghost-log correspondence, guarantees, and trusted embedding contracts

---

## Configuration

- **[Configuration Reference](configuration/config.md)** - Complete YAML configuration options

---

## Developer Guide

- **[Development Setup](developer/development.md)** - Setting up development environment
- **[Coroutines & Reactor](developer/coroutines.md)** - Understanding SRPC's async model
- **[Fiber API](developer/fiber-api.md)** - Fiber API documentation
  - [Fiber API Refactoring](developer/fiber-api-refactoring.md)
- **[Transport Backend](developer/transport-backends.md)** - The srpc/rpc transport layer
  - [Transport Stop Fix](developer/transport-stop-fix.md)
- **[C++ Multicore Optimizations](developer/cpp-multicore-optimizations.md)** - CPU optimization techniques
- **[Storage Interface](storage-interface.md)** - The DSL-authored `OrderedIndex` trait layer and its backends
- **[RocksDB Interface](rocksdb_interface.md)** - Mako's RocksDB-compatible `ITable`/`IDatabase` API

---

## RPC Framework

- **[RPC Overview](rpc/overview.md)** - SRPC RPC framework guide
- **[RPC API Reference](rpc/api.md)** - RPC reliability API reference
- **[RPC Reliability](rpc/reliability.md)** - RPC reliability mechanisms
  - [Reliability Plan](rpc/reliability-plan.md)
  - [Safety Plan](rpc/safety-plan.md)
- **[RPC Migration Guide](rpc/migration-guide.md)** - Migrating to new RPC interface
- **[RPC Benchmarking](rpc/benchmark.md)** - RPC benchmarking setup

### RPC Implementation Plans

| Phase | Documents |
|-------|-----------|
| Phase 1 | [Connection State](rpc/phase1_connection_state.md), [Auto Reconnect](rpc/phase1_auto_reconnect.md), [Circuit Breaker](rpc/phase1_circuit_breaker.md), [Reconnect Policy](rpc/phase1_reconnect_policy.md) |
| Phase 2 | [Request Queue](rpc/phase2_request_queue.md), [Request Buffering](rpc/phase2_request_buffering.md), [Timeout Retry](rpc/phase2_timeout_retry.md) |
| Phase 3 | [Heartbeat](rpc/phase3_heartbeat.md), [Metrics](rpc/phase3_metrics.md), [Validation](rpc/phase3_validation.md) |
| Phase 4 | [Graceful Shutdown](rpc/phase4_graceful_shutdown.md), [Restart Detection](rpc/phase4_restart_detection.md) |
| Phase 5 | [Health Pool](rpc/phase5_health_pool.md) |
| Phase 6 | [Callbacks](rpc/phase6_callbacks.md), [Error Types](rpc/phase6_error_types.md) |
| Phase 7 | [Unit Tests](rpc/phase7_unit_tests.md), [Integration Tests](rpc/phase7_2_integration_tests.md) |

---

## Persistence

- **[Disk Persistence](persistence/disk_persistence.md)** - RocksDB persistence with callback implementation
- **[Table Allocation](persistence/table-allocation.md)** - Memory allocation strategies

---

## Performance

- **[Profiling & Plotting](performance/profiling.md)** - CPU profiling, memory analysis, and plotting
- **[Rust STO TPC-C PGO](performance/sto-tpcc-rust-pgo.md)** - Reproducible two-pass Rust-staticlib PGO build
- **[CPU Throttling](performance/cpu_throttling.md)** - CPU throttling for scaling tests
  - [CPU Limiting Plan](performance/cpu_limiting_plan.md)

---

## Migration

### Rust Conversion (Inline-Rust DSL)

**Start here.** New code is authored in Rust, not hand-written C++ (`CLAUDE.md`, "Rust first"). Which doc answers which question:

| Question | Doc |
|---------|-------------|
| How do I convert a C++ class to the DSL? What does the transpiler choke on? | **[Porting C++ to an Inline-Rust DSL](porting-cpp-to-rust-dsl.md)** - the canonical field guide: shape the C++ first (§3), per-class recipe (§4), clearing blockers (§5), build/verify/commit loop (§6), and a numbered ledger of dated per-case findings (§8) |
| The DSL resists - fix the transpiler, reshape the code, or defer? | [Migration Policy](dev/srpc_migration_policy.md) governs `src/srpc` (fix the translator → rewrite the call site → external C); field guide §5 gives the general reshape-first trade-off |
| What is converted, what is left? | `python3 scripts/srpc_handwritten_census.py --files` - the measurement of record. The build's source gate runs that script (`srpc_goal0_source_gate` in `src/srpc/CMakeLists.txt`, a dependency of the `srpc` target, via `scripts/tests/test_extract_srpc_rust.py`); `--files` adds the per-file remainder - 168 hand-written lines across 9 production files, measured 2026-09-17 · [srpc Decl Inventory](srpc-inventory.md) for the narrative · [Goal 0 Completion Plan](dev/goal0_completion_plan.md) for plan and disposition - date-check its ratchet heading before quoting a count from it |
| How do I regenerate / drift-check a block? | `scripts/srpc_dsl_check.sh` for `src/srpc`; `scripts/regen_storage_dsl.sh` for the storage and cluster headers (see Storage Interface under [Developer Guide](#developer-guide)) |
| Is it a known transpiler limitation? | `third-party/rusty-cpp/docs/KNOWN_LIMITATIONS.md` · `third-party/rusty-cpp/docs/annotation_reference.md` - but re-test before believing one: field guide §8.45 gives the heuristic for which stated limitations have gone stale |

Earlier DSL trackers: [Conversion Tracking](dev/srpc-dsl-conversion-tracking.md) and [Goal 0 Burndown](srpc-goal0-burndown.md) both mark themselves superseded by the completion plan above; [Manual-C++ Burndown Plan](TODO-rusty-rewrite.md) states its baseline at rusty-cpp `63f56ac`.

### RustyCpp Memory Safety (Annotations & Smart Pointers)

The plans below are the `@safe`/`@unsafe` borrow-checker and smart-pointer track (`shared_ptr` → `rusty::Arc`), not the inline-Rust DSL above.

- **[Migration Overview](migration/rustycpp/overview.md)** - Master RustyCpp migration plan
- **[Safety Roadmap](migration/rustycpp/safety-roadmap.md)** - 5-phase safety roadmap
- **[SRPC Migration](migration/rustycpp/srpc-migration.md)** - SRPC-specific migration
- **[Safety Conversion](migration/rustycpp/safety-conversion.md)** - Safety conversion details
- **[SRPC Unsafe Blocks](migration/rustycpp/srpc-unsafe-blocks.md)** - SRPC unsafe code documentation
- **[Reactor RefCell](migration/rustycpp/reactor-refcell.md)** - Reactor RefCell migration
- **[Reactor Unsafe Blocks](migration/rustycpp/reactor-unsafe-blocks.md)** - Reactor unsafe code
- **[Raft Migration](migration/rustycpp/raft-migration.md)** - Raft-specific migration
- **[Masstree Migration](migration/rustycpp/masstree-migration.md)** - Masstree migration plan

### Raft Migration (Paxos to Raft)

- **[Git History](migration/raft/git-history.md)** - Every commit of the Raft conversion, verification and disk persistence work

---

## Development Plans

### Storage and recovery

- [Log-centric storage roadmap](plans/log-centric-storage.md) — M1–M9 simulation milestones and deferred live-provider checks.
- [S3 simulation results](testing/s3-simulation/README.md) — Reproduction, fault coverage and benchmark data.
- [S3 simulation runbook](operations/s3-simulation.md) — Enrollment, cutover, recovery, rollback and cleanup.
- [RocksDB-Cloud compatibility experiments](testing/rocksdb-cloud-compatibility/README.md)
  — Port changes, cold reopen results and remaining recovery gaps.

### Rust transaction cache

- **[Silo-to-Mako transaction-cache roadmap](plans/rust-mako-transaction-cache.md)** — keep C++ Silo behind a C ABI first, add local transactional durability, port distributed Mako, then replace the local engine with native Rust.

### Rust STO + RocksDB + Raft

- [Feature Plan](plans/rocksdb-raft-mode.md) — Reuse Rust STO with a direct RocksDB
  adapter and Raft; no Masstree/Mako cache or distributed transactions.

### Config Node System

- **[Overview](plans/config-node/overview.md)** - Configuration persistence master plan
- [Task 1](plans/config-node/task1.md) | [Task 2](plans/config-node/task2.md) | [Task 3](plans/config-node/task3.md) | [Task 4](plans/config-node/task4.md) | [Task 5](plans/config-node/task5.md)

### Log Persistence & Recovery

| Phase 1: Log Storage | Phase 2: Recovery | Phase 3: Snapshots | Phase 4+ |
|---------------------|-------------------|-------------------|----------|
| [Interface](plans/log-persistence/phase1_1_log_persistence_interface.md) | [Recovery Manager](plans/log-persistence/phase2_1_recovery_manager.md) | [Snapshot Interface](plans/log-persistence/phase3_1_snapshot_interface.md) | [Pre-vote Protocol](plans/log-persistence/phase4_1_prevote_protocol.md) |
| [RocksDB Backend](plans/log-persistence/phase1_2_rocksdb_log_backend.md) | [Log Replay](plans/log-persistence/phase2_2_log_replay.md) | [Snapshot Format](plans/log-persistence/phase3_2_snapshot_format.md) | [Chaos Engineering](plans/log-persistence/phase7_4_chaos_engineering.md) |
| [Raft Integration](plans/log-persistence/phase1_3_raft_integration.md) | [Uncommitted Entries](plans/log-persistence/phase2_3_uncommitted_entries.md) | [Snapshot Storage](plans/log-persistence/phase3_3_snapshot_storage.md) | |
| [Paxos Integration](plans/log-persistence/phase1_4_paxos_integration.md) | [State Machine Recovery](plans/log-persistence/phase2_4_state_machine_recovery.md) | [Log Compaction](plans/log-persistence/phase3_4_log_compaction.md) | |

### Client-Server Unification

- [Unify Interface](plans/client-server/unify_client_server_interface_plan.md)
- [Unify Mode](plans/client-server/unify_client_mode_plan.md)
- [Unify DB Interface](plans/client-server/unify_db_interface_plan.md)
- [CI Test Plan](plans/client-server/client_server_ci_test_plan.md)
- [Evaluation](plans/client-server/client_server_evaluation.md)
- [Test Client Service](plans/client-server/test_client_service_plan.md)
- [Legacy API Removal](plans/client-server/legacy_api_removal_plan.md)

### Issue Fixes

- [Fix Commit/Rollback](plans/issues/fix_commit_rollback_plan.md)
- [Fix Txn ID Collision](plans/issues/fix_txn_id_collision_plan.md)
- [Node Crash Replication](plans/issues/node_crash_replication_plan.md)
- [Shard Crash Reboot](plans/issues/shard_crash_reboot_plan.md)
- [Transaction Timeout](plans/issues/txn_timeout_plan.md)
- [Leader Shutdown Hang](plans/issues/leader_shutdown_hang.md)

---

## Reference

- **[Function Dependencies](reference/function-dependencies.md)** - Function dependency analysis
- **[Naming Conventions](reference/naming-conventions.md)** - Codebase naming conventions
- **[TPC-C Sharding](reference/tpcc-sharding.md)** - TPC-C benchmark sharding behavior
- **[Event Rename Plan](reference/plan_event_rename.md)** - Event class renaming plan
- **[Glossary](reference/glossary.md)** - Terms and definitions
- **[Project Status](status.md)** - Per-component production-readiness assessment (2026-04-13)
- **[User Manual](user-manual.md)** - End-user guide: install, build, run, configure, operate
- **[Resharding Survey](reference/resharding-survey.md)** - How eight production systems handle resharding
- **Working notes**: `docs/dev/` holds 37 per-task design notes and plans (transpiler crashes, Marshal/serde, Raft designs, CI fixes); only the few linked from this page are indexed here - grep the directory for the rest

---

## Testing

- **[Judge System](testing/judge.md)** - Judge system documentation
- **[Commit Reviews](testing/commit_reviews.md)** - Code review guidelines
- **[Hourly CI Check](testing/hourly_ci_check.md)** - CI check procedure

---

## Troubleshooting

- **[Troubleshooting Guide](troubleshooting/guide.md)** - Common issues and solutions

---

## Archive

Legacy documentation kept for reference:

- [Build (Legacy)](archive/build-legacy.md) - Deprecated Python 2 build system
- [Run (Legacy)](archive/run-legacy.md) - Deprecated run.py scripts
- [EC2 (Legacy)](archive/ec2-legacy.md) - Deprecated AWS deployment
- [Docker Build Success](archive/DOCKER_BUILD_SUCCESS.md) - Historical build verification
- [README Janus](archive/README-janus.md) - Original Janus project quick start
- [New Config Format](archive/NEW_CONFIG_FORMAT.md) - Configuration format migration guide
- [RocksDB Guide](archive/RocksDB_Guide.md) - RocksDB API reference and usage patterns

---

## Comprehensive Guides (Books)

- **[Mako Book](mako-book.md)** - Complete developer guide to the Mako transactional datastore
- **[Raft Book](raft-book.md)** - Detailed guide to Raft consensus implementation in Mako
- **[SRPC Book](srpc-book.md)** - Technical guide to the SRPC/RPC framework
- **[Masstree Book](masstree-book.md)** - Developer guide to the Masstree in-memory storage engine

---

## Additional Resources

### Papers & Publications

- [OSDI'25 Paper](https://www.usenix.org/conference/osdi25/presentation/shen-weihai) - Mako: Speculative Distributed Transactions with Geo-Replication

### Community

- [GitHub Repository](https://github.com/makodb/mako)
- [Issue Tracker](https://github.com/makodb/mako/issues)

---

*Last updated: August 2026*
