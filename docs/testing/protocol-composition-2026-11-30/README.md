# Protocol composition proof qualification

Final status: all seven extensions are qualified under the documented component
contracts. The [plan](../../plans/protocol-composition-proofs.md) records acceptance,
and the [contracts](../../developer/upper-layer-contracts.md) identify assumptions
and production correspondence. Batch 13 is the final qualification; earlier
partial-batch limitations below describe their state at that time.


The [plan](../../plans/protocol-composition-proofs.md) remains in progress.
These results qualify individual batches, not all seven planned proof areas.

## Batch 1: journal transitions and durable history

Base revision: `8fbd65013`, with the source hashes recorded in
`batch-1-report.json.gz`. Run in the development container on 2026-11-30,
Rust 1.97.1 and pinned Verus `0.2026.08.02.b677dd5`.

`python3 scripts/upper_check.py --cpus 32` passed in **214.175 seconds**, within
the unchanged 300-second deadline. Results:

- 60 STO decision/history obligations verified, zero errors.
- 1,516 sharding, 40 host-core, 10 historical coordinator and one Raft retention
  obligations verified, zero errors.
- 180 distributed STO, 21 workspace and 29 sharding tests passed.
- All semantic controls rejected the intended incorrect implementations. Eight
  new controls cover journal intent/decision immutability, duplicate effects,
  reject-all behavior, coordinator authority, all-prepared Commit and completion
  before acknowledgement.
- Dependency, source correspondence and pinned-library audits passed.

The production journal now calls the verified transition implementation. The
history theorem establishes agreement and at-most-once exact-intent publication
for arbitrary finite histories, including crash/lost-reply stuttering. Replay
determinism proves restoration from a complete checkpoint and contiguous committed
suffix, and preservation of saved terminal decisions.

These are conditional composition theorems. Atomic persistence, exact payload
validation/serialization, fixed participant identity, coordinator all-Yes evidence
and authoritative completion delivery remain explicit adapter obligations. This
batch does not prove the complete ordinary-Rust coordinator/adapter implementation,
physical RocksDB behavior, reconstructed locks, or general OCC serializability.

Two added Rust regressions exercise encoded/restored journal entries: committed
rows and deletion tombstones emit only once after a lost completion reply, and an
abort tombstone rejects delayed Prepare/Commit. The focused suites passed 12 cases.

The first full-gate attempt stopped at the source audit because explicit SMT
`#[trigger]` annotations were not allowlisted. The audit now accepts only the bare
trigger annotation, which does not change executable item selection. Additional
audit controls reject conditional attributes after triggers, trigger arguments
and external bodies. The failed attempt is retained in `batch-1-initial-report.json.gz`.

## Batch 2: epoch accounting and range exclusion

`python3 scripts/upper_check.py --cpus 32` passed in **255.897 seconds**, within
the unchanged deadline, at the snapshot in `batch-2-report.json.gz`. There are
83 verified STO obligations, with unchanged positive results and test counts in
the other components. Nine additional semantic controls reject lost epoch pins,
incorrect drain boundaries, admission after a cut, migration before drain,
prepared-pin release, guard-drop release and reset with live I/O.

