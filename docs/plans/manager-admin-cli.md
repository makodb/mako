# Manager and cluster administration CLI

Extend the existing `mako_admin` executable. It already exposes positional
migration, registry, replica inspection and data-shard checkpoint commands.
Keep those spellings working while adding a consistent command tree. The daemon
remains a separate process; the CLI uses its SRPC control interface and never
opens live database files.

## Delivery plan

1. Build the command tree using maintained CLI/line-editing crates. Add common
   endpoint/cluster/timeout options, environment defaults, named connection
   profiles, help/version, shell completions, interactive history, command files
   and stdin scripts. Offer table, JSON, JSONL, CSV and TSV output, separated
   diagnostics, predictable exit codes and bounded watch/wait operations.
2. Add read-only manager status and migration inspection contracts. Distinguish
   endpoint liveness from authority confirmed by a fresh log read barrier.
   Expose version, mode, leader/term, applied/committed positions, metadata and
   registry revisions, schema, routes, shard lifecycle, replica membership and
   saved requests. Diagnostics must report unavailable components and failures.
3. Provide named shard add/activate/drain/remove, Raft learner/promote/remove,
   migration begin/status/list/abort, request inspect/apply/wait and manager/data
   checkpoint commands. Reuse existing server-side validation, CAS, durable
   receipts and migration rules. Mutations require stable caller request IDs;
   dry runs produce exact reusable requests. Lost replies remain uncertain.
   Never silently manufacture another nonce or rebase a saved request.
4. Preserve legacy CLI syntax. Keep the CLI's source modules in the node-runtime
   component and build its executable without Masstree. Tests of argument,
   formatting, scripting, timeout and retry behavior use small transport fakes;
   separate process tests exercise the real daemon, including follower status,
   leader failover, wrong cluster, checkpoints and restart. Retain the upper
   proofs and membership/migration regression suites.
5. Document commands, examples, exit status, profiles, capability limits and the
   distinction between checkpoint and backup. Refresh the book, component census
   and agents.md. Record qualification and actual LOC changes.

## Common CLI feature matrix

| Area | Planned behavior |
|---|---|
| Connection | Repeated endpoints, cluster identity, named JSON profiles, environment defaults, explicit deadline |
| Discovery | Help per command, version, generated Bash/Zsh/Fish/PowerShell/Elvish completion |
| Interactive use | Prompt, quoted arguments, completion, history, reconnect by changing profile/options, Ctrl-C and EOF |
| Automation | One command, command string, script file/stdin; fail-fast by default; opt-in continue-on-error with nonzero final status |
| Output | Readable tables, JSON/JSONL, CSV/TSV, output file, timing, bounded watch |
| Inspection | Endpoint status/health, cluster manifest, catalog, routing, shards, replicas, migration history, durable receipts |
| Administration | Logical shard lifecycle, replica membership, migration, checkpoints; request export/replay, dry-run and wait |
| Diagnostics | Health aggregation, configuration checks and a JSON diagnostic report without reading user rows |
| Data access | Existing `mako_client` and RocksDB-compatible Rust API remain the row interfaces; manager CLI displays catalog/routing metadata |
| Server-dependent features | Report the current absence of TLS/RBAC/user management, SQL execution, online configuration changes, remote portable backup/restore and forced transaction cancellation; do not invent client-only implementations |

The feature comparison uses the official
[etcdctl command reference](https://github.com/etcd-io/etcd/blob/main/etcdctl/README.md),
[Redis CLI guide](https://redis.io/docs/latest/develop/tools/cli/) and
[psql guide](https://www.postgresql.org/docs/current/app-psql.html). These inform
CLI ergonomics and operational coverage, not compatibility promises with those
servers. Performance measurement remains separate from this correctness work.

## Delivered

All five stages are implemented. `mako_admin` now provides the command tree,
profiles, interactive shell, scripts, output formats, watch/wait, request export
and replay, and named operational commands described above. The manager exposes
local status (operation 206) and read-only paginated migration history (207).
Read-only history does not record delivery and does not report completion until
participant cleanup finishes. Existing positional syntax remains available.

The implementation uses clap, clap_complete, rustyline and shlex. It reuses the
manager's durable registry, version checks, Raft membership effects and migration
protocol. SRPC connection setup now consumes the caller's deadline as well as
reply waiting. CLI DNS resolution is bounded and never submits RPCs itself.
The CLI is part of node runtime; no new architectural component was added.

### Qualification — 2026-11-28

All builds, executable tests and proofs ran in the configured build container
with Rust 1.97.1. Source files stayed fixed while each check ran.

| Check | Result |
|---|---|
| CLI transport-fake tests | Nine cases passed: parsing/scripts, profiles, JSON/CSV/table output, identical mutation retry, uncertainty, CAS rejection, legacy syntax and replica command translation |
| RocksDB-only daemon CLI integration | Four fresh-process cases passed: inspection/replay/conflicts/checkpoint/restart; scripts/watch/configuration; migration completion/read-only history/data checkpoint; follower status and leader failover |
| Full runtime with `replication,rocksdb-engine,test-hooks` | 119 cases passed in fresh processes, including those CLI cases, the connection-deadline regression, and existing transaction/membership/migration/recovery coverage |
| Strict runtime Clippy | All targets, same features, `--no-deps -- -D warnings`: passed |
| Upper protocol gate | Passed in 228.202 seconds on 32 CPUs: 221 executable scenarios, 1,610 positive proof obligations, and the existing semantic rejection controls |
| Interactive terminal exercise | Prompt, Tab completion, command execution, exit and mode-0600 history passed |
| Standalone CLI build | `runtime-storage` feature, help output and symbol check passed; no Masstree symbols |
| Component census | Generated inventory and both logical tables are current |

The upper report is
`build_docker/upper/runs/20261128T201344-mfuy_er1/report.json`.
Runtime and CLI logs are `build_docker/admin-cli-{runtime,process,unit,clippy,standalone}.log`.
These are local qualification artifacts; the tracked record is this plan.
Performance benchmarks were not run.

The component census and both logical tables were refreshed. Node runtime grew
by 2,770 Source LOC and 3,434 Total LOC; sharding gained 43 Source/Total LOC for
read-only inspection and its proven accessors. The tooling accounting group grew
by five Total LOC. There are still eleven implementation components.
