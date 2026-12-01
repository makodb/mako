# Protocol composition proofs

Started 2026-11-30 from `8fbd65013`. Status: complete under the documented component contracts.

The goal is to close the seven proof gaps identified in the repository audit,
while preserving independent component development and the existing weak HLC
historical-read contract. Completion requires verified production correspondence,
negative controls, regressions and documented assumptions. A standalone model or
a passing collection of scalar checks does not complete a composition milestone.

## Work and acceptance criteria

1. **Journal and durable two-phase commit. Complete under contracts.** Move journal transition
   policy into canonical executable Verus code. Prove immutable decisions and
   intent identities, prepare privacy, idempotent completion and agreement between
   the coordinator decision and participant completion. Compose persistence,
   lost acknowledgements, recovery, materialization and checkpoint/trim under the
   explicit atomic storage and authoritative-log contracts. Cover the real driver
   effect order, not only its acknowledgement counters.
2. **Migration range exclusion. Complete under contracts.** Verify admission cuts, retained pins,
   reservation identity/incarnation, guarded I/O and explicit release. Connect
   those facts to the existing migration publication/transfer proofs. Preserve
   protection for prepared and uncertain work and on guard drop.
3. **Distributed OCC histories. Complete under contracts.** Prove serializability of arbitrary
   committed histories under the frozen read/write/predicate storage contract
   and the actual global write-lock barrier. Cover point reads, absence and range
   predicates. Compose with durable completion and migration exclusion; keep the
   physical engines outside this proof.
4. **Dynamic Raft membership. Complete under contracts.** Prove the actual host's serialized
   one-member transitions, election/commit quorum rules, learner promotion and
   recovery preserve committed history. Retain the fixed-membership theorem and
   qualify the connection to any imported reconfiguration model explicitly.
5. **Embedded replica admission. Complete under contracts.** Connect term recovery and readiness
   to authority at the effect boundary. Prove stale observations, worker failure
   and shutdown cannot bypass the required recovery/fencing. Include the linked
   Cloud adapter and preserve nonreplicated operation.
6. **Weak historical reads. Complete under contracts.** Prove selection of the newest available
   committed version at or below the requested HLC, private-prepare exclusion,
   tombstone behavior and replay payload consistency. Preserve routing-generation
   refusal. Do not add a closed timestamp, repeatability or cross-shard snapshot
   guarantee.
7. **Conditional progress. Complete under contracts.** Prove completion of retained decisions and
   eligible manager reconciliation under explicit stable-authority, storage,
   delivery, fairness and transaction-resolution assumptions. Do not assert
   unconditional 2PC termination during permanent failures.
8. **Qualification and documentation. Complete.** Run component proofs and semantic
   negative controls in the build container, then the relevant regression and
   correspondence gates. Keep routine upper checks bounded; isolate expensive
   component proofs. Update the book, contracts, evidence and component accounting.

## Proof discipline

- Canonical transaction decisions stay in `sto-core/src/protocol/verified` and
  execute in production. Sharding and Raft retain their own proof targets.
- State precisely whether a theorem covers executable decisions, histories under
  contracts, or concrete effects. List any remaining adapter obligations.
- Preserve existing positive proofs, semantic mutants and dependency isolation.
- No new trusted axioms, external bodies or reject-all implementations to obtain
  a passing result. Prove successful behavior when admissible as well as refusal.
- Record counterexamples and necessary implementation fixes in this plan.
- Builds, tests and Verus runs take place inside the configured build container.

## References