Production now uses the verified `BTreeMap` epoch implementation and range
admission/I/O decisions. The history theorem establishes exclusion and lifetime
properties under the host contracts documented in
[upper-layer contracts](../../developer/upper-layer-contracts.md#migration-range-lock-contract).
The six existing range/race scenarios and two epoch unit cases also passed as
focused development checks. The real common-log contract passed in a fresh native
process against MemoryLog, LocalLog and ReplicatedLog; see `native-log-contract.log.gz`.

An intermediate compile failed because a proof-only `vstd::std_specs` import was
outside the erased proof context. The final implementation references those
symbols only in ghost expressions; both Verus and ordinary Cargo compilation
pass. A proof pass alone is not sufficient qualification.

## Batch 3: executable coordinator and durable coverage

The complete upper gate passed in **232.646 seconds**, within the unchanged
300-second deadline, at `batch-3-report.json.gz`. All 94 STO obligations passed,
along with the existing component proofs, tests and semantic controls. Six new
mutants catch omitted locks/prepares, Commit after a No vote, cleanup after an
unknown decision, abandoned completion and withheld successful acknowledgement.
Independent STO mutants now run in at most four processes within the same CPU
and wall-time budget; every result is still required.

The production adapter now calls the verified `driver::coordinate` loop. The
proof covers every loop, callback ordering, early cleanup, unknown decisions and
completion acknowledgement. Coverage lemmas connect its named participant sets
to the durable journal history under the explicit adapter contracts. Five native
regressions passed in fresh processes: cross-shard commit, point/absence/scan
write skew, durable prepared restart, frozen intent/pin retention and saved-Commit
recovery after listener teardown. See `native-driver-contract.log.gz`.

Strict STO Clippy and 18 focused protocol tests also passed. An initial native
invocation omitted the native-link exports after a preceding development proof
failed; it failed at linking and is not evidence of a passing test. The qualified
run used the required exports and executed all five selected cases.

## Batch 4: OCC serializability and migration composition

The complete gate passed in **172.819 seconds** on 32 CPUs. It verified 104 STO
obligations and 1,627 sharding obligations (including the canonical STO modules
imported only for proof composition). All existing tests, component proofs and
negative controls passed. Six OCC mutants reject missing barrier/lock/version
validation, overlapping write locks, stale versions and omitted absent keys.
Two bridge mutants reject incomplete pin coverage and omitted absent-key holds.

The OCC theorem constructs a permutation containing every committed transaction
once and proves all external observations see the latest preceding writer. Its
explicit storage contract covers frozen sets, exclusive retained locks, exact
versions and full predicates. A positive witness includes an unbounded predicate
and an uninstalled committed row. The migration bridge derives the existing
selected-key drain predicate from epoch/pin coverage and proves certified
migration paths preserve logical values and writer provenance.

The first gate attempt passed positives but rejected the two bridge controls as
inconclusive because Verus exceeded its resource limit. The final proof factors
pin coverage into a separate lemma; the same mutations now cause semantic
postcondition failures, without verifier-budget changes. The failed report and
logs remain in `batch-4-initial-*.gz`.

Three native cases passed: callback scope binds shard/range/lifetime and migration
copies in both directions between RocksDB and Masstree. Strict STO Clippy also
passed. This does not verify the concrete engines, mutex/affine implementation,
payload codecs or transport. Those remain the contracts listed in the book.

## Batch 5: weak HLC historical reads

The full gate passed in **202.659 seconds**, with 108 STO, 1,631 combined
sharding and 12 historical version-policy obligations. Seven new history mutants
and four historical-admission mutants failed semantically. The RocksDB wrapper
executes the verified HLC comparison, replay compatibility and installation
policies. Its history proof remains a separate component target: the upper gate
checks the source without compiling or linking RocksDB.

The native history component's two tests passed (late arrival, replay conflict,
tombstones and checkpoint recovery). Three API/runtime cases passed in fresh
processes: historical Prepare/write refusal and read-only snapshots on each
engine. Strict STO and RocksDB-wrapper Clippy passed. The ordinary native RocksDB
crate continues to emit its pre-existing lifetime warnings. An initial runtime
compile caught that routing generations are optional; the verified policy now
preserves `None` for ungoverned databases, instead of requiring a numeric value.

The theorem promises newest **available** committed version at/below the full
HLC, under atomic history batches, exact codec/order and iterator contracts.
It proves a late completion can change a later read at the same bound. It adds
no closed timestamp, repeatability, cross-shard snapshot or history-GC guarantee.

## Batch 6: conditional completion and reconciliation

The full gate passed in **217.864 seconds**, with 116 STO and 1,641 combined
sharding obligations. Four new semantic controls reject missing fair completion,
Commit-only settlement, admitting a new pin before an old cut, and omitting a
captured pin from eventual release. Strict STO Clippy passed.

The proofs derive a finite common completion point for a fixed transaction's
participants, and eventual draining of captured pins despite new admissions.
The manager's service-progress theorem now derives engine settlement from
transaction recovery plus an explicit eventual physical-install contract.
Permanent failures, unscheduled retries and unresolved transactions do not
satisfy these premises. No unconditional termination claim is made.

## Batch 7: linked application admission

The full gate passed in **219.041 seconds**, with 129 STO and 1,654 combined
sharding obligations. Six semantic controls produce postcondition failures for
wrong captured terms, recovery-view bypass, shutdown, failed recovery publication,
missing sequencer repair and accepting a different final authority.

The facade's 20 isolated tests passed, including a transition between the ready
observation and transaction begin, commit revocation, historical-read refusal and
shared cleanup uncertainty. The native linked Mako test passed in 21.88 seconds;
it checks the real permit projection on ordinary and historical operations.
Cloud's linked recovery/election/membership test passed in 18.39 seconds, and its
worker-unwind regression and strict component Clippy passed.

Cloud was built against the paired local Mako checkout with an explicit Cargo
patch. An initial Clippy invocation put `--config` before the external subcommand,
which lost the override and compiled the old published API. The corrected command
places `--config` after `clippy` and passes. The initial evidence is retained.
Cloud's published dependency revision must advance with this Mako API before
release; the qualification does not pretend that the old remote pin has the API.

