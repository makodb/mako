# Masstree snapshot writer counters

Ordinary row writers no longer acquire the snapshot registry's metadata mutex.
Each native owner selects one of 64 aligned counter groups. A writer retains
that group's ownership handle, avoiding the global registry's shared reference
count. Colliding owner IDs share counts conservatively. View IDs, catalog cuts
and retention pins still use the registry mutex.

Capture and installation use a shared atomic gate. Capture closes admission,
checks every installation count, reads the native publication clock and sets the
retention floor before reopening admission. An installer announces itself before
checking that gate. Sequentially consistent operations prevent both sides from
missing the other's announcement. A writer waits through a capture instead of
returning a transient failure after an irrevocable commit decision.

Confirmed physical completion releases the counts. Abandoning an installation
retains them and fences the domain. Capture and final-pin callback panics also
fence it. Snapshot facts sum writer counts before loading the native publication
clock, with checked arithmetic and fence checks. Native row versions, retention
history, the ABI and distributed transaction contracts are unchanged.

## Qualification

The change is based on `cdee5b37695f561fddd20d32872aa9c7fe435a68` and has
implementation tree `b51ce8a6c9bb339cf7b6cf962ba36a0565ac8fad`. Only the
two Rust row ownership files change. The source patch matches both the benchmark
candidate and the sanitizer campaign.

- All 13 registry policy cases pass, including five new histories for independent
  owners, capture paused before floor publication, unwind fencing and overflow.
  The complete adapter/storage run passes 86 cases in fresh processes. Strict
  Clippy passes for the affected adapter and storage packages.
- Masstree SQL run `20261130T023223-U4EjRn` passes all 66 native histories,
  six SQLite differential cases, all 70 linked KV histories and strict Clippy.
  This is a complete KV run against the final source.
- CLI run `20261130T024108-7VpmXy` passes one unit case, 11 process histories
  with hooks, ten production histories, strict Clippy and dependency checks.
- The focused ASan campaign passes all 110 engine, adapter and runtime-storage
  cases. It instruments all 16 native sources, first-party Rust and a rebuilt
  standard library using pinned nightly `2026-08-12` and external Clang 22.
  The audit finds one Rust standard-library identity in all 23 executables.
  Leak detection remains enabled except for the existing exact quarantine cases.

TSan built an instrumented native archive and Rust standard library, but the
container's address layout prevented startup before test enumeration. Eight diagnostic starts all
returned the same incompatible-layout error. The container cannot implement the
requested personality change. This supplies no race result. The focused ASan
scope excludes application runtime, Rocks and SQL process sanitization; the full
sanitizer campaigns remain open. Production CI, quarantine and suppression lists
are unchanged.

## Measured effect

The release comparison uses a frozen `cdee5b376` baseline and the same native
ABI 7 archive for both builds. Each worker updates its own row one million
times, validates each old value and checks the final value. The retained-view
variant also checks that the old values remain zero. Three alternating runs
per configuration use CPUs 40 through 47. No other task builds or tests ran
during measurement; the host was not reserved exclusively.

| Writers | Retained view | Baseline operations/s | New operations/s | Ratio |
| --- | --- | ---: | ---: | ---: |
| 1 | No | 1,426,542 | 1,475,691 | 1.034 |
| 1 | Yes | 1,227,437 | 1,228,761 | 1.001 |
| 4 | No | 3,581,908 | 4,697,452 | 1.311 |
| 4 | Yes | 3,571,543 | 4,081,731 | 1.143 |
| 8 | No | 1,303,445 | 3,229,855 | 2.478 |
| 8 | Yes | 2,093,141 | 3,282,836 | 1.568 |

These are medians. Eight writers still perform worse than four. The shared
native publication counter remains a candidate for further profiling; this
measurement does not isolate its cost or establish SQL throughput.

The [artifact manifest](masstree-writer-lanes-logs.sha256) records 183 files under
`/var/tmp/mako-turso-sql-build`, mounted as `/build` in the container. It includes
source hashes, raw measurements, commands, complete SQL/CLI logs, ASan cases
and the failed TSan startup diagnostics. The next compatibility work adds
MEMORY journal policy after checking its SQLite lifecycle. Runtime policy
switching, OFF, distributed SQL recovery and the broader compatibility inventory
remain open.
