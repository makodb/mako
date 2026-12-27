# MongoDB 8.0 compatibility roadmap

**The MongoDB compatibility layer passes the core V1 specification.**
An application should be able to connect with a real driver, create a
collection and indexes, query and update documents, and commit or abort a
transaction. The specification must predict what the application observes
when these operations succeed, fail or have to be retried.

The [register](../../spec/mongodb/8.0/v1/README.md) fixes 142 required behaviors.
All six milestones passed the [release checks](../../spec/mongodb/8.0/validation/core-v1/README.md)
with MongoDB Community 8.0.38 and libmongoc 2.6.1.
The [compatibility layer](../../crates/mako-mongodb/README.md) passed
all 142 behaviors on the [durable target](../../tests/mongodb/validation/core-v1/README.md)
using the existing Mako interface. V1 is our release name.
MongoDB Stable API v1 is a request setting with its own
[rules](../../spec/mongodb/8.0/interface.md#stable-api-selection).

## V1 scope

Use a standalone server for ordinary document operations and a single-member
replica set for transactions, retryable writes and other session-dependent
behavior. Check each deployment's advertised capabilities and the documented
response when a feature is unavailable. Include authenticated access with
preconfigured users, TLS and permission failures.

These **32 command names** identify the included workflows. The
[exchange](../../spec/mongodb/8.0/v1/exchange.md), [semantics](../../spec/mongodb/8.0/v1/semantics.md)
and [recovery](../../spec/mongodb/8.0/v1/recovery.md) sections define their
options, operators, defaults, errors and observable effects.

| Application task | Commands | Required behavior |
|---|---|---|
| Connect and identify the server | `hello`, `ping`, `buildInfo`, `connectionStatus` | BSON types and size limits, OP_MSG framing and sequences, driver handshake, SCRAM and identity |
| Manage collections | `listDatabases`, `listCollections`, `create`, `collMod`, `renameCollection`, `drop`, `dropDatabase` | Namespace visibility, validation rules, conflicts and persistence |
| Write documents | `insert`, `update`, `delete`, `findAndModify`, `bulkWrite` | Replacement and modifier updates, upsert, array filters, return images, ordered and unordered failures |
| Read and aggregate | `find`, `getMore`, `killCursors`, `count`, `distinct`, `aggregate`, `explain` | Null and missing values, comparisons, projection, sort, pagination, cursor ownership, filtering, grouping and joins |
| Manage indexes | `createIndexes`, `listIndexes`, `dropIndexes` | Single and compound keys, uniqueness, multikey behavior and effects of failed builds |
| Maintain sessions and transactions | `startSession`, `refreshSessions`, `endSessions`, `killSessions`, `commitTransaction`, `abortTransaction` | Session identity, concerns, retries, isolation, write conflicts and uncertain commit results |

Include the wire exchanges, driver calls and observable errors needed for
these workflows even when they lack a standalone command page. For example,
include the SCRAM conversation and the fields that start a transaction on
its first operation. Keep fixture setup separate from public capabilities.

## Milestones and exit conditions

| Milestone | Deliverable | Exit condition |
|---|---|---|
| **M1. Freeze the scope** | A versioned [scope register](../../spec/mongodb/8.0/completion.md#v1-scope-register) and initial report of missing evidence | Classify each candidate command, option, operator and driver requirement. Give every required behavior an ID and applicable profiles, including behaviors with no test yet. |
| **M2. Connect and exchange documents** | Raw BSON and C driver cases for connection, authentication, reads, writes and cursors | Check successful requests, batch boundaries, item errors and resulting documents. Distinguish rejection by the server from local errors before dispatch. |
| **M3. Verify document semantics** | The selected query, update, aggregation, catalog and index rules | Check each form at its boundaries. Verify partial writes and the absence of unintended changes after rejection. Check indexed and unindexed reads against the specified result and ordering guarantees. |
| **M4. Verify transactions and recovery** | Stateful histories for sessions, concerns, retries, commit, abort and restart | Check visibility from a second client, interruption before and after commit, duplicate prevention on retry, and durable readback after restart. |
| **M5. Resolve differences** | A decision for each V1 disagreement or missing observation | Every required outcome has an authoritative interpretation and a reproducible check. No unresolved source conflict or missing prerequisite remains in V1. |
| **M6. Publish V1** | Frozen sources, rules, history manifest, selection list, reports and explicit exclusions | The [release checks](../../spec/mongodb/8.0/completion.md#v1-release-checks) pass on one revision. Publish the precise profiles and behaviors another implementation can test against. |

M2 passed 51 behaviors, M3 passed 54 and M4 passed 37. M5 resolved
seven source questions. M6 reproduced the inputs and verified 6,637
required positions. [Independent predictions](../../spec/mongodb/8.0/validation/core-v1/README.md#revisions-and-decisions)
retain their own verdicts.

## Compatibility layer milestones

| Milestone | Result |
|---|---|
| Run against the frozen register | The memory and durable executables each use the same source-derived predicates and the pinned C driver. Each report identifies one target. |
| Close missing behaviors | The layer now validates greeting metadata, handles numeric index paths, preserves the transaction failure name and executes large eligible insert batches in bounded groups. No core storage changes were required. |
| Verify the application workflows | Memory passed 139 behaviors. The six histories that reopen a database require durable storage. The durable run passed all 142 behaviors, including the three restart obligations. |
| Publish evidence | The [implementation reports and reproduction commands](../../tests/mongodb/validation/core-v1/README.md) account for all 6,637 durable positions and record the supplemental predictions separately. |

### Distributed validation beyond core V1

The [distributed gate](../../tests/mongodb/distributed/README.md) runs
MongoDB's Rust and C driver tests and selected server scripts against
groups of three local Mako Raft processes with separate data directories.
The [combined report](../../tests/mongodb/distributed/run-rust.json) records
1,211 passing Rust unified cases, 53 passing C cases and five passing
scripts. It covers transaction readback on each member, writes with two
voters, index creation across rejoin and a full restart.

The Rust 3.11.0 runner skipped 511 cases in the selected files. Another
601 cases require other profiles or features outside this gate. Two old C
cases were inapplicable. Review each upstream change against the formal
contract before updating the compatibility layer or the skip list.
This evidence is separate from the 142 core V1 behaviors. Multi-host
operation and sharded deployments remain open.

## What can wait

- **V1.1 candidates.** Keep [GridFS](../../spec/mongodb/8.0/interface.md#gridfs),
  its driver tests and the deprecated `filemd5` command as an optional
  compatibility suite. Defer large-file performance, stream failure
  handling, legacy helpers and specialized storage workloads. V1 still
  requires ordinary binary documents, compound unique indexes and ordered
  cursor reads. A defect in any of those shared operations needs a core
  case even if a GridFS test exposed it. V1 requires no dedicated file store.
- **V2 candidates.** Expand coverage of multi-member elections and secondary reads. Track
  sharding, cross-shard transactions, balancing, migrations and advanced
  cluster administration separately.
- **Separate profiles.** Keep Atlas services, Enterprise auditing,
  client-side field level encryption, Queryable Encryption and external
  providers outside V1. Driver internals, telemetry and exhaustive test
  runner behavior only affect V1 when they change a required application
  observation. Retain compatibility checks for legacy exchanges still
  needed by a supported client.

## How to measure progress

At `567cc08fb5` the [full contract](../../spec/mongodb/8.0/progress.md)
contained 5,927 rules and 23,889 histories. The [last full audit](../../spec/mongodb/8.0/validation/reviewed-checkpoint.md)
tested an earlier revision with 5,905 rules. Its 596 rules lacking full
evidence overlap with the [driver review](../../spec/mongodb/8.0/driver-review.md).
Both inventories include optional work. The V1 denominator comes from
the [separate register](../../spec/mongodb/8.0/v1/register.json).

For each milestone, report how many required behaviors passed every
applicable check and how many remain. List missing cases, blocked runs
and disagreements separately. Keep optional results in their own report.
Count each shared behavior once.

## One contract, independent checks

```text
8.0 manual + driver specifications + pinned C driver sources and tests
                              |
                  review and formalize rules
                              |
                 versioned executable contract
                   /                        \
        V1 reference validation        V1 layer validation
        MongoDB 8.0 + real driver      Memory and durable storage
```

- The [8.0 manual](https://www.mongodb.com/docs/v8.0/reference/command/)
  defines server obligations. The [driver specifications](https://specifications.readthedocs.io/en/latest/)
  and [C driver 2.6.1](https://github.com/mongodb/mongo-c-driver/tree/2.6.1)
  describe client behavior, including local validation, request construction,
  reply interpretation and feature gates. Pin sources by revision and digest.
  Apply only provisions for 8.0 and the declared deployment profile.
- Author a rule with a stable ID, source locations, preconditions, state
  transition, observable postconditions, allowed variation and failure effects.
  State what remains unspecified. For example, a write can return command
  success and a per-item error while the C call returns false.
- Generate inputs and expectations from the contract alone, before opening a
  connection. Check one target per run. No pair of endpoints, output diff,
  recording, replay, trace-derived oracle or cross-target result import is
  part of this workflow. A server response can supply a constrained opaque
  value such as a cursor handle for use in that run only.
- A failure is a question about a particular obligation. Check the adapter,
  profile and source citation first. If the rule is ambiguous, keep it open
  until documentary evidence resolves it. A failing MongoDB check triggers
  source review, never a rewrite from observed output. Fix the compatibility
  layer against a reviewed rule. Land contract changes separately from
  implementation changes.

## Full compatibility backlog

The notes below preserve the broader plan and historical checkpoints.
Their milestone numbers belong to the earlier full-interface effort.
Only the V1 scope register determines which of these items block V1.
The [earlier implementation plan](mongodb-8-plan.md) and [handoff](mongodb-8-status.md)
describe the implementation inherited at `f053e95be` and carry no
conformance credit.

<details>
<summary>Full-interface milestones, audit history and follow-up work</summary>

### Original milestones

1. **Source inventory.** Freeze the manual, applicable driver specifications
   and libmongoc. Extract command, field, operator and client entry points
   reproducibly. Keep unclassified material visible. Require an offline
   integrity check plus a clean re-extraction from verified source bytes.
   For the C driver, verify the installed header set, follow indirect
   includes, expand generated accessors and compile every public signature.
   Record missing symbols separately from declarations that still need calls.
   For each [published driver case](../../spec/mongodb/8.0/README.md#published-driver-cases),
   identify the source lines, applicable profiles, nested operations
   and assertion kinds. Reconcile all case indexes with their suite files.
   Keep each [assertion path](../../spec/mongodb/8.0/README.md#published-assertions)
   traceable to its source. Include groups that require silence, nested
   operations and stored outcomes.
2. **Executable core.** Specify BSON and OP_MSG, handshake, acknowledged
   writes, queries, cursor lifetime and errors on a standalone server.
   Check legal and illegal transitions offline, including counterexamples
   that the checker must reject. Run the same rules independently on memory,
   durable storage and an isolated 8.0 server. Exercise the real C client.
   Exit when all selected core clauses have a witness and a passing verdict
   in each applicable profile.
3. **Document semantics.** Extend the model through array and nested matching,
   updates, projections, aggregation, bulk writes, indexes, collection
   options, collation, validation and error precedence. Add generated histories
   and reopen checks for persistence. Exit per family when every documented
   option and operator has a disposition, applicable transitions and negative
   checks. A command with one covered case stays partial.
4. **Sessions and deployments.** Cover read and write concerns, retries,
   transactions, change streams, authentication, authorization, TLS,
   replica elections and routing in explicit profiles. Include concurrency,
   restart, resource bounds and interruption. Require state invariants and
   fault cases independent of server timing, plus actual driver witnesses.
5. **Release audit.** Reconcile every command, option, operator, wire feature,
   driver call and operational gap. Publish profile-specific rule coverage
   and unresolved exceptions. Require zero unresolved in-scope obligations,
   source reproducibility and independent passing reports before claiming
   compatibility. Record Atlas-only, removed and internal surfaces separately.
   Check the [assertion ledger](../../spec/mongodb/8.0/coverage.md#published-assertions)
   for open and partial obligations. Each modeled assertion needs a named
   history and a specific source audit. Review the gaps that an adapter
   cannot observe, such as a missing C helper or a pool event inferred
   from socket activity. A source audit may cover one assertion in a case
   while other assertions remain open.

## Current review cycle

Use the [reference audits](../../spec/mongodb/8.0/validation/README.md)
for MongoDB and driver evidence. Later focused checks cover only their named
histories. The [assertion ledger](../../spec/mongodb/8.0/coverage.md#published-assertions)
is the current inventory of claims and gaps.
Check [per-rule results](../../spec/mongodb/8.0/validation/README.md#reading-rule-and-operator-evidence)
by profile. A passing command can leave individual requirements with
no successful test. Keep the independent public predicates and the
release requirements separate in the counts.

**Full compatibility remains unverified.** The [command inventory](../../spec/mongodb/8.0/coverage.md#command-obligations)
has a required success for 154 of 161 pages. The three audit commands
have rejection cases only in Community and three commands were removed.
`cleanupReshardCollection` succeeded after automatic recovery from an
actual donor failure and election. Proving the removal of retained
metadata requires a separate precondition. `shutdown` checks a clean
process exit. [Shard key analysis](../../spec/mongodb/8.0/interface.md#candidate-shard-key-measurements)
has separate raw BSON, C driver and published shell method histories.
Keep option semantics and operating conditions open even where every
documented request field has an input.

Use the [command availability table](../../spec/mongodb/8.0/coverage.md#command-availability)
to distinguish general editions from feature requirements. Inspect the
profile and endpoint for each required outcome. The [routed audit](../../spec/mongodb/8.0/validation/README.md#routed-write-concerns)
records the write concern cases and two interruptions during replica
synchronization and router recovery. Their focused repeats succeeded.
Keep failed observations in the original audit.

The [next audit](../../spec/mongodb/8.0/validation/README.md#independent-observations)
accounts for all 65,475 scheduled MongoDB steps. Preserve the first
monitor recovery counter failure alongside the successful repeat.
The [chaining cases](../../spec/mongodb/8.0/interface.md#secondary-to-secondary-replication)
separate the local override from a request with chaining disabled.
Require agreement between the member row and the top-level status
for each observed source. Track the disabled request separately from
ordinary source selection and disconnected-member behavior.
Keep the [forced stepdown schedules](../../spec/mongodb/8.0/interface.md#forced-stepdown-on-a-single-member)
isolated. Distinguish an idle change stream, an in-flight request and
a client that has already reconnected.

The [54-selection audit](../../spec/mongodb/8.0/validation/README.md#conditional-replies-and-recovery-counters)
includes 66,021 MongoDB steps. Distinguish each recovery counter from
the associated public event count. For optional fields, report empty
parent sets separately from absent children. Preserve the observed
secondary source in the failed disabled-chaining requirement.

Use the [command audit](../../spec/mongodb/8.0/validation/README.md#command-and-option-evidence)
to locate the first confirmed case for each command result and track
unconfirmed options. Check specific effects separately from successful
envelopes, including log file observations and the membership of a
[transactional join](../../spec/mongodb/8.0/interface.md#transactional-joins-across-shards).

Use the [numeric expressions](../../spec/mongodb/8.0/interface.md#numeric-expressions)
to review storage width, decimal scale and arithmetic overflow. Keep
the type matrix and readback on both the wire and C cursor paths.
Validate comparison and grouping semantics independently from
arithmetic promotion.

The [source decisions](../../spec/mongodb/8.0/reviews.json) address
the 117 original questions. Keep the public checks alongside the
release checks. The [prerequisite contracts](../../spec/mongodb/8.0/prerequisites.md)
cover enabled auditing separately. Validate these only on a deployment
meeting the specified conditions. The Community checks establish
availability and rejection on the pinned build. The [recovery audit](../../spec/mongodb/8.0/validation/README.md#recovery-and-retry-timeouts)
covers a donor failure, initial sync and retry limits. Continue reviewing
additional driver conditions and repeatability of the discrepancies.
For each failed obligation, record the controlling source, applicable
profile and whether the failure interrupted any later observations.
Count only checked steps. Keep diagnostic follow-ups outside the verdict.

The [operator audit](../../spec/mongodb/8.0/validation/README.md#operator-constraints-and-conditional-replies)
reconciles the 56 selections at `26542939a`. Of 849 paired constraints,
847 passed through both raw messages and libmongoc. Keep the two
`$dateFromString` disagreements and the expression use of
`$vectorSearch` visible when extending the catalogue.

The [call audit](../../spec/mongodb/8.0/validation/README.md#private-calls-and-server-verdicts)
reconciles 87,170 MongoDB steps and 4,537 private libmongoc calls
at `74d9a0ca7`. Keep the 90 failed steps, 54 failed programs and
354 failed independent public checks distinct. Reproduce the call
continuations from `1d773d4fd` before using those counts.

The [membership audit](../../spec/mongodb/8.0/validation/README.md#role-membership-and-outstanding-comparisons)
reconciles all 89,511 MongoDB steps and 680 private programs at
`ddb8946b9`. Use the [comparison index](../../spec/mongodb/8.0/validation/findings.md)
to trace the 97 failed steps, 54 failed programs and 368 failed
independent checks to the clauses and source interpretations.

The [replication and assertion audit](../../spec/mongodb/8.0/validation/README.md#replication-and-published-driver-assertions)
at `9784f12b3` accounts for all 92,743 MongoDB steps and 683 private
C programs. The [updated index](../../spec/mongodb/8.0/validation/replication-findings.md)
traces 113 failed steps and 54 failed programs. The assertion lookup
identifies nine differences in four published cases and keeps
2,400 gated assertions separate from executable controls.

The [option audit](../../spec/mongodb/8.0/validation/README.md#isolated-option-controls)
at `88f61e67f` accounts for 95,147 MongoDB steps and 683 private
C programs. The [index](../../spec/mongodb/8.0/validation/option-findings.md)
tracks 141 failed steps and 54 failed programs. The
[option table](../../spec/mongodb/8.0/validation/option-coverage.md)
distinguishes 455 positive paths from 193 with a passing isolated
contrast. Mixed outcomes remain visible for every path.

The [typed option audit](../../spec/mongodb/8.0/validation/README.md#typed-option-evidence)
at `b66d66a984` gives all 99,976 MongoDB steps a verdict.
The [index](../../spec/mongodb/8.0/validation/typed-findings.md)
groups 340 failed steps and 54 failed private C programs. The
[option table](../../spec/mongodb/8.0/validation/typed-coverage.md)
identifies 373 paths with a passing isolated comparison. Review
the twelve unmatched type predictions and mixed results separately.

The [release field audit](../../spec/mongodb/8.0/validation/README.md#release-field-declarations)
at `6611347cfb` records 108,417 passing MongoDB steps out of 108,775.
The [index](../../spec/mongodb/8.0/validation/declared-findings.md)
also accounts for 54 failed private C programs and 662 independent
comparisons. Keep the conflicting declarations for explicit null and
binary metadata available for independent review.

The [release input audit](../../spec/mongodb/8.0/validation/README.md#release-input-controls)
at `ce7b6bdcb9` records 109,406 passing MongoDB steps out of 109,766.
The [index](../../spec/mongodb/8.0/validation/input-findings.md)
also accounts for 54 failed private programs and 663 independent
comparisons. The [input report](../../spec/mongodb/8.0/validation/input-coverage.md#release-input-declarations)
distinguishes rejections, single-field contrasts and unrestricted fields.

The [command argument audit](../../spec/mongodb/8.0/validation/README.md#command-arguments-and-encrypted-fields)
at `7e5c03f0e6` gives a verdict to all 112,299 MongoDB steps.
The [index](../../spec/mongodb/8.0/validation/arguments-findings.md)
groups 424 failed steps and 54 private program failures into 56 topics.
All 64 additional failures have a passing independent comparison.

The [boundary audit](../../spec/mongodb/8.0/validation/README.md#boundary-and-driver-controls)
at `58faffa59b` accounts for 114,204 MongoDB steps and 717 private
C programs. The [index](../../spec/mongodb/8.0/validation/boundaries-findings.md)
separates steps with and without an independent prediction. The
[repeat record](../../spec/mongodb/8.0/validation/boundaries-repeats.json)
preserves the initial pool failure and the separate recovery checks.

The [calendar and arithmetic audit](../../spec/mongodb/8.0/validation/README.md#calendar-and-arithmetic)
at `b794b63688` gives verdicts for 116,799 MongoDB steps and 718
private C programs. The [index](../../spec/mongodb/8.0/validation/calendar-findings.md)
distinguishes 468 failed steps matching an independent prediction,
52 matching neither and 242 without another prediction.

The [strict field audit](../../spec/mongodb/8.0/validation/README.md#strict-version-one-fields)
at `445b660fe1` covers 118,612 MongoDB steps and 718 private C
programs. The [field report](../../spec/mongodb/8.0/validation/strict-fields.md)
distinguishes 87 isolated first unstable paths from three that require
an unstable sibling. There were 22 failed steps in the strict trials
and their controls.

The [stable declaration audit](../../spec/mongodb/8.0/validation/README.md#stable-declaration-acceptance)
at `8cfc376e2c` accounts for 121,383 MongoDB steps. The
[acceptance report](../../spec/mongodb/8.0/validation/stable-accepted.md)
identifies paired wire and C successes for 195 command-specific
and 13 shared stable declarations. Separate restrictions account
for 20 declarations without a scheduled strict success.

The [private driver audit](../../spec/mongodb/8.0/validation/README.md#private-driver-profiles-and-command-evidence)
at `fabe32b8c7` covers 121,597 MongoDB steps. Each of the 54 failed
private C programs has a separate passing release control.
The [command index](../../spec/mongodb/8.0/validation/profiles-commands.md)
credits required C events for 138 of 158 active command pages.

The [sampling audit](../../spec/mongodb/8.0/validation/README.md#sampling-and-deadline-evidence)
at `3e1693118e` assigns verdicts to 123,616 MongoDB steps.
A separate corrected plan check still disagrees at exactly 5 percent.

The [required event audit](../../spec/mongodb/8.0/validation/README.md#required-c-events-for-every-active-command)
at `5b437416fe` confirms passing required C events on all 158 active
commands. There are 813 MongoDB step disagreements and 54 failed
private C programs. Keep the independent comparisons visible.

The [projection audit](../../spec/mongodb/8.0/validation/README.md#projections-and-modification-images)
at `fee7328d7a` covers all 14,651 histories and 4,542 rules.
MongoDB passed 130,089 of 130,907 steps. The private driver passed
665 of 719 programs. Three date parsing cases were also accepted
in find projections on both paths.

The [conditional control audit](../../spec/mongodb/8.0/validation/README.md#conditional-controls-and-strict-visibility)
at `1c8e71e244` covers 14,695 histories and 4,562 rules. All 375
conditional cases have passing controls, with no new credit for
the gated assertions. MongoDB passed 131,501 of 132,318 steps and
the private driver passed 665 of 719 programs.

The [expression audit](../../spec/mongodb/8.0/validation/README.md#expression-results-and-calendar-inputs)
at `3f57d58059` covers 16,199 histories and all 4,592 rules.
MongoDB passed 139,680 of 140,512 steps. All 14 additional steps
that failed on date expressions matched independent predictions.
The sync source check still requires the primary. The private
driver suites passed 665 of 719 programs.

The [bulk audit](../../spec/mongodb/8.0/validation/README.md#bulk-messages-and-partial-results)
at `7b71156746` covers 16,236 histories. MongoDB passed 140,010 of
140,845 steps with every verdict recorded. One pool counter
differed on the supplemental comparison and two of twenty repeats.
The private C suites passed 665 of 719 programs.

The [collection name audit](../../spec/mongodb/8.0/validation/README.md#collection-names-and-routed-commands)
at `098fe121ee` covers 16,436 histories. MongoDB passed 141,414 of
142,249 steps. One router's commit count differed on the full run
and matched in 20 fresh deployments. The private C suites passed
665 of 719 programs.

The [cursor recovery audit](../../spec/mongodb/8.0/validation/README.md#cursor-recovery-and-namespace-validation)
at `69d06f9ee4` covers 16,468 histories. MongoDB passed 141,653 of
142,489 steps. A pool count and an interim replication source
differed again. The private C suites passed 675 of 729 programs.

The [change stream audit](../../spec/mongodb/8.0/validation/README.md#numbered-change-stream-scenarios)
at `5b6dcba277` covers 16,482 histories and all 58 selections.
MongoDB passed 141,832 of 142,667 steps. The private C suites passed
675 of 729 programs. The sync-source wait expired on the primary
selection test.

The [retry audit](../../spec/mongodb/8.0/validation/README.md#retry-selection-and-pool-events)
at `2d6370acd0` covers 16,515 histories and all 58 selections.
MongoDB passed 142,061 of 142,899 steps. The private C suites
passed 680 of 734 programs. Two delay checks ran short and both
ten-second prepared transaction fsync waits expired.

The [session audit](../../spec/mongodb/8.0/validation/README.md#session-reuse-and-clock-propagation)
at `3c90d0cda3` covers 16,561 histories and 58 selections.
MongoDB passed 143,044 of 143,887 steps and the private C suites
passed 680 of 734 programs. Six unused UUID differences matched the
independent C predictions. The first pooled ping omitted the clock.

The [session method audit](../../spec/mongodb/8.0/validation/README.md#session-method-coverage)
at `b9506ce05b` covers 16,615 histories. MongoDB matched 143,847 of
144,693 steps across 27 selections. Two support checks matched the
C release prediction of immediate failure. The private C suites
passed 680 of 734 programs.

The [transaction and GridFS audit](../../spec/mongodb/8.0/validation/README.md#transaction-and-gridfs-prose)
at `d5a4cd660b` covers 16,628 histories and 4,793 rules. MongoDB
matched 144,476 of 145,320 steps. Two previous discrepancies
passed on this run. The private C suites passed 680 of 734 programs.

The [BSON corpus and storage audit](../../spec/mongodb/8.0/validation/README.md#bson-corpus-and-storage)
at `7d2ad5d45b` covers 18,877 histories and 4,816 rules.
MongoDB matched 144,657 of 145,503 steps. All the new storage
checks passed. The private C suites passed 2,857 of 2,916 programs.

The [URI diagnostics and logging audit](../../spec/mongodb/8.0/validation/README.md#uri-diagnostics-and-command-logging)
at `8eb51f6c72` covers 19,062 histories and 4,835 rules.
MongoDB matched 147,838 of 148,682 steps. The private C suites
passed 3,035 of 3,094 programs.

The [DNS audit](../../spec/mongodb/8.0/validation/README.md#dns-discovery-and-polling)
at `4d3c8b7c04` covers 19,262 histories. MongoDB passed 147,836
of 148,682 steps. The 44 private C suites passed 3,233 of 3,294
programs. See the independent 528-run DNS deployment report for
the live seed, ping and topology checks.

The [monitoring audit](../../spec/mongodb/8.0/validation/README.md#handshake-and-server-monitoring)
at `3707dd9325` covers 19,403 histories. MongoDB passed 148,013
of 148,887 steps. The 45 private C selections passed 3,239 of
3,300 programs. Preserve both the initial and repeated sync-source
observations when reviewing the evidence.

The [driver prose audit](../../spec/mongodb/8.0/validation/README.md#driver-prose-and-dns-deployments)
at `6699c1660c` covers 19,578 histories. MongoDB passed 149,845
of 150,810 steps. The C driver passed 3,239 of 3,300 programs.
Keep the 45 unchecked positions separate from the isolated repeats.

The [discovery audit](../../spec/mongodb/8.0/validation/README.md#discovery-and-driver-programs)
at `7d8cd2afcc` covers 21,416 histories. MongoDB matched 154,588
of 155,542 primary steps. The C driver matched 4,275 of 4,482 private
programs. All 72 selections finished and every MongoDB step received
a verdict.

The [argument and option audit](../../spec/mongodb/8.0/validation/README.md#crud-arguments-and-option-controls)
at `076f0d98e9` covers 22,251 histories. MongoDB matched 159,738
of 160,702 primary steps. The C driver matched 4,298 of 4,507
private programs. All 74 selections finished. One replica failed
to stop cleanly after completing its API steps.

The [source review audit](../../spec/mongodb/8.0/validation/README.md#source-review-audit)
at `fa08d58a93` covers 23,734 histories and 5,905 rules.
5,309 rules passed everywhere scheduled. 288 passed at some
sites and 308 at none. The [exception review](../../spec/mongodb/8.0/validation/reviewed-exceptions.md)
links 144 first differences without a matching alternative to
specific rules and checks. Keep Mako validation on hold.

The [monitor audit](../../spec/mongodb/8.0/validation/README.md#monitors-and-credential-lifetimes)
at `b1e42006ed` covers 23,542 histories and 5,771 rules. MongoDB
matched 164,562 of 165,635 steps and the private driver matched
4,704 of 4,950 programs. The audit traces 583 rules without full
evidence and 143 first differences without a matching alternative.
Mako validation remains on hold.

The [interface and driver audit](../../spec/mongodb/8.0/validation/README.md#interface-and-driver-review)
at `debb88f6ab` covers 23,269 histories. MongoDB matched 162,704 of
163,775 steps. The C driver matched 4,704 of 4,950 private programs.
The checkpoint distinguishes 4,920 rules with complete scheduled
evidence from 305 with partial evidence and 249 without a pass.
It also records open driver requirements and the separate repeat
of 41 unchecked steps. Mako validation remains on hold.

The [reply conditions](../../spec/mongodb/8.0/README.md#reply-conditions)
link optional fields and omissions to specific rules. Reconcile the
confirmed field observations in each new audit. For a missing field
look for an independently documented trigger before adding a stronger
predicate. A field under an excluded parent has no observation.

The [C driver inventory](../../spec/mongodb/8.0/README.md#public-c-declarations)
now has calls for all 767 linkable public declarations. Deployment
checks select 633 and isolated checks select the other 134. Two
deprecated hints remain in the headers without symbols. Track
argument forms and results separately from those counts.

On contract `524e8b388cc3510b`, all 910 ordinary 8.0 candidates and 148 conditional
cases have a named witness. All ordinary cases for CRUD, Stable API,
sessions, retryable reads and writes, backpressure, transactions, change
streams, command logging and monitoring, read/write concerns, server
selection and load balancer options on ordinary endpoints have an
initial mapping. [Private load balancers](../../spec/mongodb/8.0/README.md#load-balanced-services)
now cover 40 additional cases with one or two routers.
The [key vault](../../spec/mongodb/8.0/README.md#explicit-encryption)
uses an independent build of the C driver with a local key provider.
The six [OIDC programs](../../spec/mongodb/8.0/README.md#oidc-protocol)
use a local identity fixture. MongoDB supplies application replies and
actual one-shot errors. Enterprise authentication remains unvalidated.
[Source contracts](../../spec/mongodb/8.0/README.md#conditional-case-audit)
account for the other 375 conditional cases and their 1,616 assertion
sites. Of these cases, 290 have local counterparts and 48 others
have separate controls for specific operations. Three of the local
programs check construction with no key operation. Of the remaining
37, 36 depend on external provider behavior and one uses a fixed
operation identifier for interruption. The original provider
and automatic analysis prerequisites remain in force.
Of 8,705 individual assertion sites, 6,303 map to executable histories,
1,616 have source contracts with unmet runtime requirements, 731
apply to other versions and 53 have explicit author skips. Two sites
explicitly ignore both result and error. These numbers measure
traceability. Ten sites have [additional example checks](../../spec/mongodb/8.0/README.md#exact-published-examples)
for a specific order or choice among permitted matches.
An execution verdict belongs to a specific contract, adapter and profile.

1. **Protect stored effects.** The [retryable write cases](../../spec/mongodb/8.0/interface.md#published-writes-with-implicit-sessions)
   now require attempt counts, statement identity, error labels and
   independent readback after retry or failure. Extend transaction errors
   and commit recovery. Check the [native BSON types](../../spec/mongodb/8.0/interface.md#native-bson-types-and-scalar-comparison)
   in selectors, output, ordering and persistent indexes. Cover migration
   from deprecated values and the 8.0 change to null equality.
2. **Track state across calls.** Extend change stream resumption, cursor
   ownership, router selection, [backpressure](../../spec/mongodb/8.0/interface.md#client-backpressure)
   and [transaction pinning](../../spec/mongodb/8.0/interface.md#published-pin-transitions).
   Exercise [dedicated config server conversion](../../spec/mongodb/8.0/interface.md#conversion-to-a-dedicated-config-server)
   while east holds application data. Check the primary move barrier,
   restoration of the config shard and both restart points. Check
   [first writes and the full address map](../../spec/mongodb/8.0/interface.md#first-writes-with-a-dedicated-config-server)
   after conversion. Review duplicate host fields and the attribution
   of automatic collection creation separately from index placement.
   Check [unsharded collection moves](../../spec/mongodb/8.0/interface.md#draining-unsharded-collections-from-config)
   and [outstanding chunks](../../spec/mongodb/8.0/interface.md#sharded-ranges-during-config-conversion)
   independently. Require [one automatic migration](../../spec/mongodb/8.0/interface.md#automatic-evacuation-of-one-range)
   to preserve the physical UUID, all data, ready indexes and TTL options.
   Use a hinted read to check an indexed update across restart.
   Check [range deletion](../../spec/mongodb/8.0/interface.md#waiting-for-an-evacuated-range)
   on the donor with both a short interval and the default one.
   For a [split collection](../../spec/mongodb/8.0/interface.md#evacuating-a-split-collection),
   check all remaining intervals and preserve data on a populated recipient.
   Exercise [both collection controls](../../spec/mongodb/8.0/interface.md#pausing-automatic-range-migration)
   across actual balancer rounds, writes and restart before releasing them.
   Track overlapping writes and index builds separately.
   For [indivisible ranges](../../spec/mongodb/8.0/interface.md#oversized-ranges-with-neighboring-records),
   check the document limit against the collection average and verify
   status under a range size change. Keep the integer field requirement
   under review. Check [successive blocking chunk moves](../../spec/mongodb/8.0/interface.md#successive-blocking-chunk-moves)
   into a populated peer. Preserve its existing rows, UUID and ready indexes.
   Account for [owned and orphaned records](../../spec/mongodb/8.0/interface.md#physical-distribution-on-a-pair-of-shards)
   separately during and after migration.
   Check [manual deletion timing](../../spec/mongodb/8.0/interface.md#cleanup-after-manual-migration)
   for blocking and asynchronous moves and interior subranges.
   Enforce the [manual migration exclusion](../../spec/mongodb/8.0/interface.md#manual-moves-while-migrations-are-disabled)
   across retry and restart, with an independent namespace control.
   Check [initial index builds](../../spec/mongodb/8.0/interface.md#initial-index-builds-for-moverange)
   during `moveRange` with an empty recipient, followed by indexed
   updates and recovery.
   Build and [repair indexes through the router](../../spec/mongodb/8.0/interface.md#index-builds-on-two-owners).
   Verify the raw reply by owner, both physical catalogs, the common
   listing and a C driver request for two models.
   Check [index removal](../../spec/mongodb/8.0/interface.md#removing-ready-indexes)
   and preservation of the complete ready catalog after invalid selections.
   Exercise [partial index cleanup](../../spec/mongodb/8.0/interface.md#removing-a-partially-installed-index)
   from either owner before and after restart. Track interruption
   between member commits separately from a prepared partial catalog.
   Check [routed index changes with one owner offline](../../spec/mongodb/8.0/interface.md#index-requests-with-an-unavailable-owner)
   and restore the common index set after rejoining the interrupted member.
   Exercise [partial results across cursor batches](../../spec/mongodb/8.0/interface.md#cursor-batches-during-shard-loss)
   during initial and subsequent loss. Distinguish complete buffered
   replies from incomplete batches. Check [C client iteration](../../spec/mongodb/8.0/interface.md#c-driver-iteration-with-a-missing-owner)
   with a missing owner, including omission and explicit denial.
   For [loss between C cursor calls](../../spec/mongodb/8.0/interface.md#shard-loss-between-c-cursor-calls),
   check the healthy first batch and new batch size before stopping
   the second member. Verify both the monitored reply and the rows
   returned by iteration against a single allowed outcome.
   The two-address profile exercises all 66 ordinary pinning programs
   with one transaction participant. The separate
   [router fault suite](../../spec/mongodb/8.0/README.md#router-faults)
   links 64 targeted operations to 62 distinct transactions.
   A separate [application exception check](../../spec/mongodb/8.0/interface.md#published-pin-transitions)
   covers the interrupted insert in both the transaction and runner suites.
   Check the [C error label lookup](../../spec/mongodb/8.0/interface.md#interrupted-first-statements)
   on both interrupted first statements, including partial names and
   repeat lookups on the same reply.
   The [shared snapshot checks](../../spec/mongodb/8.0/interface.md#a-snapshot-across-two-primary-shards)
   cover two participants with at most one writer. The
   [two-writer checks](../../spec/mongodb/8.0/interface.md#a-transfer-with-two-writers)
   distinguish commit, repeated commit and abort in both directions.
   Track [transaction counters](../../spec/mongodb/8.0/interface.md#transaction-accounting-by-role)
   separately on the router and the two primaries. Check each commit
   category against participation and writes, and sample prepare outcomes.
   Check the same invariants with public
   [C transaction calls](../../spec/mongodb/8.0/interface.md#c-driver-transfer-across-databases)
   and watch the pinned router and saved recovery token.
   The [paired restart schedules](../../spec/mongodb/8.0/interface.md#recovery-of-a-two-shard-transfer)
   cover an open transaction, abort and commit, followed in the
   committed case by an explicit retry. Check
   [recovery counts](../../spec/mongodb/8.0/interface.md#commit-recovery-on-another-router)
   after restart and on a second live router. Review the isolated
   change in an unrelated commit count during restart. The
   [commit interruption suite](../../spec/mongodb/8.0/interface.md#commit-request-and-reply-loss)
   covers request and reply loss on the client connection. Six
   [restart schedules](../../spec/mongodb/8.0/interface.md#interrupting-a-two-shard-commit)
   interrupt both voters after dispatch and require a consistent
   pair in a fresh snapshot. Then [interrupt one voter](../../spec/mongodb/8.0/interface.md#interrupting-a-single-voter)
   and verify the other process survives. Exercise the [three durable boundaries](../../spec/mongodb/8.0/interface.md#known-commit-boundaries-on-durable-mako)
   separately on Mako with zero or one surviving voter. Check
   [loss of access to a router](../../spec/mongodb/8.0/interface.md#losing-access-to-the-first-router)
   from a C client with both voters alive. Establish a causal snapshot
   after reading both starting balances, including when the first
   transaction statement is a write. Keep physical router
   termination separate from this network interruption. Track the
   latest token across successful commit replies. The explicit
   retry after automatic recovery needs further source review.
   The 67 ordinary change stream cases include resumption, document paths,
   catalog notifications and a routed shardCollection event. Of 537
   assertion sites, 383 are mapped and 154 are gated. Extend checks
   for cursor disposal, cross-shard ordering and recovery at topology
   changes.
   Separate pre-dispatch failure, reply loss after execution and an error
   in an otherwise successful reply. Check the recovered state in each
   applicable profile. A relay tests a fault at the client boundary.
   Each server failpoint installation requires a separate witness.
3. **Verify client observations.** Extend public C calls, command logging,
   discovery callbacks, selection and test-runner assertions. Identify every
   composed operation, such as [download by filename](../../spec/mongodb/8.0/interface.md#metadata-retries-and-file-revisions).
   Keep missing optional helpers, unavailable event streams and gated
   deployments visible.

   Check the [loaded driver release](../../spec/mongodb/8.0/interface.md#c-driver-runtime-and-release)
   against the verified archive before using the C adapter in deployments.
   For [local structured logging](../../spec/mongodb/8.0/interface.md#local-structured-logging-settings),
   check name resolution, initial state, explicit overrides and environment
   reload independently of server activity.
   The [local URI suites](../../spec/mongodb/8.0/interface.md#local-connection-string-parser)
   cover 313 published cases and 88 [settings programs](../../spec/mongodb/8.0/interface.md#uri-settings-and-copies).
   They select 47 public URI functions. The client owner programs exercise
   the four remaining read and write policy calls. Review the 22 exclusions
   and the differences between the published expectations and the C
   runner's early validation and warning behavior. Keep actual connections,
   DNS discovery and application of client options separate.

   The [socket programs](../../spec/mongodb/8.0/interface.md#private-socket-and-stream-calls)
   cover both socket headers on private IPv4 pairs. Keep the units
   for connect and accept under review. Exercise the [TLS stream header](../../spec/mongodb/8.0/interface.md#private-tls-streams)
   with private issuers, name checks and buffered binary transfers.
   Partial transfers and other TLS providers remain open.

   The [pool settings programs](../../spec/mongodb/8.0/interface.md#borrowing-and-configuring-pooled-clients)
   check independent borrowers, capacity increases, application names,
   wrapper metadata and Stable API inheritance. Check [TLS option overrides](../../spec/mongodb/8.0/interface.md#certificate-users)
   on a standalone client and both pool checkout methods before the
   first authenticated request. Check [socket timeout restoration](../../spec/mongodb/8.0/interface.md#socket-timeout-restoration)
   when the same borrower returns after an idle interval or a read timeout.
   Track [owned topology descriptions](../../spec/mongodb/8.0/interface.md#owned-topology-descriptions)
   across discovery and shutdown, including reads with missing tags.
   The [direct discovery checks](../../spec/mongodb/8.0/interface.md#direct-discovery-callbacks)
   cover all nine callbacks through client destruction after a successful
   or interrupted first handshake. Extend them to repeated discovery.
   Verify resizing with blocked waiters and handshake contents on each
   new socket separately.

   All 43 declarations from the collection header have an explicit call.
   The [direct collection checks](../../spec/mongodb/8.0/interface.md#direct-collection-calls)
   exercise write flags, returned images, rename effects, owner preference
   and index model lifetime. Track the remaining options separately.
   The [direct database checks](../../spec/mongodb/8.0/interface.md#direct-database-calls)
   add disposable database and account lifecycles, including denied
   removal and public metadata under TLS. All 26 declarations in
   the database header have a call. Both deprecated client listing
   helpers also have checks before and after dropping the database.
   Exercise [client reset and destruction](../../spec/mongodb/8.0/interface.md#client-reset-and-destruction)
   on a primary and a router. Track stale handles and the server
   sessions left for cleanup independently from the client pool.
   Check [error API selection](../../spec/mongodb/8.0/interface.md#error-api-selection)
   on fresh clients. Keep the conflict over the legacy insert error
   domain on a private peer.
   All 12 GridFS bucket declarations and all 36 declarations in the
   [legacy file, list and GridFS headers](../../spec/mongodb/8.0/interface.md#legacy-gridfs-file-handles)
   now have calls. Keep multi-file deletion by filename under review
   on the C peer. Check canonical delete requests and their data
   effects in deployment runs. The [file edits](../../spec/mongodb/8.0/interface.md#random-access-to-a-saved-gridfs-file)
   include overwrites, appends, zero-filled gaps and stable chunk ids.
   Check [direct and buffered streams](../../spec/mongodb/8.0/interface.md#streams-on-open-gridfs-files)
   across normal and failure cleanup. Keep the GridFS flush and close
   return values under review on the private peer. Test
   [caller-owned transfers](../../spec/mongodb/8.0/interface.md#transfers-on-caller-streams)
   across I/O boundaries and faults. The [partial transfers](../../spec/mongodb/8.0/interface.md#partial-transfers-on-caller-streams)
   cover failures after a successful prefix and short writes on a
   private peer. Extend server write failures to check when orphaned
   chunks must be left untouched.

   The [driver helper suite](../../spec/mongodb/8.0/README.md#driver-helpers)
   separately checks 17 by-name downloads and four disabled-retry
   clients across 19 programs. With the authenticated replica,
   all 618 retryable-read assertions now have a source mapping.
   Seven further helper programs cover GridFS renames and write
   concern failures, plus wildcard index drops in a causal session
   and under a write concern error. Nine more exercise the public
   Rust driver methods for single-document reads, listing index names
   and dropping indexes under [overload](../../spec/mongodb/8.0/interface.md#client-backpressure).
   The deprecated map-reduce helper has a dedicated write concern
   error and output check on an isolated legacy driver.
   See the [private client timing
   check](../../spec/mongodb/8.0/progress.md#private-client-timing-check)
   for the effect of shorter monitoring intervals.

   All 58 ordinary logging and monitoring cases have a named witness.
   Among the 319 assertion sites in this family, 277 have a full
   mapping and 42 are gated. Each of the 534 discovery sites now
   has a full mapping (520) or a gate (14). The supplemental
   [connection identifiers](../../spec/mongodb/8.0/interface.md#public-log-identifiers)
   require a separate execution on a driver with pool monitoring.

   All 52 ordinary [runner examples](../../spec/mongodb/8.0/interface.md#unified-runner-event-groups)
   have a witness. Of their 312 sites, 290 have a source mapping,
   21 are gated and one explicitly ignores both result and error.
   All 43 ordinary discovery cases have a witness. Run the
   [public pool suite](../../spec/mongodb/8.0/README.md#pool-events)
   separately to observe background population, interruption, overload
   and election events. Report the primary C checks and supplemental
   event observations under their own driver identities. The 98 C
   runner exclusions remain visible across all families.
   See the [pool checkpoint](../../spec/mongodb/8.0/progress.md#public-pool-assertions).

   Run the [discovery fault suite](../../spec/mongodb/8.0/README.md#discovery-faults)
   separately for the initial handshake. Four selection failures and
   three failed heartbeats require the published application filter,
   a rise in the server counter and cleanup after pool destruction.
   The 19 [recovery programs](../../spec/mongodb/8.0/interface.md#installed-recovery-controls)
   also check the point placement, entry counts and stored documents.
   Keep the independent relay and event observers for transport and
   pool assertions.
   The [pool fault suite](../../spec/mongodb/8.0/README.md#pool-faults)
   exercises seven control operations in six of the C runner exclusions.
   Eight further schedules observe pool clears during recovery with
   the published faults. A ninth, fault-free case in `pool-events`
   checks the streaming timeout window. Together they cover 14
   [event waits and counts](../../spec/mongodb/8.0/interface.md#pool-clear-counts-during-recovery).
   Its observer is PyMongo. Keep those results separate from libmongoc.

   The [test-only server controls](../../spec/mongodb/8.0/progress.md#private-server-test-controls)
   have independent startup, counter, selection and failure checks.
   Run [server-faults](../../spec/mongodb/8.0/README.md#server-faults)
   for 112 backpressure programs, 32 GridFS downloads, five runner
   reads, three interrupted session or transaction programs and
   28 standalone write concern cases, nine CRUD controls, 13 retryable writes, 37
   [commit interruption cases](../../spec/mongodb/8.0/mongo80/server_commit.py),
   22 change stream cases, including 15 after cursor checkout,
   five implicit reads, one monitored acknowledgment retry and
   five [command filter controls](../../spec/mongodb/8.0/mongo80/server_log_controls.py).
   Require installation, an exact entry count and cleanup for each
   source operation. Extend this protocol to lost transaction
   replies. Keep the grouped insert counter under
   [mandatory review](../../spec/mongodb/8.0/progress.md#retryable-writes-interrupted-at-commit).
4. **Resolve release blockers.** Revisit mandatory source conflicts using
   pinned text or code. Preserve both directions of immediate compaction
   changes. A later successful run does not resolve
   ambiguous timing. Publish new full checks with outstanding issues by
   profile before making a release decision. The metadata diagnostic
   model covers all 18 published inconsistency types with offline
   catalogs. Use [cross-shard index checks](../../spec/mongodb/8.0/interface.md#cross-shard-index-diagnostics)
   for ordinary index differences and repairs. Track live verification
   of each diagnostic separately from offline examples.

</details>

## Working cadence

For V1 maintenance, start with the affected behavior in the scope register.
Use `units` for focused Rust regressions and [offline modules](../../spec/mongodb/8.0/README.md#quick-offline-iteration)
for changes to the runner. Exercise the affected history in memory, then
run the [V1 checks](../../tests/mongodb/validation/core-v1/README.md#reproduction)
at a release checkpoint. Use durable storage for every restart assertion.
Only a new contract revision calls for a new [reference audit](../../spec/mongodb/8.0/completion.md#iteration).
Keep uncovered forms in the broader backlog.

<details>
<summary>Full-suite scheduling and distributed deployments</summary>

Inspect the [compiled contract](../../spec/mongodb/8.0/README.md#inspect-a-contract-before-execution)
with `export --case NAME`. Each named history has a digest covering
symbolic inputs, result predicates, source citations and review
status. Check in a reviewed manifest with generator changes. Verify
the same selected histories before executing any target. A synthetic
peer remains a separate driver check. Reports cannot supply inputs
to the generator or replace a locked history.

Take the smallest high-value missing obligation, starting with connection
and data integrity. Read its sources, add the rule and a rejecting example,
then run the offline gate. Use memory for rapid iteration. After freezing
the contract, independent runs on durable storage, memory and MongoDB
8.0 can proceed concurrently. Revisit the
inventory after each slice. Leave a failing rule visible with its ID, profile
and reason if the current slice cannot close it. No accuracy percentage can be
inferred from the number of passing examples.

For Rust regressions, `units` runs an [explicit list](../../tests/mongodb/contract/rust_units.txt)
of implementation tests with exact names. Substring filters can also
match retired tests that use recorded replies. Keep those out of this workflow.

For quick feedback, [select offline modules](../../spec/mongodb/8.0/README.md#quick-offline-iteration)
with `check --module test_router_options` or another exact module name.
Then run `check`, a focused `run memory --suite <family>`
and `run memory --suite fast`. Each of these runs the full offline tests
after compiling the contract. Up to six test workers share the
compiled inputs within an invocation. Use `--check-jobs 1` to diagnose
an individual failure serially. The fast suite defers restart histories,
three-voter deployments, shell collection methods,
read-limit workloads, active query sampling, automatic resharding, successful collection movement and key removal
and the background purge waits for pre-images and TTL data. Exercise those directly when touching
the relevant rules. Keep the default full runs on each applicable
target for checkpoints. Use the frozen Git index for long runs.
Automatic resharding, completed collection movement, both full key removals and the zone and
collation rejection cases get independent deployments. Start them first.
Allow ten background workers on Mako and six on MongoDB. Keep one large
Mako deployment on the foreground thread and overlap other independent
groups within this limit. At most two workers run three-voter groups.
Record deployment durations in plan order and the slowest individual
histories. Preserve
every applicable history, including its setup and review requirements.

For client behavior that depends on a controlled handshake or failure,
use [the synthetic peer](../../spec/mongodb/8.0/README.md#driver-tests-without-a-database)
and the pinned C library. Use `driver-model --offline --suite all` to
share contract verification and adapter preparation across the local
checks and private peers. Keep their reports separate. Derive every reply from the contract before
opening the connection. Record client-only verdicts separately. A split
batch, for example, requires checks for each frame, event and item error
position. This does not establish any server's write semantics.

Keep [the contract guide](../../spec/mongodb/8.0/README.md) current with
runnable commands, covered domains, exclusions and the next open work.
Use the [profile matrix](../../spec/mongodb/8.0/coverage.md) to choose
the next missing behavior. Regenerate it with `coverage --matrix` at
each review checkpoint. Read target verdicts separately in the
[milestone log](../../spec/mongodb/8.0/progress.md).
The old checkpoint's pending `dbCheck` and `waitForFailPoint` work must
also pass through source review before receiving any credit.

## Two-shard work within milestone 4

Use a config shard and one independently started data shard. Give each
a distinct replica set name, loopback listener and storage directory.
The [deployment procedure](https://www.mongodb.com/docs/v8.0/tutorial/deploy-shard-cluster/)
allows a single member per set for testing. Use a private router. Bind
addresses from the processes the runner owns. Exclude external seeds,
production traffic and credentials. Keep existing one-shard histories
on their original profile so that a new assumption cannot change them.

1. **Membership.** Establish two writable primaries. Register the empty
   data shard under an explicit name. Check member identity before and
   after registration, invalid options without a membership change,
   unordered membership on the router, the published config metadata
   and a separate C client view. A failed bootstrap blocks its dependents.
2. **Placement.** Assign two application databases explicitly, one per
   shard. Reject a conflicting assignment and preserve both owners.
   Use the router for writes and cursor reads. Check the selected owner
   independently and establish that the other shard has no copy.
   Include updates, deletions, C client operations and durable restarts.
3. **Movement and loss.** Track ownership and retained data through
   primary changes and range movement. Require reads across owners,
   explicit partial-result behavior during a controlled loss, repair
   and absence of missed or duplicate rows. Confirm draining and
   removal of an empty shard. Keep rollback and distributed transaction
   recovery open until separately modeled.
4. **Transaction participants.** Start with [one remote participant](../../spec/mongodb/8.0/interface.md#transactions-on-the-second-shard).
   Require private reads, committed placement, abort and a new
   transaction on the same session. Then test a snapshot with one
   writer and a second reader, including an outside write before the
   second read. Add one writer per shard, explicit abort and a durable
   commit decision. Require the data member to preserve private changes
   before the config member records its decision with its local writes.
   Retain both records until the data member confirms completion.
   Exercise interruption before and after that decision, durable
   restart and repeated completion before claiming recovery.

For each step first specify observable transitions and counterexamples.
Run source, model and independent target gates before assigning credit.
A catalog entry establishes membership only. Claim data placement or
movement only after the corresponding data checks pass.

The first bounded cases for all four steps are executable. See
[membership and placement](../../spec/mongodb/8.0/interface.md#second-shard-membership),
[collection moves](../../spec/mongodb/8.0/interface.md#unsharded-collection-movement),
[range migration](../../spec/mongodb/8.0/interface.md#one-interior-chunk-on-a-second-member),
[loss of an owner](../../spec/mongodb/8.0/interface.md#one-unavailable-range-owner)
and [one remote participant](../../spec/mongodb/8.0/progress.md#one-remote-participant).
Keep the next checks separate. Specify mixed-owner write batches with
ordered errors, range selection by endpoints, loss between cursor
batches, repeated movement, recovery during handoff and C driver
behavior for each applicable operation. Require independent evidence
before expanding the supported deployment profile.

## Milestone status

The [published CRUD programs](../../spec/mongodb/8.0/interface.md#published-crud-programs)
connect the 238 ordinary 8.0 candidates in the pinned C driver's CRUD
directory to 229 deployment histories and nine synthetic peer cases.
Review the [source index](../../spec/mongodb/8.0/README.md#published-driver-cases)
for assertion scope. Each new driver family needs input extraction,
independent model predictions, a check of the published assertions and
a named history before it can count toward this milestone.

The [checkpoint log](../../spec/mongodb/8.0/progress.md#5-release-audit)
identifies each tested contract by digest. The source inventory is
reproducible. The selected standalone core has passed in its applicable
profiles. Document semantics and deployment work continue in parallel
with the release audit. The [routing and redistribution checkpoint](../../spec/mongodb/8.0/progress.md#routing-and-redistribution-checkpoint)
includes process recovery, authenticated clients on a private single-member
replica, a router with one config shard, chunk and zone administration,
key changes and concurrent writes. The
[maintenance and three-voter checkpoint](../../spec/mongodb/8.0/progress.md#maintenance-and-three-voter-checkpoint)
adds driver discovery, an election with a frozen voter and an isolated
secondary interruption. The
[files and quorum changes checkpoint](../../spec/mongodb/8.0/progress.md#files-and-quorum-changes-checkpoint)
adds a live change to an index build quorum, GridFS streams, process
administration and log rotation. The
[certificate schedules](../../spec/mongodb/8.0/progress.md#live-certificate-replacement)
check existing and new TLS connections across reload and repair.
The [time series model](../../spec/mongodb/8.0/interface.md#time-series-collections)
adds measurement identity, catalog changes, routing and cursor
continuation with the actual returned namespace. Background deletion
has an independent control with expiration disabled. The
[operations and measurements checkpoint](../../spec/mongodb/8.0/progress.md#operations-and-measurements-checkpoint)
also covers controlled shutdown and audit restrictions. Later schedules
check [clustered index recovery](../../spec/mongodb/8.0/progress.md#clustered-index-metadata-and-recovery),
index options, namespace moves, validation modes and
[partial read flags on healthy shards](../../spec/mongodb/8.0/progress.md#routed-batches-and-migration-options).
The [collection options and routing checkpoint](../../spec/mongodb/8.0/progress.md#collection-options-and-routing-checkpoint)
precedes [certificate login](../../spec/mongodb/8.0/progress.md#certificate-login),
the [restricted metadata checks](../../spec/mongodb/8.0/progress.md#encrypted-metadata-boundaries)
and the [included field audit](../../spec/mongodb/8.0/progress.md#included-field-tables-and-address-restrictions).
The [identity and shared field checkpoint](../../spec/mongodb/8.0/progress.md#identity-and-shared-field-checkpoint)
precedes the [candidate key measurements](../../spec/mongodb/8.0/interface.md#candidate-shard-key-measurements)
and [restricted administration probes](../../spec/mongodb/8.0/interface.md#restricted-administration).
The [full status checkpoint](../../spec/mongodb/8.0/progress.md#full-checkpoint-after-additional-status-coverage)
is followed by [three-member maintenance](../../spec/mongodb/8.0/progress.md#follower-maintenance-and-source-selection),
[negotiated compression](../../spec/mongodb/8.0/progress.md#wire-compression-and-client-preferences)
and [legacy handshake checks](../../spec/mongodb/8.0/interface.md#the-80-handshake-exception).
The [public C inventory](../../spec/mongodb/8.0/README.md#public-c-declarations)
includes declarations reached through indirect headers. Use the current
denominator for planning. Earlier totals describe their own snapshots.
An independently versioned shell invokes the method where the manual
only gives helper syntax. Its traffic supplies no command grammar.
Keep the option denominator tied to the extracted tables. A complete
audit also needs syntax blocks, helper arguments, prose, conditional
dependencies, defaults and failure effects.
Remote migrations, partial results during shard loss, rollback and network
partitions remain open. The [text, BSON and calendar checkpoint](../../spec/mongodb/8.0/progress.md#text-bson-and-calendar-checkpoint)
adds signed epoch and unsigned ObjectId boundaries, date operations,
regular expressions, Decimal128 and binary conversions. The
[statistics and graph checkpoint](../../spec/mongodb/8.0/progress.md#statistics-and-graph-checkpoint)
covers bounded window calculations, fill and densification, quartiles
and cyclic graph traversal. The [schema, text and geospatial checkpoint](../../spec/mongodb/8.0/progress.md#schema-text-and-geospatial-checkpoint)
adds schema validation and repair, indexed text search, regions and
distance ordering through C driver cursors and recovery. The
[sessions and sampling checkpoint](../../spec/mongodb/8.0/progress.md#sessions-and-sampling-checkpoint)
adds stored session identity, query analyzer permissions, sampled
requests and expiry, sharded catalog metadata, hosted search
restrictions and local rank fusion. The
[operator and scripting checkpoint](../../spec/mongodb/8.0/progress.md#operator-and-scripting-checkpoint)
adds server-side scripting, hashed-key examples, large change stream
events, query statistics privileges and a syntax audit of required
driver events. The
[operator notice table](../../spec/mongodb/8.0/coverage.md#operator-notices-and-uncited-pages)
lists uncited pages and explicit scope limits. Recorded source conflicts remain release
blockers. A row with a successful case still needs
option, failure, state and deployment review. No whole command or
deployment has cleared the release gate.

For scope review, start with the notices in the matrix. Three search
index commands require Atlas. The five internal commands include one
removed command. Nine command-level deprecations carry separate
annotations. Keep these labels independent of conformance. In particular,
deprecated behavior can still matter to an 8.0 client. Check prerequisites
and deployment scope individually for every remaining page.

</details>