- [Current upper-layer contracts](../developer/upper-layer-contracts.md)
- [Verified storage](https://github.com/microsoft/verified-storage), for crash-step
  reasoning. Its persistent-memory assumptions are not RocksDB guarantees.
- [Anvil](https://github.com/anvil-verifier/anvil), for conditional reconciliation
  and controller composition.
- [tla-rs](https://github.com/stonysystems/tla-rs), for distributed refinement and
  joint-consensus reasoning. Our host's correspondence must be proved separately.

## Evidence

Batch 1 passed the complete upper gate in 214.175 seconds on 32 CPUs, with
60 STO obligations and all semantic controls. Journal policy now executes in
production. Arbitrary-history agreement, exact once-only intent publication and
checkpoint/suffix restoration are proved under the documented adapter contracts.
The complete ordinary-Rust driver/adapter correspondence is still outstanding;
this does not complete milestone 1. See the
[qualification](../testing/protocol-composition-2026-11-30/README.md).

Batch 2 passed the complete gate in 255.897 seconds on 32 CPUs, with 83 STO
obligations. Production epoch accounting and range decisions now use verified
code; arbitrary-history exclusion and retained-pin properties are proved under
the host contracts. The real common-log contract also passed for all three logs.
Composition with the existing migration transfer/publication proof is outstanding.
The coordinator's complete effect-ordering loop is being moved into executable
Verus code to close the driver correspondence gap. Both the Mako
and linked Cloud publication worktrees are used; unrelated worktrees remain
untouched.

Batch 3 passed the complete upper gate in 232.646 seconds, with 94 STO
obligations and all semantic controls. The complete production orchestration
loop is executable Verus; the ordinary adapter forwards effects and preserves
error semantics. Named vote/reply coverage is connected to durable journal
prepared/finished state. Five native coordinator/participant regressions and
strict STO Clippy passed. Milestone 1 is complete under the listed storage,
serialization and effect contracts, not a proof of native persistence or RPC.
OCC history composition is now in progress.

Batch 4 passed in 172.819 seconds: 104 STO and 1,627 combined sharding obligations,
all semantic controls and existing upper tests. The serial-order existence proof
and migration pin/drain plus logical-image bridge complete milestones 2 and 3
under the documented contracts. Three native range/mixed-engine migration cases
passed. Two initial bridge mutants exceeded solver resources; factoring the
coverage lemma produced the required semantic failures without budget changes.
Weak historical-read proofs are in progress; conditional completion is drafted.

Batch 5 passed in 202.659 seconds: 108 STO, 1,631 combined sharding and 12
historical-policy obligations, all controls and upper tests. The wrapper uses
verified version policies; native history and both engine snapshot APIs passed.
Milestone 6 is complete under the atomic batch/codec/iterator contracts. The
conditional 2PC completion and finite old-pin drain theorems pass in development;
connection to manager service progress and full qualification are next.

Batch 6 passed in 217.864 seconds: 116 STO and 1,641 combined sharding
obligations. Fair authoritative completion, finite old-pin drain and the actual
manager progress bridge are qualified with four semantic negative controls.
Milestone 7 is complete under the stated availability, delivery, physical
settlement and release contracts. Dynamic membership and embedded admission
remain in progress.

Batch 7 passed in 219.041 seconds: 129 STO and 1,654 combined sharding
obligations. Six semantic admission controls and a captured-term regression
passed; linked Mako and Cloud native replica tests passed, as did strict Cloud
Clippy. Milestone 5 is complete under the gate synchronization, recovery-effect
and backend permit contracts. This found and fixed a real gap: an observed ready
term was not previously bound to the attempt's captured permit. The recovery
operation lock now starts before pending-decision resolution. Cloud qualification
uses the paired local Mako checkout through an explicit Cargo patch; its published
dependency pin must advance with these Mako API changes before release.

Batch 8 qualifies part of milestone 4. The separate Raft component gate passed
in 76.068 seconds on 32 CPUs: 617 obligations in the reconstructed pinned pure
specification, 483 in the concrete core, 18 host-policy/bridge obligations and
11 semantic negative controls. The original 430 required core functions still
verify with the unchanged `blocks_for` trusted boundary. Concrete voter-table
installation now lives in Verus, with durable-state preservation and progress
retention by permanent identity. Current-voter commit/election quorum lemmas
and the concrete installation-to-spec bridge also use permanent identities.

Recovery investigation found a real defect: after a leader removes itself, its
saved vote names an absent voter and the fixed-membership restore refuses it.
The native regression failed on the prior path, then passed with an explicit
membership-history restore that retains the exact saved vote. A core regression
checks that this vote prevents another grant in the same term. Eight other
native membership/recovery cases, the core suite and strict Raft Clippy passed.

This does not yet complete milestone 4. The fixed-rank coupling still does not
establish the dynamic message-history correspondence. Work is extending the
actual RequestVote and subsequent message transitions with physical effects and
stable-identity projection, rather than treating the imported model's safety
theorem as a proof of the production host. The new component gate remains
separate from the upper-layer 300-second gate.

Batch 9 extends concrete correspondence through proposal append and RequestVote,
including the production `step` and `step_from_member` entry points. RequestVote
now has one executable body with physical postconditions; the original fixed
coupling uses those postconditions, without repeated per-return proof blocks.
The separate component gate passed in 80.202 seconds: 617 imported-specification,
487 concrete-core and 18 host-policy obligations, with 14 semantic controls.
All 443 listed concrete functions verify. The core native suite and strict Raft
Clippy passed. Batched append, election/acknowledgement/snapshot correspondence
and the final arbitrary-history composition are still in progress.

Batch 10 passed the separate component gate in 126.511 seconds: 617 imported,
505 concrete-core and 18 host obligations, with 21 semantic controls and all
461 required functions. The factored physical append/scan, payload-preserving
batch refinement, permanent-ID election tally, reply-credit bounds, concrete
commit rule and snapshot effects verify. Core tests, strict Raft Clippy and nine
native host cases passed. A solver-limit failure was resolved by factoring the
read-only conflict scan, without raising budgets. Snapshot/contact/recovery and
outbound causality composition plus the final history theorem remain in progress.


Batch 11 passed in 136.337 seconds: 617 imported, 526 concrete-core and 18 host
obligations, 482 required functions and 26 semantic controls. Native send selection
now records contiguous command/term copies and preserves membership payloads under
the codec/Clone contract. Snapshot contact/install/replay, durable recovery, reply
processing, nonwinning campaigns and learner-only metadata have concrete
correspondence lemmas. The core suite, strict Raft Clippy and nine fresh native
cases passed. Factored proofs keep the existing solver budgets. Arbitrary-history
composition and its connection to these concrete certificates remain in progress;
milestone 4 is still open.


Batch 12 completes milestone 4 under the listed host/storage/codec/transport
contracts. The complete isolated gate passed on four CPUs in 157.134 seconds:
617 imported, 543 concrete-core and 18 host obligations, all 498 required functions,
and 33 semantic controls. Concrete effect bridges now produce certificates for
the arbitrary-history theorem, including initialization, proposals, elections,
batched/empty/rejected append, replies, term-only notices, snapshot replay,
compaction and recovery. Learner catch-up and outgoing notifications now capture
headers and actual entry copies in executable verified code. The final theorem
projects election safety and committed-entry agreement back to physical cores.

The core suite, strict Raft Clippy and nine fresh native cases passed. CI has a
separate Raft gate, selected on component changes. A pinned, licensed source
archive avoids an unavailable historical tag and anonymous access to a private
upstream repository; every run reconstructs and verifies its imported spec.
The final source snapshot also passed on 32 CPUs in 132.379 seconds. See batch 13
for the complete upper gate and final accounting.


Batch 13 closes qualification. The complete upper gate passed in 197.118 seconds
on 32 CPUs and 291.855 seconds on four CPUs, under the unchanged 300-second limit.
Both runs verified 1,654 sharding, 40 storage-host, 129 STO, 10 historical
coordinator, one retention and 12 history-policy obligations, passed 87 semantic
controls, and ran 180 STO, 22 facade/gateway and 29 sharding scenarios. Lower
engines stayed outside the upper gate. The four-CPU result leaves about eight
seconds of margin on this machine; the report retains per-stage timings.

The final Raft gate remains separate: 617 specification, 543 concrete-core and
18 host obligations, all 498 required functions and 33 semantic controls. It
passed in 132.379 seconds on 32 CPUs and 157.134 seconds on four CPUs. Core tests,
strict Raft Clippy and nine fresh-process host regressions passed. Earlier batch
qualification covers the unchanged transaction, native storage and paired Cloud
admission/recovery adapters. CI selector tests (14), inventory tests (3) and
quarantine inventory tests (2) passed. Source fingerprints match their reports.

The book, contract map, reproducible census and `agents.md` are updated. The
seven extensions are complete under their explicit contracts, without claiming
whole-process or physical-storage verification. Changes are in the paired
publication worktrees and are not committed or pushed by this task. Cloud was
qualified against the paired local Mako override; its remote dependency revision
must advance when publishing the Mako API change.
