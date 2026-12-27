# Manager and CLI production readiness

Baseline: `d97731411`, pushed to `mako-dev`. This work qualifies the manager
service and its administration CLI for a private cluster network with controlled
operator access. The private-network profile is the working assumption after offering the user
a choice of deployment environments.
Existing SRPC has no TLS or authentication; cluster names identify deployments
and do not authorize callers. Qualification must state its deployment boundary
and supported limits rather than make an unrestricted database-release claim.

## Acceptance plan

1. Harden administrative intent handling. Verify returned receipts against the
   submitted request, preserve saved request files, validate status identity,
   and cover conflicting/malformed replies and uncertain outcomes.
2. Harden transport and automation. Rotate resolved addresses between attempts,
   bound resolver/client resources, add retry backoff, keep operation identity
   unchanged, and test script context selection and cancellation.
3. Harden service operation. Review shutdown and bounded request admission,
   reject queued mutations once shutdown begins, expose useful queue/request
   counters, and test termination and overload without losing durable intent.
4. Supply a deployment runbook and service example covering separate process
   ownership, private listener isolation, local/Raft authority, startup/restart,
   supervision, logs, capacity limits, checkpoint/recovery and upgrades. Verify
   the operational commands against real local and replicated managers.
5. Add a repeatable release qualification entry point. Run new focused tests,
   release-mode manager/CLI process tests and a bounded repeated-operation and
   recovery exercise. Run appropriate runtime regression, lint, boundary and
   proof gates. Record exact results, unresolved limits and component accounting.

Release acceptance requires passing these checks against a fixed source tree.
It does not include production deployment, credential provisioning, benchmark
claims, arbitrary cluster sizes, or portable online database backup/restore.
These require separately defined environments and server contracts.

## Initial audit findings

- `--output` opens with truncation before saved requests/profiles/scripts are
  read, so an overlapping filename can destroy the input needed for retry.
- Registry mutation replies are decoded without comparing the receipt's request
  to the submitted nonce, action and CAS version.
- Status payloads do not validate the returned cluster or inspection API version.
- DNS retries always pick the first address; the cache keeps up to 256 names
  without reclaiming inactive entries.
- Retry pacing is a fixed 100 ms regardless of server load or endpoint count.
- A script's explicit context can inherit the parent endpoint/cluster overrides.
- Manager shutdown currently drains queued commands without a stop-admission
  flag; queued administrative mutations may begin after shutdown is requested.
- Status has no queue occupancy or RPC completion/rejection counters.
- The registry retains complete membership receipts and serializes the whole
  registry. Its wire/log capacity must be measured and documented; durable
  receipts must not be discarded to hide a capacity limit.

## Completion and evidence

All five stages are complete for the private-network manager/CLI profile.
The implementation preserves exact request identity, protects exported files,
rotates DNS answers, bounds CLI resources, rejects queued mutations during
shutdown, supervises manager worker/log failures and exposes local metrics.
Registry changes now reserve envelope capacity before proposal. Durable receipts
remain retained. The operations runbook and systemd template cover the supported
procedure and limits; CI invokes the release qualifier separately from the upper
development gate.

Qualification on 2026-11-28, with the pinned Rust 1.97.1 container:

| Check | Result |
|---|---|
| Focused unit/process regression | 41 cases passed in fresh processes |
| Runtime regression with replication, RocksDB and test hooks | 133 cases passed in fresh processes |
| Strict runtime Clippy, all targets and both engines | Passed with warnings denied for the target package |
| Upper engine-free gate, 32 CPUs | 221 scenarios, 1,610 positive proof obligations and semantic negative controls passed in 162.975 seconds |
| Optimized manager/CLI qualification, 32 CPUs | 51 cases passed in 59.226 seconds, within the 600-second budget |
| Release binary inspection | Admin, manager and RocksDB node help/symbol checks passed; no Masstree symbols; manager reported test hooks disabled |
| Component accounting | JSON ledger, book and logical table in agents.md refreshed |

Release qualification comprised 36 library cases, four CLI process cases, five
production-operation cases and six manager process cases. The separate bootstrap
build took 182.273 seconds and was reported as `built-only`. The debug runtime
suite also covers partition injection, which is intentionally absent from the
production binaries. The [saved report](../testing/manager-production/2026-11-28.json)
records source and binary hashes and local evidence paths. These documentation
results were added after the frozen-tree run; implementation sources did not
change afterward.

During qualification, tests exposed a leading-option `-c` parsing bug, and lint
caught a test type needing an alias. Both were fixed before the passing runtime
run. The release wrapper's container check was corrected to recognize Podman
before the passing release run. No proof or test oracle was relaxed.

The [runbook](../operations/manager.md) defines the remaining deployment boundary:
private listeners and controlled access, finite identity/receipt capacity, no
built-in authentication/TLS, no portable online backup API, and no general
mixed-version guarantee. This is code and release qualification, not an actual
production deployment or a workload/SLO certification. The systemd unit is a
template; its environment-specific installation and backup/restore drill remain
part of deploying the service.
