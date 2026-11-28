# Operating the manager and administration CLI

This release profile covers `mako_manager` and `mako_admin` on a private cluster
network with controlled operator access. Managers use RocksDB journals and run
as separate processes without Masstree. Data shards retain their own transaction
and storage responsibilities. See the [book](../mako-book.md#standalone-cluster-manager)
for topology and configuration, and the
[CLI reference](../mako-book.md#manager-and-cluster-administration-cli) for commands.

SRPC provides no authentication, TLS or RBAC. The `--cluster` string checks
deployment identity; anyone who can reach a listener can submit requests with
that string. Restrict manager control, Raft and data-shard listeners through the
deployment's firewall and network policy. Do not expose them to an untrusted
network. CLI profile and request files contain operational intent, not access
credentials. This profile does not qualify the entire database for a particular
workload, availability SLO, or machine/storage configuration.

## Build and qualification

The [2026-11-28 qualification record](../testing/manager-production/2026-11-28.json)
passed 51 release cases in 59.226 seconds on 32 CPUs. The separate runtime suite
passed 133 cases; the upper gate passed 221 scenarios and 1,610 proof obligations.
These results qualify the recorded source and binaries, not future revisions.

Run these commands inside the development container, using the pinned toolchain:

```sh
# Compile dependencies separately from the timed qualification run.
python3 scripts/qualify_manager.py --bootstrap --cpus 32 --seconds 1800
python3 scripts/qualify_manager.py --cpus 32 --seconds 600
```

The script builds release binaries with `logging,rocksdb-engine`, without
Masstree or test hooks. It runs unit cases and the `admin`, `admin_production`
and `manager` process suites in fresh processes. Tests exercise two logical
shards, three-replica groups, CLI replay/conflicts, data migration, replica
replacement, manager leader loss, overload, signals, checkpoint/restart and
stopped-manager restore. The partition fault-injection suite runs separately
with test hooks enabled. A 20-cycle exercise repeatedly adds/removes unused
shards, replays exact requests, and crashes/restarts the manager after checkpoints.
It is a regression exercise, not a long-duration soak or throughput benchmark.

Logs and `report.json` go under `$BUILD_DIR/manager-release/runs`, defaulting to
`build/manager-release/runs`. The report records the source fingerprint, compiler,
enabled features, test count, elapsed time and binary hashes. A bootstrap report
says `built-only` and does not pass qualification. No source edits are allowed
during a run. Keep the report and deploy the binaries with the recorded hashes.
Run runtime regressions, strict Clippy and the upper protocol proof gate before
releasing changed protocol/runtime code. Performance measurement remains a
separate weekly/manual task.

## Initial start and supervision

1. Allocate a dedicated service account, private listeners and persistent local
   storage. Each manager replica needs its own directory and immutable replica
   identity. Do not share a writable RocksDB directory between processes.
2. Prepare the manager JSON with the intended manifest, cluster and endpoints.
   Run `mako_admin config validate /etc/mako/manager.json` to
   check it offline. Config validation does not create directories or bind ports.
3. For the first initialization only, set `create: true` and launch
   `mako_manager --config /etc/mako/manager.json` in the foreground. A local
   manager should announce `MAKO_MANAGER_READY`; a Raft replica announces
   `MAKO_MANAGER_LISTEN` even while it is a follower or waiting for quorum.
4. Stop the initialized process with SIGTERM and change the config to
   `create: false`. Restarting with `create: true` deliberately rejects an
   existing journal. Reopening with `create: false` rejects missing or invalid
   storage; never change it back to create to bypass recovery errors.
5. Install the [systemd example](../../config/systemd/mako-manager.service),
   adapting its paths. It expects `/usr/local/bin/mako_manager`,
   `/etc/mako/manager.json`, and a directory under `/var/lib/mako-manager`.
   Config and binaries should be administrator-owned. Give the service account
   read access to its config, for example mode 0640 with group `mako`, and write
   access only to its state directory. The example's stop deadline is
   45 seconds. Check it on the deployment filesystem before enabling restart.

The example is a deployment template; process tests exercise SIGTERM and crashes,
not a running systemd installation. `Type=simple` means process startup, not
authoritative readiness. Configure readiness checks against CLI health/status.
For Raft, start enough correctly configured replicas to form a quorum and retain
the same bootstrap identity on restart. Manager Raft membership is configured
at bootstrap; `replica` commands change data-shard groups, not manager voters.

SIGTERM closes administrative admission. An operation already admitted may
finish; queued operations are rejected and must be reconciled or retried using
their original IDs. The daemon waits for owned workers and storage shutdown.
Terminal control-worker or durable-log failures exit nonzero so the supervisor
can restart from durable state. Losing quorum alone leaves the replica running.
Release binaries abort on panic, which also produces a nonzero exit. Inspect
stderr/journal output and retained configs before repeated restarts; disk-full,
permission and corruption failures require operator action.

## Health and metrics

```sh
mako_admin --context prod --format json status
mako_admin --context prod --format json health
mako_admin --context prod --format json metrics
mako_admin --context prod --format jsonl metrics --watch-ms 1000
mako_admin --context prod --format json diagnostics --output incident-001.json
mako_admin --context prod --format json shard list
```

Status is per configured endpoint. A healthy follower is not an authoritative
leader. Health requires an available ready authority and reports failed
configured endpoints; failure of one endpoint is distinct from complete quorum
loss. Discovery and mutation requests still require the manager's authority
checks. Metrics report local liveness even under a full control queue and do not
establish quorum, durable progress or readiness.

Metrics API version 1 contains `accepting`, `worker_alive`, `queue_capacity`,
`queued`, `active`, `accepted`, `rejected`, `completed`, `failed` and `test_hooks`.
The control queue holds 64 pending operations and one active operation.
`accepted` counts enqueues, `completed` counts executed operations, `failed`
counts failed executions or worker unwind, and `rejected` counts requests denied
admission, including queued requests rejected at shutdown. Metrics requests
bypass the queue and do not count themselves. Counters reset on process restart;
fields are independent atomic observations, not a consistent transaction
snapshot. Export these JSON records to the deployment's monitoring system;
there is no built-in HTTP/Prometheus listener.

Alert on loss of a ready authority, terminal failure, unexpected enabled test
hooks, sustained queue saturation/rejections, stalled committed/applied progress,
or disk-space pressure. Poll at a modest interval. CLI retries use bounded
exponential backoff with jitter, rotate DNS IPv4 answers and retain the same
request identity. Per CLI session, DNS work and cached connections are bounded
at 256 entries. A long shell session that touches more healthy addresses may
need a fresh session. These bounds are not a server connection admission limit.

## Durable intent and capacity

Save mutations with `--request-out` before submission. After exit 5, inspect
`request show CLIENT:SEQUENCE` or replay the exact saved file with `request apply`.
Do not generate a replacement ID or silently update its expected registry
version. Exit 6 after acceptance means still pending or unhealthy, not aborted.
Ctrl-C cannot cancel a mutation already submitted. Receipt validation checks the
exact nonce, action and expected version before the CLI reports success.

`--output` and `--request-out` require new files and use mode 0600 on Unix.
An existing file, hard link or symlink is rejected before it can be truncated.
Choose a new incident/request filename for each export. Shell redirection such
as `> file` is outside this protection. Scripts may select `--context` or
`--config` per command without inheriting another deployment's parent endpoint
or cluster override. Environment overrides still follow normal precedence.

Permanent logical IDs cannot be reused; `next_id * workers` must not exceed 256.
Workers per shard are limited to 64. Replica endpoint directories also retain
identities and are bounded. The whole registry, including receipts, is sent and
logged as one value. It must fit within 4 MiB minus 1 KiB of envelope reserve.
`shard list` reports `encoded_bytes`, `wire_limit_bytes` and `retained_receipts`.
Monitor size and plan capacity before it approaches the limit. A change that
would exceed the bound fails before proposal and retains all existing receipts.
Checkpoints compact the journal but do not remove receipt history or recycle
shard IDs. There is no receipt garbage collector in this release. Migration
history and disk use also grow; checkpointing is not a retention policy.

These are protocol ceilings, not tested scale or performance claims. The release
suite qualifies small local/private clusters; a deployment with hundreds of
shards, long administrative histories or heavy churn needs its own scale tests.

## Checkpoint, recovery and upgrades

`checkpoint manager` and `checkpoint shard ID` compact their respective recovery
logs. They do not create a portable online backup. Keep the full state directory,
configuration, identity and binary version together. For a cold backup, quiesce
writes and administrative changes, resolve outstanding work, stop the participating
processes, and copy the complete consistent set of directories. Rehearse restore
into isolated endpoints before relying on the backup. The release test checks a
stopped local manager copied to another directory and reopened immediately with
the same identity; it does not prove arbitrary cross-node snapshot consistency.

Do not restore an old manager snapshot alone against newer live shards. Ownership,
registry and transaction history must agree. Recover a failed Raft replica using
the surviving group and the existing journal/snapshot recovery path where
possible. Never delete uncertain transaction history or prepared protection to
make a service healthy. Diagnose a damaged state directory from a preserved copy.

Before an upgrade, retain qualified binaries, configs and a tested recovery
procedure. Verify format/protocol compatibility for the exact revisions involved;
there is no general mixed-version or downgrade promise. This change adds an
independent metrics operation and leaves the existing status encoding unchanged.
Upgrade the server before relying on the new metrics command. Change one replica
at a time while retaining quorum only when that version pair has been qualified.
Do not launch an old binary on state written in an unsupported newer format.
