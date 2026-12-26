# MongoDB 8.0 interface completion plan

## Milestones

The [V1 roadmap](../../../docs/architecture/mongodb-8-roadmap.md#milestones-and-exit-conditions)
sets the scope and exit conditions for the core document database
specification. The [V1 register](v1/README.md) freezes 142 required
behaviors. Mako implementation and validation remain on hold.

## V1 scope register

The versioned [register](v1/register.json) references the [rules](rules.json).
Start from the [V1 command list](../../../docs/architecture/mongodb-8-roadmap.md#v1-scope)
and reconcile it with the [command inventory](inventory/commands.jsonl),
[operator roles](coverage.md#operator-pages), [driver review](driver-review.md)
and [published assertions](coverage.md#published-assertions).

1. Give each observable behavior a stable ID. Record its source, command
   or driver method, option or operator, preconditions, required result
   and applicable deployments. Include obligations missing from the rules.
2. Classify it as **required**, **optional**, **out of scope** or
   **undecided**. Record a reason for exclusions and split entries that
   mix profiles. Resolve all undecided entries before freezing V1.
3. Link the rule IDs, named [histories](histories.sha256), relevant steps
   or calls and required evidence for each profile. Review setup and
   cleanup dependencies. Leave missing links visible as work to do.
4. Publish the initial counts and the ordered list of missing cases.
   Version later scope changes with a rationale and show what changed
   in the totals. A failed check alone cannot justify an exclusion.

For example, a GridFS upload can exercise both a compound unique index
and cleanup after a partial stream write. Give duplicate-key rejection
and its stored effects an independent V1 case. Count driver-specific
cleanup under optional GridFS. Selecting all `insert` histories or
discarding a whole driver suite would lose that distinction.

Start with a batched read to check the register before expanding it.
Link `find.batch` and `cursor.open` to the first batch. Follow the handle
through `cursor.more` and `cursor.end` to exhaustion. In a separate case,
kill the live handle under `cursor.kill` and verify that a subsequent
`getMore` fails under `cursor.closed`. A successful first batch alone
leaves this workflow open.

## V1 release checks

The [V1 audit](validation/core-v1/README.md) records the two scope
revisions, source decisions and release checks. The earlier [full audit](validation/README.md#latest-full-audit)
covers the broader inventory and has no V1 verdict.

- [x] **M1.** Publish the reviewed register and its selection list.
  Account for every required behavior, including those with no evidence.
- [x] **M2–M4.** Every required behavior has sourced success and rejection
  cases where applicable, boundary examples, and checks for permitted
  state changes. Verify writes with an independent read. Include
  counterexamples that the offline checker must reject.
- [x] **M5.** Resolve disagreements against the [source hierarchy](#evidence-and-decisions).
  Retain conflicting predictions and their original outcomes. Identify
  the controlling rule for each release and deployment before rerunning
  it. Passing an alternative gives no credit to the failed rule.
- [x] **M6.** Reproduce source extraction and the history manifest under
  two hash seeds on a frozen revision. Run the complete offline checks.
  Record the selection list, source and harness digests, versions and
  report hashes.
- [x] **M6.** Reconcile the register with MongoDB and real C driver
  reports from that revision. Require a passing verdict at every
  required position on each applicable profile. A private peer can
  establish driver behavior only. Missing, interrupted, skipped or
  unobserved required checks block release.
- [x] **M6.** Publish the scope register, executable specification,
  reproduction instructions and evidence by profile. List exclusions
  and optional failures separately. Only then hand the frozen contract
  to a future Mako implementation phase.

## Full-interface checkpoints

The full audit baseline was commit `44b526e77`, contract
`04eb770d7eb64168`, with 2,529 rules and 3,903 histories. The
[reference audit](validation/README.md) accounts for the baseline
and the [decision ledger](reviews.json) tracks the original 117 questions.

These historical counts describe the full reference runs. See the
[iteration procedure](#iteration) for focused checks.

The [CRUD argument audit](validation/crud-arguments.md) accounts for
each declared single-option position on the 8.0 method and write model
bindings. Other values, interactions, prose obligations and disputed
observations remain part of the driver review.

The [conditional reply audit](validation/README.md#conditional-replies-and-recovery-counters)
records the first 54-selection run with explicit parent counts and a
separate disabled-chaining observation. Every scheduled MongoDB step
has a verdict. There are 50 failed steps, 54 failed private C programs
and 296 failed independent public checks at that checkpoint.

The [command audit](validation/README.md#command-and-option-evidence)
adds passed and planned positions per command. It reconciles 67,451
MongoDB steps, with 74 failed comparisons and no unexamined tails.
Of 461 manual options, 455 have passing positive cases. Four attempts
to log a rotation comment fail the required file check. Two audit
options require Enterprise and three shutdown options use clean exits.

The [rule audit](validation/README.md#rule-and-operator-evidence)
reconciles 71,022 MongoDB steps at `aa7bca89c`. Of 3,492 scheduled
rules, 3,272 passed everywhere, 104 passed in part and 116 had no
passing evidence. The latter include 84 independent public checks,
17 deployment rules and 15 private libmongoc rules. All 320 operator
roles have a passing C event. The separate expression use of
`$vectorSearch` has rejection evidence only.

The [operator audit](validation/README.md#operator-constraints-and-conditional-replies)
covers 8,182 histories at `26542939a`. All 81,092 MongoDB steps were
checked. There were 77 failed steps, 54 failed private C programs and
355 failed independent public checks. All 3,682 rules were scheduled.
Of 849 paired operator constraints, 847 passed on both the raw and
C paths. Two `$dateFromString` cases disagreed on both paths.

The [call audit](validation/README.md#private-calls-and-server-verdicts)
at `74d9a0ca7` gives a verdict for every MongoDB step. Of 87,170
steps, 90 failed. All 3,740 rules were scheduled. Of the 4,537 private
C calls, 44 failed individually. Ten additional programs failed
their peer requirements. The separate check at `1d773d4fd` leaves
91 calls blocked by missing inputs and 55 without an individual
verdict in the ten peer failures. See the report for the frozen counts.

The [membership audit](validation/README.md#role-membership-and-outstanding-comparisons)
at `ddb8946b9` covers all 9,202 histories and 3,789 rules. Every
MongoDB step has a verdict. The [comparison index](validation/findings.md)
traces 97 failed steps and 54 failed programs to 37 topics. It also
compares 420 independent predictions with the primary verdicts on the
same replies. The 91 calls blocked by missing handles and the 55
without individual verdicts receive no call credit.

The [replication and assertion audit](validation/README.md#replication-and-published-driver-assertions)
at `9784f12b3` covers 9,686 histories and 3,922 rules. The
[updated index](validation/replication-findings.md) identifies 113
failed MongoDB steps, 54 failed private C programs and 476 failed
independent checks. All 6,303 modeled published assertions have a
verdict, with nine differences in four cases. Another 2,400 sites
are gated and two explicitly ignore the outcome.

The [option audit](validation/README.md#isolated-option-controls)
at `88f61e67f` accounts for 10,192 histories and 3,984 rules.
All 95,147 MongoDB steps received verdicts. The
[index](validation/option-findings.md) records 141 failed steps,
54 failed private programs and 508 failed independent checks.
Of 460 distinct option paths, 455 have a passing positive request
and 193 have a [passing contrast](validation/option-coverage.md).
The first attempt with 13 unchecked steps is archived separately.

The [typed option audit](validation/README.md#typed-option-evidence)
at `b66d66a984` covers 10,610 histories and 4,083 rules. All
99,976 MongoDB steps received verdicts. The [index](validation/typed-findings.md)
groups 340 failed steps and 54 failed private programs into 50 topics.
Of 641 independent comparisons, 116 passed. The
[option table](validation/typed-coverage.md) identifies 373 paths
with a passing isolated comparison and twelve paths still missing
a predicted type rejection. Later focused checks have separate digests.

The [release field audit](validation/README.md#release-field-declarations)
at `6611347cfb` covers 11,409 histories and 4,204 rules. All
108,775 MongoDB steps received verdicts. The [index](validation/declared-findings.md)
groups 358 failed steps and 54 failed private programs into 51 topics.
Of 662 independent comparisons, 134 passed. Fourteen explicit nulls
and five binary metadata requests passed the independent prediction
while failing the primary one. Later release input controls are separate.

The [release input audit](validation/README.md#release-input-controls)
at `ce7b6bdcb9` covers 11,483 histories and 4,220 rules. All
109,766 MongoDB steps received verdicts. The [index](validation/input-findings.md)
groups 360 failed steps and 54 failed private programs into 53 topics.
Of 663 independent comparisons, 137 passed. The first [release path
report](validation/input-coverage.md#release-input-declarations) records
passing single-field contrasts on 701 of 707 paired paths.

The [command argument audit](validation/README.md#command-arguments-and-encrypted-fields)
at `7e5c03f0e6` covers 11,809 histories and 4,280 rules. Of 112,299
MongoDB steps, 111,875 passed and 424 failed. All 64 new differences
match an independent interpretation of role revocation or encrypted
field rules. The [index](validation/bindings-findings.md) records
947 independent comparisons and all 54 private program failures.
The [release details](validation/bindings-coverage.md#release-input-declarations)
separate multiple occurrences from single-field contrasts.

The [boundary audit](validation/README.md#boundary-and-driver-controls)
at `58faffa59b` covers 11,972 histories and 4,308 rules. All 114,204
MongoDB steps have verdicts. The original selection had 465 failures
and the latest matching reports have 464. The [index](validation/boundaries-findings.md)
separates 282 second matches, 50 double failures and 132 failures
without another prediction. The [repeat record](validation/boundaries-repeats.json)
preserves three differing observations. The 54 private C program
failures remain after all 34 additional URI control programs passed.

The [calendar and arithmetic audit](validation/README.md#calendar-and-arithmetic)
at `b794b63688` accounts for 12,172 histories and 4,347 rules.
MongoDB passed 116,037 of 116,799 steps. The [comparison index](validation/calendar-findings.md)
groups all 762 failed steps and 54 failed private programs. The
300 newly failing positions include 175 second matches, two calendar
inputs where neither prediction matched and 123 arithmetic trials
without a separate comparison.

The [strict field audit](validation/README.md#strict-version-one-fields)
at `445b660fe1` covers 12,425 histories and 4,387 rules. MongoDB
passed 117,809 of 118,612 steps. The [index](validation/strict-findings.md)
accounts for all 803 failed steps and 54 failed private programs.
Of 90 first unstable field paths, 87 have isolated trials and 81
passed every associated history. Two interrupted selections are
preserved separately.

The [stable declaration audit](validation/README.md#stable-declaration-acceptance)
at `8cfc376e2c` covers 12,965 histories and 4,442 rules. MongoDB
passed 120,583 of 121,383 steps. The [acceptance report](validation/stable-accepted.md)
shows strict successes for 212 of 232 command-specific declarations
and all 20 shared arguments. All 32 distinct restriction pairs passed.
There were 800 failed MongoDB steps and 54 failed private programs.

The [private driver audit](validation/README.md#private-driver-profiles-and-command-evidence)
at `fabe32b8c7` covers 12,981 histories and 4,452 rules. MongoDB passed
120,798 of 121,597 steps. The [private index](validation/profiles-private.md)
records 54 program failures, each alongside a passing release control.
Both wire and C paths have strict successes for 197 local declarations
and 16 shared arguments.

The [sampling audit](validation/README.md#sampling-and-deadline-evidence)
at `3e1693118e` covers 13,119 histories. MongoDB passed 122,795 of
123,616 steps and the private driver passed 665 of 719 programs.
A separate correction to the split plan check leaves two mismatches
at exactly 5 percent on the focused sharded run.

The [required event audit](validation/README.md#required-c-events-for-every-active-command)
at `5b437416fe` checks all 158 active commands through required C
events. There are 154 with passing success replies, one with clean
exit and three with Enterprise-only successes. MongoDB passed
123,104 of 123,917 steps. The private driver passed 665 of 719
programs. All 4,512 rules were scheduled.

The [projection audit](validation/README.md#projections-and-modification-images)
at `fee7328d7a` covers 14,651 histories. MongoDB passed 130,089
of 130,907 steps. All six new projection disagreements involve
date parsing. The private driver passed 665 of 719 programs.
All 4,542 rules were scheduled.

The [conditional control audit](validation/README.md#conditional-controls-and-strict-visibility)
at `1c8e71e244` covers 14,695 histories and all 4,562 rules.
Each of 375 conditional cases has an independently passing control.
The original gated assertions still require their own environments.
MongoDB passed 131,501 of 132,318 steps. The private driver passed
665 of 719 programs.

The [expression audit](validation/README.md#expression-results-and-calendar-inputs)
at `3f57d58059` covers 16,199 histories and all 4,592 scheduled rules.
MongoDB passed 139,680 of 140,512 steps, with no gaps in execution.
Of 832 failures, 682 matched independent source predictions. The
private C suites passed 665 of 719 programs.

The [bulk audit](validation/README.md#bulk-messages-and-partial-results)
at `7b71156746` covers 16,236 histories and 4,615 rules. MongoDB
passed 140,010 of 140,845 steps. Three new bulk discrepancies
matched another source prediction. A pool count differed again in
two of twenty separate repeats. The C suites passed 665 of 719 programs.

The [collection name audit](validation/README.md#collection-names-and-routed-commands)
at `098fe121ee` covers 16,436 histories and 4,651 rules. MongoDB
passed 141,414 of 142,249 steps. Every scheduled step had a verdict.
The original router's single-shard counter differed once during a
commit retry. All 20 isolated repeats passed. The private C suites
passed 665 of 719 programs.

The [cursor recovery and namespace audit](validation/README.md#cursor-recovery-and-namespace-validation)
at `69d06f9ee4` covers 16,468 histories and 4,678 rules.
MongoDB passed 141,653 of 142,489 steps. No scheduled steps were
skipped. One pool observation left a published assertion unconfirmed.
The private C suites passed 675 of 729 programs.

The [change stream audit](validation/README.md#numbered-change-stream-scenarios)
at `5b6dcba277` covers 16,482 histories and 4,699 rules.
MongoDB passed 141,832 of 142,667 steps. Each scheduled step and each
of the 6,303 modeled published assertions has a verdict. The private
C suites passed 675 of 729 programs.

The [retry audit](validation/README.md#retry-selection-and-pool-events)
at `2d6370acd0` covers 16,515 histories and 4,736 rules.
MongoDB passed 142,061 of 142,899 steps. Each scheduled step and
each of the 6,303 modeled published assertions has a verdict.
The private C suites passed 680 of 734 programs. Both new
retryable write differences have matching C predictions.

The [session audit](validation/README.md#session-reuse-and-clock-propagation)
at `3c90d0cda3` covers 16,561 histories and 4,756 rules.
MongoDB passed 143,044 of 143,887 steps. Every scheduled step had a
verdict. Six comparisons of unused UUIDs matched independent C
predictions. The private C suites passed 680 of 734 programs.

The [session method audit](validation/README.md#session-method-coverage)
at `b9506ce05b` covers 16,615 histories. All 144,693 MongoDB steps
had a verdict. Of 846 differences, 695 matched the second prediction.
All 47 method pairs check the exact sessions returned on cleanup.
The private C programs passed 680 of 734 cases.

The [transaction and GridFS audit](validation/README.md#transaction-and-gridfs-prose)
at `d5a4cd660b` covers 16,628 histories. All 145,320 MongoDB steps
had a verdict. Of 844 differences, 695 matched a second prediction.
All new histories passed. The 31 private C selections passed 680
of 734 programs.

The [BSON corpus and storage audit](validation/README.md#bson-corpus-and-storage)
at `7d2ad5d45b` covers 18,877 histories. Of 145,503 MongoDB
steps, 144,657 passed, including all new storage checks. The 34
private C selections passed 2,857 of 2,916 programs. Five corpus
differences also appear in the C release's exclusion list.

The [URI diagnostics and logging audit](validation/README.md#uri-diagnostics-and-command-logging)
at `8eb51f6c72` covers 19,062 histories. MongoDB passed 147,838
of 148,682 steps. The private C suites passed 3,035 of 3,094 programs.
The two checks that varied in the preceding audit passed again.

The [DNS audit](validation/README.md#dns-discovery-and-polling)
at `4d3c8b7c04` covers 19,262 histories and 71 selections.
MongoDB passed 147,836 of 148,682 steps. The private C suites
passed 3,233 of 3,294 programs. The separate 528 live DNS runs
passed. Two private programs differed on resolution order.

The [monitoring audit](validation/README.md#handshake-and-server-monitoring)
at `3707dd9325` covers 19,403 histories and 72 selections.
MongoDB passed 148,013 of 148,887 steps and the private C driver
passed 3,239 of 3,300 programs. The audit retains the original
replica timeout and the separate run covering the 23 missed steps.

The [driver prose audit](validation/README.md#driver-prose-and-dns-deployments)
at `6699c1660c` covers 19,578 histories and all 72 selections.
Of 150,810 MongoDB steps, 149,845 matched, 920 failed and 45 had
no verdict after an interruption. All 45 were exercised on repeat.
Of 3,300 private C programs, 3,239 matched.

The [discovery audit](validation/README.md#discovery-and-driver-programs)
at `7d8cd2afcc` covers 21,416 histories and 5,197 rules. All 155,542
MongoDB steps received verdicts. There were 954 primary differences
and 207 differing private C programs. Use the
[checkpoint](validation/discovery-checkpoint.md) for the remaining
questions and the [comparison](validation/discovery-changes.md) to
distinguish recurring differences from additions and edits.

The [argument and option audit](validation/README.md#crud-arguments-and-option-controls)
at `076f0d98e9` covers 22,251 histories and 5,324 rules. All 160,702
MongoDB steps received verdicts. There were 964 primary differences
and 209 differing private C programs. One deployment failed to stop
after the last step. The [checkpoint](validation/bindings-checkpoint.md)
and [comparison](validation/bindings-changes.md) distinguish rule
gaps from deployment outcomes and new histories.

The [interface and driver review](validation/README.md#interface-and-driver-review)
at `debb88f6ab` covers 23,269 histories and 5,474 rules. Of these, 4,920
passed everywhere. The [rule index](validation/interfaces-rules.md)
locates 554 with incomplete evidence. Of 163,775 MongoDB steps,
1,030 differed and 41 were unchecked. All 41 passed in a separate
repeat. The [driver evidence](validation/interfaces-driver.md) links
1,057 rules to specific source requirements and records remaining
partial and open entries.

The [monitor audit](validation/README.md#monitors-and-credential-lifetimes)
at `b1e42006ed` covers 23,542 histories. All 165,635 primary steps
have verdicts. Of 5,771 rules, 5,188 passed everywhere, 289 at some
sites and 294 at none. The [rule index](validation/monitors-rules.md)
traces the remaining gaps. The [first run](validation/monitors-initial.md)
preserves the startup failures separately.

The [source review audit](validation/README.md#source-review-audit)
at `fa08d58a93` reconciles all 166,377 steps of the 29 MongoDB
selections and 4,950 private C programs. The [breakdown](validation/reviewed-split.md)
distinguishes alternative predictions from the other rules. No
partial result, gated prerequisite or matching alternative can
close an unresolved rule.

## Evidence and decisions

Use the pinned 8.0 manual, driver specifications and public C driver
documents, source and tests. Where the manual omits the raw protocol or
leaves the applicable release ambiguous, identify the matching MongoDB
8.0.38 declarative interface or published test explicitly. Label any
release-specific restriction. Keep the public requirement visible if an
executable profile conflicts with it. A test result alone cannot define
a rule. No captured response, implementation comparison or previous
target verdict can supply a request or expected value.

A rule specifies its inputs, applicable profile, preconditions, state
transition, reply predicate, permitted variation, failure effect and
citations. For variable outcomes require independent evidence and
observable invariants on every branch. Keep a rejecting counterexample
for each new distinction. Preserve BSON types, document order where
significant and identity across calls. Freeze the complete generated
history before running the corresponding live check.

## Earlier full-interface milestones

These milestones describe the original full-interface effort.
Use the [V1 release checks](#v1-release-checks) for the core release.

1. **Reproduce the baseline.** Verify source extraction and the history
   manifest offline. Run the default MongoDB audit, the separate
   control and observer suites and all private C driver programs.
   Account for every scheduled history, omitted prerequisite, failed
   step, subsequent unexecuted step and unresolved source question.
2. **Close the command and option inventory.** Review all 161 command
   pages including removed, internal, deprecated and managed-service
   surfaces. Supply sourced raw BSON for the remaining shell-only
   case. Distinguish a clean exit, command errors, item errors and
   success. Review arguments, options outside field tables and
   operator roles separately from command success.
3. **Resolve disputed semantics.** Triage all 117 initially flagged
   rules by authority and deployment. Fix demonstrable specification
   or adapter errors. For a documented conflict preserve a falsifiable
   public rule and record exactly which release, profile and source
   are implicated. Separate a lack of evidence from an upstream
   defect. Revisit failures that masked later postconditions.
4. **Complete executable coverage.** Reconcile wire features, BSON
   behavior, operator forms, sessions and stateful deployment changes
   with explicit positive and rejecting cases. Audit the pinned C
   interface and all published assertion sites. Identify the actual
   prerequisites of any gated case and recover usable cases where
   the private deployments can provide them.
5. **Validate and publish.** Reproduce extraction and canonical
   histories under distinct hash seeds. Run the complete offline gate,
   all applicable MongoDB profiles and the real C driver independently
   on a frozen revision. Publish digests, counts, failures and specific
   remaining limitations. Every claimed behavior needs an authority,
   an executable witness and an accounted-for result. Unsupported
   prerequisites carry no passing credit. Any unresolved in-scope
   semantics keep the completion claim open.

### Driver prose and source review

The [environment tables](environments.md) separate local evidence,
upstream deployment requirements and C runner exclusions. Of 414
in-range, unskipped CSFLE cases, 39 have local histories and 375
have separate controls. None certifies execution with an upstream
analyzer. The historical Atlas Serverless suite has been retired.

The [unified case index](inventory/unified.jsonl) records 7,850 entity
declarations across 1,629 isolated cases in 435 files. Counts include
repeated file setup for each test, dynamic entities and saved results.
The [name checker](../../../tests/mongodb/contract/unified_entities.py)
follows declaration order through 3,890 operations and 142 references
in match expressions. It checks receivers and selected typed arguments.
The analysis is static. It cannot verify callback execution, concurrent
access, resource lifetime or whether the expected value was produced.

The [format](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L1985-L1993)
directs special operations to `testRunner`. Three catalog assertions use
a different receiver. The index retains each original object and the
expected one under `receiverDifferences`. These are conditional tests
without a runtime pass. Inspect their zero-based locations using
`coverage --upstream` with the prefix `client_side_encryption/unified/`.

| File | Case | Operation | Receiver |
|---|---:|---:|---|
| fle2v2-CreateCollection.json | 2 | 10 | `db` for `assertIndexNotExists` |
| fle2v2-validatorAndPartialFieldExpression.json | 0 | 2 | `coll` for `assertCollectionExists` |
| fle2v2-validatorAndPartialFieldExpression.json | 4 | 3 | `coll` for `assertIndexExists` |

The [source inventory](README.md#driver-specification-sources) covers
163 documents at the pinned driver specifications revision. Use the
32 headings that explicitly identify prose tests as starting points.
For each source family, check numbered cases and removals, C functions
and capability limits. Test eligible behaviors on the declared
topologies. Keep private peer responses, timing measurements and
claims that require an unavailable feature separately identified.
Audit obligations outside named test sections as well. A missing
citation needs review even if a related operation already passes.

The first pass through the [driver review queue](driver-review.md#review-queue)
accounts for 3,857 flagged lines in 92 documents. At this checkpoint
1,038 review entries include 319 with executable cases, 380 partial,
87 open, 35 with competing predictions and 217 about context, design
or another version. Several entries can refer to the same
missing behavior. Use the live table to pick work by
source and check the named rules against the corresponding audit.

The table counts each
document with uppercase normative language. It includes comments on
types, method parameters and options inside code blocks. The ledger
distinguishes executable cases, partial coverage, source disputes,
open work, version exclusions, API design and context. The [scanner
and review](README.md#driver-specification-sources) supplement source
reading. Neither the number of classified lines nor the number of
passing cases certifies a document.

The [interface rule index](validation/interfaces-rules.md#no-passing-check-no-decision-link)
identified five rules with no passing check and no decision link.
The [decision ledger](reviews.json) retains all five under
`retained` with audit `interfaces`. These cases involve Decimal128
formatting, the initial and subsequent round trip average, disconnect
state, failed read reselection and invalid SRV service names. The
[private index](validation/interfaces-private.md) pairs all 15
missed positions with passing 2.6.1 checks on the same inputs.
The [ledger test](../../../tests/mongodb/contract/test_review_ledger.py)
checks each pair against the original audit. The five public rules
still have no passing evidence at that checkpoint.

### Community draft review

The [monitor exception review](validation/monitors-exceptions.md)
separates the first difference in each suite and history from later
comparisons. Of 636 first differences, 493 have a matching second
prediction. The remaining 143 need a closer look. The review links
each to its source and gives a proposed check. A single question can
affect many histories or rules. Every failing position still counts.

| Work | Topics | First differences without a matching second prediction |
|---|---:|---:|
| Numerical, type and plan boundaries | 12 | 53 |
| Command outcomes and state changes | 7 | 13 |
| Deadlines and convergence | 13 | 35 |
| Driver calls and observer events | 16 | 42 |

At `31e83853d2` the [driver review](driver-review.md) gives each
of the 1,038 groups a disposition. Of these, 369 have cases for the
stated slice, 414 have partial coverage, 38 have disputed predictions
and 217 concern other versions, design or context. The
[environment audit](environments.md) covers all 1,629 unified cases.
Neither inventory enumerates every possible behavior.

The [monitor rule index](validation/monitors-rules.md#no-passing-check-no-decision-link)
identified 31 rules without a passing check or decision link. Keep
the public predicates. The [ledger](reviews.json) gives the reason,
the failed audit and a related control for each one. The
[reconciliation test](../../../tests/mongodb/contract/test_review_ledger.py)
verifies that every original failure remains present in the sealed
audit. Related controls cannot count as passes.

| Driver observer | Decisions | Scope |
|---|---:|---|
| Java | 17 | Span kind, command attributes, error type, cursor lifecycle and parentage |
| Node.js | 6 | Negative timeouts and the remaining transaction budget inside a callback |
| PyMongo | 8 | Zero pool options, event order at socket disposal and deadlines around writes |

Inspect `traceFacts` in subsequent driver helper reports. The
[projection](../../../tests/mongodb/contract/trace_evidence.py) keeps
the named checks from the fixed trace programs. It maps unknown
strings and unsupported values to a marker that cannot satisfy an
expected literal. Replay tests the original predicate against that
projection. Only the live adapter sees span identifiers, command
bodies and exception messages. A disagreement in the exported trace
cannot by itself distinguish the driver from its telemetry bridge.

## Iteration

After M1, work on one required family at a time. Prioritize data integrity
and cases that block other checks. Validate focused cases after each
freeze, then run all V1 selections at release checkpoints. Moving a
failure into an unexecuted profile, omitting an observation or broadening
a predicate without a controlling source cannot close a gap. Re-run the
relevant checks after every change to their source or adapter.

Batch related changes after checking the affected programs in
isolation. For example, [regenerate the manifest and matrix](README.md)
and stage the reviewed files. Exercise CRUD and bulk result pages in
one invocation.

```sh
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline \
  --suite crud-prose --also-suite bulk-pages
```

Each selection starts its own process, runs its own deployments
and writes a separate report. The selections share the compilation
and offline checks. Run the [full reference inventory](#full-reference-run)
for broader regression coverage when a shared change warrants it.
Keep failures, interruptions and any subsequent retries distinct.

### Time spent in validation

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh timings`
to read local reports for the last 24 hours. This command starts no
database and performs no validation. The [December 25 measurement](timing.md)
gives the window, exact command and limitations for the first review.
The `additionalSeconds` column assigns each interval to the first
active phase in report order. Sum that column to obtain wall time
covered by at least one recorded check. The `seconds` column shows the
union for each phase separately and can overlap across phases.

Add `--since` and `--until` with timezone-aware timestamps for another
window. The interval includes work that began before the window and
counts only the overlapping part. For `--saved-by`, file modification
times must still reflect when each report was saved. Moved or
regenerated reports may change the result. These summaries measure
recorded activity. They do not indicate how much time the developer
spent waiting.

### Full reference run

This procedure includes profiles beyond V1. It can supply evidence for
V1 after reconciliation with the scope register. Keep tests with
[unmet prerequisites](prerequisites.md) separate.

The MongoDB runner checks the container's cgroup v2 process quota
before starting independent deployments. For a limit of 2,048 tasks,
it uses at most three background groups and one foreground group.
This protects the default and `routed-concerns` selections during
simultaneous replica set startup. A limit of 4,096, no visible quota
or an unlimited cgroup permits up to six background groups. This
estimate cannot guarantee a group fits. On a host with enough capacity,
set `MAKO_MONGODB_PIDS_LIMIT=4096` for more concurrency. The wrapper
otherwise uses the engine's normal limit.
If startup exhausts a quota, repeat the entire affected selection with
the frozen tree. An interrupted job without a report counts for nothing.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh sources --offline
(
set -- --suite all
for suite in failpoints server-faults router-faults discovery-faults pool-faults pool-events driver-helpers primary-catchup record-replication member-discovery initial-sync reshard-recovery backup-refinement retry-timeouts sync-chaining routed-lag await-commit partition-source preset-resharding authenticated-retries authentication-monitoring balanced-endpoints balanced-pools balanced-logging key-vault oidc-protocol queryable required-api
do
  set -- "$@" --also-suite "$suite"
done
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline "$@"
)
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh driver-model --offline --suite all
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh reference-report >reference.json
```

Each command has its own result. Status 1 records a failed check or
execution error. Status 3 reports remaining review obligations or a
difference from a separately checked public requirement. Inspect
the report and follow up both statuses before claiming completion. See
the [coverage matrix](coverage.md) and [milestone log](progress.md).