The proof covers the actual gate and recovery driver under the documented effect
and synchronization contracts. It does not prove HTTP side effects or cancel
already admitted operations instantaneously.

## Batch 8: concrete membership installation and recovery (partial milestone)

`batch8-raft-report.json.gz` records the isolated component gate at
`20261130T194121`: 76.068 seconds, 32 CPUs, 617 pinned-specification obligations,
483 concrete-core obligations and 18 host-policy/bridge obligations. All 11
mutants failed semantically. No new trusted escape was added; the existing core
`log.rs:blocks_for` contract remains. Source and imported-spec digests are in
the report. The spec is reconstructed from the full pinned base commit plus
all five reviewed patches, not from an unverified export cache or mutable tree.

The native removed-leader restart regression failed before the recovery fix
with `core refused recovered Raft state`, and passed afterward. The core suite,
same-term double-vote regression, eight native membership/recovery regressions
and strict Raft Clippy passed. The before/after and regression logs are retained
as `batch8-composition-membership-*.log.gz`. Two gate setup failures are retained:
an eager import required `VERUS_PATH` before tool extraction, and the first
source archive omitted a documentation file touched by a pinned patch. The
corrected gate reconstructs the entire immutable base before applying patches.

This batch proves the concrete installation effect, current-voter quorum mapping,
policy guards and saved-state restoration contracts. It does **not** yet prove
the full dynamic message-history correspondence or finish milestone 4. The
fixed-membership theorem remains intact. Further stable-identity correspondence
work is in progress.

## Batch 9: concrete vote/proposal correspondence (partial milestone)

`batch9-raft-report.json.gz` records run `20261130T194719`: 80.202 seconds,
32 CPUs, 617 imported-specification, 487 concrete-core and 18 host-policy
obligations. All 443 named concrete functions verify. Fourteen controls fail
semantically, adding same-term double voting, stale candidate logs and wrong
proposal terms. The production event entry points preserve the new physical
postconditions. The original fixed-membership coupling still verifies. Native
core tests and strict Raft Clippy passed; the combined output is in
`batch9-native-core-clippy.log.gz`.

Batched append, election/acknowledgement/snapshot correspondence and final
arbitrary-history composition remain in progress. This batch does not finish
milestone 4 or claim end-to-end dynamic consensus safety.



## Batch 10: append, election, reply and snapshot effects (partial milestone)

`batch10-raft-report.json.gz` records run `20261130T202433`: **126.511 seconds**,
32 CPUs, 617 imported-specification, 505 concrete-core and 18 host-policy
obligations. All 461 listed core functions verify. All 21 controls fail
semantically, including seven new controls for committed conflicts, overstated
append acknowledgements, distinct-voter quorum thresholds, current-term commit
entries, retained snapshot suffixes, snapshot boundary terms and conflict scans.
The trusted boundary remains `log.rs:blocks_for`.

The physical append handler and its read-only first-conflict scan now have
independent verified contracts. The original fixed-membership coupling uses the
physical result. The new batch refinement preserves each command's interpreted
configuration change through every component, including duplicate terms and
retained suffixes. Production dispatchers expose the vote, append and campaign
contracts. A winning campaign maps distinct current voter identities to the
pinned model's vote and leadership actions. Physical reply credit and the commit
rule are checked independently of fixed ranks. Snapshot creation preserves the
logical log; snapshot installation exposes its exact boundary/suffix effects.

The concrete core suite, strict Raft Clippy and nine native host cases passed,
including complete bootstrap-voter replacement, late learner replay/snapshot,
promotion before learning its configuration, concurrent writes and self-removal
restart. The first combined append query exceeded the existing solver budget.
Factoring its first-conflict scan into a read-only verified function made the
full run pass without raising that budget. The failed development output is
retained separately from the passing gate.

Snapshot/contact and recovery composition, outbound/message causality mapping
and the final arbitrary-history theorem remain in progress. This batch does
not complete milestone 4 or claim whole-host dynamic consensus safety.


## Batch 11: outgoing payload and snapshot/recovery correspondence (partial milestone)

`batch11-raft-report.json.gz` records run `20261130T210522`: **136.337 seconds**,
32 CPUs, 617 imported-specification, 526 concrete-core and 18 host obligations.
All 482 required functions verify and all 26 controls fail semantically. The five
new controls cover incorrect raw/batch terms, copying a command from the wrong
log position, discarding a membership payload and skipping snapshot configuration
replay. The unchanged trusted boundary is `log.rs:blocks_for`.

The native send selection records the command Clone relation and copies terms
from one contiguous log range. Under the explicit codec/Clone meaning contract,
every outgoing component retains its interpreted value and configuration change.
The heartbeat entry point exports these effects and the actual commit rule;
the dispatcher preserves them through its persistence epilogue. The proof
requires a positive batch limit when batching is selected; the production host
currently uses unbatched sends with a limit of one.

Snapshot contact, both installation branches, committed configuration replay,
restart from the durable image, reply processing, failed campaigns and learner-only
metadata installation now have stable-identity correspondence lemmas. Configuration
replay handles multiple changes across a snapshot boundary. A rebuilt peer table
may discard progress but cannot create authenticated quorum credit.

The core suite, strict Raft Clippy and nine fresh-process membership/recovery
regressions passed. New helper parameters used only by proofs are named with
underscores so ordinary Rust builds remain warning-free. The expanded heartbeat
query initially exceeded its existing solver budget. Factoring its fixed-coupling
lemma and vector-extension proofs produced a passing run without raising limits.
The failed query is retained separately from the successful qualification.

The final arbitrary-history composition and its production certificate wiring
remain in progress. This batch does not complete milestone 4 or claim whole-host
dynamic consensus safety.


## Batch 12: dynamic Raft history composition and CI

The final immutable-input gate passed at `20261130T213934` in 132.379 seconds
on 32 CPUs. The four-CPU CI profile passed at `20261130T213640` in 157.134 seconds.
Both verified 617 pure-specification, 543 concrete-core and 18 host obligations,
all 498 required core functions and 33 semantic negative controls. Only the
existing `log.rs::blocks_for` trusted body remains. Logs, baseline provenance,
all source hashes and controls are retained as `batch12-raft-final-*` and
`batch12-raft-four-cpu-*`.

Concrete physical-effect bridges now establish exact local-action certificates.
The arbitrary-history theorem derives the pinned model's steps from those
certificates plus delivery causality, compresses exact stutters and projects
leader uniqueness and committed-entry agreement to actual core states. It covers
initialization, proposal, RequestVote, elections, ordinary and learner sends,
append batches/refusals, acknowledgements, term-only replies, configuration
installation/replay, snapshots, compaction and recovery. The host mapping and
remaining contracts are listed in the developer contract document.

The host now uses executable `send_capture::capture` and `notice`; the capture
keeps the original single-vector allocation/clone shape. Seven additional
controls reject wrong learner terms, wrong source positions, reject-all capture,
fabricated delivery, wrong routing, false stutters and false term-notice credit.
The core suite, strict core/host Clippy and nine fresh-process membership/recovery
cases passed (`batch12-composition-membership-history-native1.log.gz` and
`batch12-composition-membership-history-host1.log.gz`).

Qualification retained setup failures rather than counting them as semantic
controls: audit import before verifier configuration, a non-unique mutation
pattern, anonymous upstream access, and a missing documentation file required by
a pinned patch. The final gate uses the licensed 43-file baseline source archive,
checks all base hashes, applies all five patches, checks all 18 patched-file pins
and verifies a fresh export with `--no-cheating`. CI needs no separate upstream
repository credentials. `verify_core.sh` delegates to this gate and no longer
imports an unchecked cached export. Raft and shared proof-tool changes select the
separate Raft CI job.

## Batch 13: final upper qualification and accounting

- 32 CPUs: `20261130T214231-w4mkhx3c`, **197.118 seconds**, passed.
- Four CPUs: `20261130T214629-74rinstc`, **291.855 seconds**, passed.
- Both: 1,654 production sharding, 40 storage-host, 129 STO, 10 historical
  coordinator, one retention and 12 history-policy obligations, all positive.
- Both: **87 semantic controls**, plus 180 STO, 22 facade/gateway and 29 sharding
  scenarios. Dependencies remained native-engine-free.

Reports and per-stage logs are `batch13-upper-32-*` and `batch13-upper-4-*`.
The 300-second limit is unchanged; four CPUs leave about eight seconds of margin
on this machine. CI selectors passed 14 tests; the census and quarantine tooling
passed their three and two tests. The census includes all new source files,
separates proof-only files from executable Verus and records unchanged component
boundaries. It excludes the imported specification dependency from owned LOC.

The final proof-bearing source hashes match the qualification reports. Native
transaction, range, history and paired Cloud evidence from batches 1–7 remains
applicable; subsequent runtime changes were confined to Raft and qualified by
its component regressions. No commit or push is part of this task. The paired
Cloud override and publication-pin requirement from batch 7 still apply.


Final consistency checking confirmed every upper/Raft qualified input hash and
the regenerated census. See `batch13-composition-final-consistency2.log.gz`.
The initial read-only audit imported a helper requiring a Verus environment;
its diagnostic is retained separately. The successful audit compares the saved
hash maps directly and does not require a verifier import.
